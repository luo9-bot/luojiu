//! NapCat 通知入口：她不只听见消息，也感觉得到身边发生的事
//!
//! 这一层只负责把「发生在**她**身边的事」翻译成感官（`mind::stream`），
//! 怎么理解仍由她自己决定。
//!
//! ## 纪律
//!
//! - 主循环只做一次非阻塞转交（`handoff`）；解析、写意识流、回戳都在
//!   `start` 起的那个线程上——1ms tick 不为通知停一下。
//! - 感官是机械事实：谁、什么时候、做了什么，不含解释与情绪
//!   （`mind::sensation` 的滤壳铁律）。
//! - 回戳是她的**动作**：只有她在听的会话才回，同一会话有冷却，
//!   黑名单里的人戳她连感觉都不留（与消息一样被挡在门外）。
//!
//! 接通的事件见 [`Event`]；好友申请与群邀请走的是总线的 `request` 主题，
//! 仍未接，见 `docs/features/2026-12-11-ambient-notices.md` 的"剩余部分"。

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use luo9_sdk::payload::{BusPayload, NoticePayload, NoticeType, SubType};
use tracing::{debug, info, warn};

use crate::config::{self, Config};
use crate::mind::{StreamEvent, StreamKind};
use crate::util::{self, MutexExt};

/// 通知队列容量：满了就丢。通知是感官不是业务——宁可少感觉一次，
/// 也不让主循环因为一条 `group_msg_emoji_like` 堵住。
const QUEUE_CAPACITY: usize = 256;

/// 回戳请求的超时：NapCat 不在时不让通知线程挂太久
const POKE_TIMEOUT: Duration = Duration::from_secs(5);

/// 冷却表的上限：超过后先清掉已经过期的条目，避免一张永不清空的表
const COOLDOWN_ENTRIES: usize = 1024;

static NOTICE_TX: OnceLock<SyncSender<String>> = OnceLock::new();
static LAST_POKE_BACK: OnceLock<Mutex<HashMap<StreamKey, u64>>> = OnceLock::new();

// ── 事件模型 ────────────────────────────────────────────────────

/// 一个"人 + 他所在的对话流"
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Person {
    user_id: u64,
    /// 0 表示私聊
    group_id: u64,
}

impl Person {
    /// 冷却与门禁的粒度是"对话流"：群聊按群、私聊按人
    fn stream(&self) -> StreamKey {
        StreamKey {
            group_id: self.group_id,
            user_id: self.user_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct StreamKey {
    group_id: u64,
    user_id: u64,
}

/// 她会感觉到的那些事
///
/// 每种只装机械事实：谁、在哪、做了什么、持续多久。`operator` / `inviter` /
/// `kicker` 为 0 表示通知里没带这个人（系统动作），不是"无名氏"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// 有人戳了她一下（唯一会引出动作的事件）
    Poked { who: Person },
    /// 一条消息被撤回：`who` 是动手的人，`author` 是被撤回那条消息的主人，
    /// `message_id` 用来把她读过的正文摘掉（0 表示载荷没带，摘不了）
    Recalled {
        who: Person,
        author: u64,
        message_id: u64,
    },
    /// 有人进群：`inviter` 是拉他进来的人
    Joined { who: Person, inviter: u64 },
    /// 有人退群 / 被移出：`kicker` 是移他出去的人
    Left { who: Person, kicker: u64 },
    /// 有人被禁言：`secs` 是时长，0 表示通知没带时长
    Muted { who: Person, operator: u64, secs: u64 },
    /// 有人被解禁
    Unmuted { who: Person, operator: u64 },
    /// 她自己被移出了群
    KickedOut { group_id: u64, operator: u64 },
}

impl Event {
    /// 这条感官挂在谁名下：联想回忆与"关于谁"都按这个 id 检索
    fn subject(&self, self_qq: u64) -> u64 {
        match self {
            Event::Poked { who }
            | Event::Joined { who, .. }
            | Event::Left { who, .. }
            | Event::Muted { who, .. }
            | Event::Unmuted { who, .. } => who.user_id,
            Event::Recalled { author, .. } => *author,
            Event::KickedOut { .. } => self_qq,
        }
    }

    /// 她自己是不是这件事的主角（被禁言、被解禁、被踢出群）
    fn is_about_her(&self, self_qq: u64) -> bool {
        match self {
            Event::Muted { who, .. } | Event::Unmuted { who, .. } => who.user_id == self_qq,
            Event::KickedOut { .. } => true,
            _ => false,
        }
    }
}

// ── 入口 ────────────────────────────────────────────────────────

/// 启动通知工作线程（只应在 `run_plugin` 里调用一次）
pub(crate) fn start() {
    let (tx, rx) = sync_channel(QUEUE_CAPACITY);
    if NOTICE_TX.set(tx).is_err() {
        return;
    }
    crate::logging::spawn(move || worker(rx));
}

/// 主循环把一条通知交给工作线程：永不阻塞
pub(crate) fn handoff(json: &str) {
    let Some(tx) = NOTICE_TX.get() else {
        return;
    };
    if let Err(error) = tx.try_send(json.to_owned()) {
        debug!(%error, "notice: 通知队列已满或线程已退出，这条丢弃");
    }
}

fn worker(rx: Receiver<String>) {
    while let Ok(json) = rx.recv() {
        handle(&json);
    }
}

/// 解析并派发一条通知（工作线程上执行）
pub(crate) fn handle(json: &str) {
    let Some(BusPayload::Notice(notice)) = BusPayload::parse(json) else {
        debug!("notice: 载荷不是通知，忽略");
        return;
    };
    absorb(&notice);
}

/// 把一条通知翻译成她会感觉到的事；翻译不出来就是不关她的事
fn interpret(notice: &NoticePayload, self_qq: u64) -> Option<Event> {
    if self_qq == 0 {
        return None;
    }
    let group_id = notice.group_id.unwrap_or(0);
    let who = Person {
        user_id: notice.user_id,
        group_id,
    };
    match notice.notice_type {
        // 戳一戳：戳的是她，且不是她自己戳的
        NoticeType::Poke
            if notice.target_id == Some(self_qq)
                && who.user_id != 0
                && who.user_id != self_qq =>
        {
            Some(Event::Poked { who })
        }
        // 私聊撤回：撤的是对方自己那条
        NoticeType::FriendRecall if group_id == 0 && who.user_id != 0 => {
            Some(Event::Recalled {
                who,
                author: who.user_id,
                message_id: notice.message_id.unwrap_or(0),
            })
        }
        // 群撤回：user_id 是被撤回消息的主人，operator_id 才是动手的人
        NoticeType::GroupRecall if group_id > 0 && who.user_id != 0 => Some(Event::Recalled {
            who: Person {
                user_id: notice.operator_id.unwrap_or(who.user_id),
                group_id,
            },
            author: who.user_id,
            message_id: notice.message_id.unwrap_or(0),
        }),
        NoticeType::GroupIncrease if group_id > 0 && who.user_id != 0 => Some(Event::Joined {
            who,
            inviter: notice.operator_id.unwrap_or(0),
        }),
        NoticeType::GroupDecrease if group_id > 0 && who.user_id != 0 => {
            if who.user_id == self_qq {
                Some(Event::KickedOut {
                    group_id,
                    operator: notice.operator_id.unwrap_or(0),
                })
            } else if matches!(notice.sub_type, SubType::Leave) {
                Some(Event::Left { who, kicker: 0 })
            } else {
                Some(Event::Left {
                    who,
                    kicker: notice.operator_id.unwrap_or(0),
                })
            }
        }
        NoticeType::GroupBan if group_id > 0 && who.user_id != 0 => {
            let operator = notice.operator_id.unwrap_or(0);
            // duration=0 就是解禁；某些适配器只翻 sub_type，两个都认
            if matches!(notice.sub_type, SubType::LiftBan | SubType::Unban) {
                Some(Event::Unmuted { who, operator })
            } else {
                Some(Event::Muted {
                    who,
                    operator,
                    secs: notice.duration.unwrap_or(0),
                })
            }
        }
        _ => {
            debug!(
                notice_type = ?notice.notice_type,
                "notice: 这类通知还不进她的感官"
            );
            None
        }
    }
}

/// 一条通知落地：先翻译，再过门禁，然后写成感官；只有戳一戳会引出动作
fn absorb(notice: &NoticePayload) {
    let cfg = config::get();
    let Some(event) = interpret(notice, cfg.self_qq) else {
        return;
    };

    // 上下文修正先于感官：被撤回的那句话不再是她的话头，哪怕这一刻她没在听
    retract(&event);

    if !admissible(&event, &cfg) {
        return;
    }

    let at = match notice.time {
        0 => util::now_secs(),
        time => time,
    };
    let name = |user_id: u64, group_id: u64| describe(user_id, group_id, &cfg);
    let line = feeling(&event, cfg.self_qq, name, at);
    crate::mind::stream::push(
        StreamEvent::new(StreamKind::Sensation, line).with_about(event.subject(cfg.self_qq)),
    );

    if let Event::Poked { who } = event
        && cfg.notice.poke_back
        && allow_poke_back(cfg.notice.poke_back_cooldown_secs, who, util::now_millis())
    {
        poke_back(who);
    }
}

/// 撤回不只是"感觉"：那条消息要从她还没读的上下文里消失
///
/// 感觉由 [`feeling`] 写成感官事实（"阿伟撤回了自己的一条消息"），
/// 摘除由 [`crate::recall`] 完成——她知道发生过什么，但读不到内容了。
/// 消息号缺失（适配器没带）时什么也不做，不伪造效果。
fn retract(event: &Event) {
    if let Event::Recalled {
        who, message_id, ..
    } = event
        && *message_id > 0
    {
        crate::recall::retract(crate::recall::MessageRef {
            group_id: who.group_id,
            message_id: *message_id,
        });
    }
}

/// 这件事值得写成感官吗：开关、会话门禁、黑名单都在这里收口
///
/// 关于她自己的事（被禁言、被解禁、被踢出群）不看会话开关——被踢的那一刻
/// 那个群本来就不再"在听"了，感觉不能跟着一起没。
fn admissible(event: &Event, cfg: &Config) -> bool {
    if event.is_about_her(cfg.self_qq) {
        return true;
    }
    if !matches!(event, Event::Poked { .. }) && !cfg.notice.ambient_events {
        return false;
    }
    match event {
        Event::Poked { who }
        | Event::Recalled { who, .. }
        | Event::Joined { who, .. }
        | Event::Left { who, .. }
        | Event::Muted { who, .. }
        | Event::Unmuted { who, .. } => audience(who),
        Event::KickedOut { .. } => true,
    }
}

/// 她在听这个会话吗；黑名单里的人做的事也不进感官（与消息一样被挡在门外）
fn audience(person: &Person) -> bool {
    if person.user_id == 0 {
        return false;
    }
    if crate::gate_read(|gate| gate.is_blacklisted(person.user_id)) {
        debug!(
            user_id = person.user_id,
            "notice: 黑名单里的人做的事不写进感官"
        );
        return false;
    }
    let listening = crate::gate_read(|gate| {
        if person.group_id > 0 {
            gate.is_group_active(person.group_id)
        } else {
            gate.is_private_active(person.user_id)
        }
    });
    if !listening {
        debug!(
            user_id = person.user_id,
            group_id = person.group_id,
            "notice: 会话未开启，这件事不打扰她"
        );
    }
    listening
}

/// 一个 QQ 号在她眼里的称呼：她自己用配置里的名字，别人用档案里的称呼
fn describe(user_id: u64, group_id: u64, cfg: &Config) -> String {
    if user_id == cfg.self_qq {
        return cfg.bot_name.clone();
    }
    crate::person_info::get_display_name(user_id, group_id).unwrap_or_else(|| format!("QQ{user_id}"))
}

/// 感官文案：谁、什么时候、做了什么——只有事实
///
/// `name` 把 id 解析成她认识的称呼；测试里换成固定表就能逐字比对文案。
fn feeling(event: &Event, self_qq: u64, name: impl Fn(u64, u64) -> String, at: u64) -> String {
    match event {
        Event::Poked { who } => {
            let speaker = speaker_line(who.user_id, &name(who.user_id, who.group_id), at);
            match who.group_id {
                0 => format!("{speaker} 戳了你一下"),
                group => format!("{speaker} 在群 {group} 戳了你一下"),
            }
        }
        Event::Recalled { who, author, .. } => {
            let speaker = speaker_line(who.user_id, &name(who.user_id, who.group_id), at);
            let place = match who.group_id {
                0 => String::new(),
                group => format!("在群 {group} "),
            };
            if *author == who.user_id {
                format!("{speaker} {place}撤回了自己的一条消息")
            } else {
                let author_name = name(*author, who.group_id);
                format!("{speaker} {place}撤回了 {author_name} 的一条消息")
            }
        }
        Event::Joined { who, inviter } => {
            let speaker = speaker_line(who.user_id, &name(who.user_id, who.group_id), at);
            if *inviter == 0 || *inviter == who.user_id {
                format!("{speaker} 进了群 {}", who.group_id)
            } else {
                let inviter_name = name(*inviter, who.group_id);
                format!("{speaker} 被 {inviter_name} 拉进了群 {}", who.group_id)
            }
        }
        Event::Left { who, kicker } => {
            let speaker = speaker_line(who.user_id, &name(who.user_id, who.group_id), at);
            if *kicker == 0 || *kicker == who.user_id {
                format!("{speaker} 退出了群 {}", who.group_id)
            } else {
                let kicker_name = name(*kicker, who.group_id);
                format!("{speaker} 被 {kicker_name} 移出了群 {}", who.group_id)
            }
        }
        Event::Muted {
            who,
            operator,
            secs,
        } => {
            let speaker = speaker_line(who.user_id, &name(who.user_id, who.group_id), at);
            let by = operator_name(*operator, who.group_id, &name);
            let subject = if who.user_id == self_qq { "你被" } else { "被" };
            format!("{speaker} {subject} {by} 禁言{}", muted_for(*secs))
        }
        Event::Unmuted { who, operator } => {
            let speaker = speaker_line(who.user_id, &name(who.user_id, who.group_id), at);
            let by = operator_name(*operator, who.group_id, &name);
            if who.user_id == self_qq {
                format!("{speaker} 你的禁言被 {by} 解除了")
            } else {
                format!("{speaker} 的禁言被 {by} 解除了")
            }
        }
        Event::KickedOut {
            group_id,
            operator,
        } => {
            let speaker = speaker_line(self_qq, &name(self_qq, *group_id), at);
            let by = operator_name(*operator, *group_id, &name);
            format!("{speaker} 你被 {by} 移出了群 {group_id}")
        }
    }
}

/// 台头：谁、什么时候
fn speaker_line(user_id: u64, name: &str, at: u64) -> String {
    format!("[QQ:{user_id}|{name} {}]", util::hh_mm(at))
}

/// 管理员是谁；通知没带操作者时只写"群管理员"（事实，不猜人）
fn operator_name(
    operator: u64,
    group_id: u64,
    name: &impl Fn(u64, u64) -> String,
) -> String {
    match operator {
        0 => "群管理员".to_string(),
        id => name(id, group_id),
    }
}

/// 禁言时长：0 表示通知没带时长，就不写数字
fn muted_for(secs: u64) -> String {
    match secs {
        0 => String::new(),
        secs if secs < 60 => format!(" {secs} 秒"),
        secs => format!(" {} 分钟", secs.div_ceil(60)),
    }
}

/// 回戳冷却：同一对话流一个窗口内只回一次
fn allow_poke_back(cooldown_secs: u64, who: Person, now_ms: u64) -> bool {
    let cooldown_ms = cooldown_secs.saturating_mul(1000).max(1);
    let mut last = LAST_POKE_BACK
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock_recover();
    if last.len() >= COOLDOWN_ENTRIES {
        last.retain(|_, previous| now_ms.saturating_sub(*previous) < cooldown_ms);
    }
    match last.get(&who.stream()) {
        Some(&previous) if now_ms.saturating_sub(previous) < cooldown_ms => false,
        _ => {
            last.insert(who.stream(), now_ms);
            true
        }
    }
}

/// 戳回去：只在工作线程上调用（会等 NapCat 的回执）
fn poke_back(who: Person) {
    let client = luo9_sdk::napcat::ApiClient::new(POKE_TIMEOUT);
    let outcome = if who.group_id > 0 {
        client.group_poke(who.group_id, who.user_id)
    } else {
        client.friend_poke(who.user_id)
    };
    match outcome {
        Ok(_) => info!(
            user_id = who.user_id,
            group_id = who.group_id,
            "notice: 被戳，回戳了一次"
        ),
        Err(error) => warn!(
            user_id = who.user_id,
            group_id = who.group_id,
            ?error,
            "notice: 回戳失败（NapCat 不可用？）"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SELF: u64 = 123_456_789;
    const GROUP: u64 = 20_001;

    fn notice_of(json: &str) -> NoticePayload {
        match BusPayload::parse(json) {
            Some(BusPayload::Notice(notice)) => notice,
            _ => panic!("测试载荷必须是通知：{json}"),
        }
    }

    /// 测试里的称呼表：固定的，用来逐字比对文案
    fn name_of(user_id: u64, _group_id: u64) -> String {
        match user_id {
            SELF => "洛玖".to_string(),
            10_001 => "阿伟".to_string(),
            10_002 => "管理员".to_string(),
            other => format!("QQ{other}"),
        }
    }

    fn person(user_id: u64, group_id: u64) -> Person {
        Person { user_id, group_id }
    }

    #[test]
    fn poke_at_her_is_recognised() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"poke","sub_type":"poke","user_id":10001,
                "target_id":123456789,"group_id":20001,"time":1704067200}}"#,
        );
        assert_eq!(
            interpret(&notice, SELF),
            Some(Event::Poked {
                who: person(10_001, GROUP)
            })
        );
    }

    #[test]
    fn private_poke_has_no_group() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"poke","sub_type":"poke","user_id":10001,
                "target_id":123456789,"time":1704067200}}"#,
        );
        assert_eq!(
            interpret(&notice, SELF),
            Some(Event::Poked {
                who: person(10_001, 0)
            })
        );
    }

    #[test]
    fn poke_between_others_is_not_hers() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"poke","user_id":10001,"target_id":10002,"group_id":20001}}"#,
        );
        assert_eq!(interpret(&notice, SELF), None);
    }

    #[test]
    fn her_own_poke_is_not_a_sensation() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"poke","user_id":123456789,"target_id":123456789,"group_id":20001}}"#,
        );
        assert_eq!(interpret(&notice, SELF), None);
    }

    #[test]
    fn recall_separates_the_author_from_the_operator() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"group_recall","user_id":10001,
                "operator_id":10002,"group_id":20001,"message_id":7}}"#,
        );
        assert_eq!(
            interpret(&notice, SELF),
            Some(Event::Recalled {
                who: person(10_002, GROUP),
                author: 10_001,
                message_id: 7,
            })
        );

        // 自己撤回自己的：操作者缺省，就是作者本人
        let own = notice_of(
            r#"{"Notice":{"notice_type":"group_recall","user_id":10001,"group_id":20001,"message_id":7}}"#,
        );
        assert_eq!(
            interpret(&own, SELF),
            Some(Event::Recalled {
                who: person(10_001, GROUP),
                author: 10_001,
                message_id: 7,
            })
        );
    }

    #[test]
    fn private_recall_is_about_the_other_side() {
        let notice = notice_of(r#"{"Notice":{"notice_type":"friend_recall","user_id":10001,"message_id":7}}"#);
        assert_eq!(
            interpret(&notice, SELF),
            Some(Event::Recalled {
                who: person(10_001, 0),
                author: 10_001,
                message_id: 7,
            })
        );
    }

    #[test]
    fn member_events_keep_who_and_who_did_it() {
        let joined = notice_of(
            r#"{"Notice":{"notice_type":"group_increase","user_id":10001,"operator_id":10002,"group_id":20001}}"#,
        );
        assert_eq!(
            interpret(&joined, SELF),
            Some(Event::Joined {
                who: person(10_001, GROUP),
                inviter: 10_002,
            })
        );

        let kicked = notice_of(
            r#"{"Notice":{"notice_type":"group_decrease","sub_type":"kick","user_id":10001,
                "operator_id":10002,"group_id":20001}}"#,
        );
        assert_eq!(
            interpret(&kicked, SELF),
            Some(Event::Left {
                who: person(10_001, GROUP),
                kicker: 10_002,
            })
        );

        let left_alone = notice_of(
            r#"{"Notice":{"notice_type":"group_decrease","sub_type":"leave","user_id":10001,"group_id":20001}}"#,
        );
        assert_eq!(
            interpret(&left_alone, SELF),
            Some(Event::Left {
                who: person(10_001, GROUP),
                kicker: 0,
            })
        );
    }

    #[test]
    fn being_kicked_herself_is_about_her() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"group_decrease","sub_type":"kick_me","user_id":123456789,
                "operator_id":10002,"group_id":20001}}"#,
        );
        let event = interpret(&notice, SELF).expect("她自己被踢必须感觉得到");
        assert_eq!(
            event,
            Event::KickedOut {
                group_id: GROUP,
                operator: 10_002,
            }
        );
        assert!(event.is_about_her(SELF));
    }

    #[test]
    fn ban_and_lift_are_told_apart() {
        let banned = notice_of(
            r#"{"Notice":{"notice_type":"group_ban","sub_type":"ban","user_id":123456789,
                "operator_id":10002,"group_id":20001,"duration":600}}"#,
        );
        let event = interpret(&banned, SELF).expect("她自己被禁言必须感觉得到");
        assert_eq!(
            event,
            Event::Muted {
                who: person(SELF, GROUP),
                operator: 10_002,
                secs: 600,
            }
        );
        assert!(event.is_about_her(SELF));

        let lifted = notice_of(
            r#"{"Notice":{"notice_type":"group_ban","sub_type":"lift_ban","user_id":123456789,
                "operator_id":10002,"group_id":20001,"duration":0}}"#,
        );
        assert_eq!(
            interpret(&lifted, SELF),
            Some(Event::Unmuted {
                who: person(SELF, GROUP),
                operator: 10_002,
            })
        );
    }

    #[test]
    fn unheard_types_stay_unheard() {
        let notice = notice_of(r#"{"Notice":{"notice_type":"honor","user_id":10001,"group_id":20001}}"#);
        assert_eq!(interpret(&notice, SELF), None);
    }

    #[test]
    fn feeling_lines_are_mechanical_facts() {
        let at = 1_704_067_200; // 东八区 2023-12-31 08:00
        let cases = [
            (
                Event::Poked {
                    who: person(10_001, GROUP),
                },
                "[QQ:10001|阿伟 08:00] 在群 20001 戳了你一下",
            ),
            (
                Event::Recalled {
                    who: person(10_001, GROUP),
                    author: 10_001,
                    message_id: 0,
                },
                "[QQ:10001|阿伟 08:00] 在群 20001 撤回了自己的一条消息",
            ),
            (
                Event::Recalled {
                    who: person(10_002, GROUP),
                    author: 10_001,
                    message_id: 0,
                },
                "[QQ:10002|管理员 08:00] 在群 20001 撤回了 阿伟 的一条消息",
            ),
            (
                Event::Joined {
                    who: person(10_001, GROUP),
                    inviter: 10_002,
                },
                "[QQ:10001|阿伟 08:00] 被 管理员 拉进了群 20001",
            ),
            (
                Event::Joined {
                    who: person(10_001, GROUP),
                    inviter: 0,
                },
                "[QQ:10001|阿伟 08:00] 进了群 20001",
            ),
            (
                Event::Left {
                    who: person(10_001, GROUP),
                    kicker: 10_002,
                },
                "[QQ:10001|阿伟 08:00] 被 管理员 移出了群 20001",
            ),
            (
                Event::Muted {
                    who: person(SELF, GROUP),
                    operator: 10_002,
                    secs: 600,
                },
                "[QQ:123456789|洛玖 08:00] 你被 管理员 禁言 10 分钟",
            ),
            (
                Event::Muted {
                    who: person(10_001, GROUP),
                    operator: 0,
                    secs: 0,
                },
                "[QQ:10001|阿伟 08:00] 被 群管理员 禁言",
            ),
            (
                Event::Unmuted {
                    who: person(SELF, GROUP),
                    operator: 10_002,
                },
                "[QQ:123456789|洛玖 08:00] 你的禁言被 管理员 解除了",
            ),
            (
                Event::KickedOut {
                    group_id: GROUP,
                    operator: 10_002,
                },
                "[QQ:123456789|洛玖 08:00] 你被 管理员 移出了群 20001",
            ),
        ];
        for (event, expected) in cases {
            assert_eq!(feeling(&event, SELF, name_of, at), expected, "{event:?}");
        }
    }

    #[test]
    fn poke_back_waits_for_the_cooldown() {
        let who = person(910_001, 910_002);
        assert!(allow_poke_back(30, who, 1_000));
        assert!(!allow_poke_back(30, who, 20_000), "窗口内不该再戳一次");
        assert!(allow_poke_back(30, who, 31_000), "窗口过了可以再戳");

        // 冷却按对话流算：同一个人在另一个群是另一条流
        assert!(allow_poke_back(30, person(910_001, 910_003), 32_000));
    }
}
