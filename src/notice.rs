//! NapCat 通知入口：她不只听见消息，也感觉得到发生在她身上的事
//!
//! 在此之前 `luo9_notice` 主题**从未被订阅**：群里的撤回、进退群、禁言、
//! 被戳，全都落在总线里没人取。这一层只负责把「发生在**她**身上的事」
//! 翻译成感官（`mind::stream`），怎么理解仍由她自己决定。
//!
//! ## 纪律
//!
//! - 主循环只做一次非阻塞转交（`handoff`）；解析、落盘、回戳都在
//!   `start` 起的那个线程上——1ms tick 不为通知停一下。
//! - 感官是机械事实：谁、什么时候、做了什么，不含解释与情绪
//!   （`mind::sensation` 的滤壳铁律）。
//! - 回戳是她的**动作**：只有她在听的会话才回，同一会话有冷却，
//!   黑名单里的人戳她连感觉都不留（与消息一样被挡在门外）。
//!
//! 目前接通的是 `poke`；其余通知类型见
//! `docs/features/2026-12-09-napcat-poke.md` 的"剩余部分"。

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use luo9_sdk::payload::{BusPayload, NoticePayload, NoticeType};
use tracing::{debug, info, warn};

use crate::config;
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

/// 一次戳一戳里对她有意义的部分
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Poke {
    /// 戳她的人
    user_id: u64,
    /// 发生在哪个群；0 表示私聊
    group_id: u64,
}

impl Poke {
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
    match notice.notice_type {
        NoticeType::Poke => absorb_poke(&notice),
        other => {
            debug!(
                notice_type = ?other,
                "notice: 这类通知还没有接（见 docs/features/2026-12-09-napcat-poke.md）"
            );
        }
    }
}

/// 一次戳一戳：先感觉，再决定要不要戳回去
fn absorb_poke(notice: &NoticePayload) {
    let cfg = config::get();
    let Some(poke) = aimed_at_me(notice, cfg.self_qq) else {
        return;
    };
    if crate::gate_read(|gate| gate.is_blacklisted(poke.user_id)) {
        debug!(user_id = poke.user_id, "notice: 黑名单里的人戳她，不感觉也不回");
        return;
    }
    if !listening(poke) {
        debug!(
            user_id = poke.user_id,
            group_id = poke.group_id,
            "notice: 会话未开启，戳一下不打扰"
        );
        return;
    }

    let display_name = crate::person_info::get_display_name(poke.user_id, poke.group_id)
        .unwrap_or_else(|| format!("QQ{}", poke.user_id));
    let ts = match notice.time {
        0 => util::now_secs(),
        time => time,
    };
    crate::mind::stream::push(
        StreamEvent::new(StreamKind::Sensation, feeling_line(&poke, &display_name, ts))
            .with_about(poke.user_id),
    );

    if !cfg.notice.poke_back {
        return;
    }
    let now_ms = util::now_millis();
    if allow_poke_back(cfg.notice.poke_back_cooldown_secs, poke, now_ms) {
        poke_back(poke);
    }
}

/// 这条通知是不是戳的她：别人戳别人、她自己戳的，都与她无关
fn aimed_at_me(notice: &NoticePayload, self_qq: u64) -> Option<Poke> {
    if self_qq == 0 {
        return None;
    }
    // 没有目标就说不清戳的是谁；NapCat 的 poke 通知里有 target_id
    if notice.target_id? != self_qq {
        return None;
    }
    if notice.user_id == 0 || notice.user_id == self_qq {
        return None;
    }
    Some(Poke {
        user_id: notice.user_id,
        group_id: notice.group_id.unwrap_or(0),
    })
}

/// 她此刻在听这个会话吗（`停!` 之后不打扰）
fn listening(poke: Poke) -> bool {
    crate::gate_read(|gate| {
        if poke.group_id > 0 {
            gate.is_group_active(poke.group_id)
        } else {
            gate.is_private_active(poke.user_id)
        }
    })
}

/// 感官文案：谁、什么时候、戳了她一下、在哪儿——只有事实
fn feeling_line(poke: &Poke, display_name: &str, ts: u64) -> String {
    let speaker = format!("[QQ:{}|{} {}]", poke.user_id, display_name, util::hh_mm(ts));
    if poke.group_id > 0 {
        format!("{speaker} 在群 {} 戳了你一下", poke.group_id)
    } else {
        format!("{speaker} 戳了你一下")
    }
}

/// 回戳冷却：同一对话流一个窗口内只回一次
fn allow_poke_back(cooldown_secs: u64, poke: Poke, now_ms: u64) -> bool {
    let cooldown_ms = cooldown_secs.saturating_mul(1000).max(1);
    let mut last = LAST_POKE_BACK
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock_recover();
    if last.len() >= COOLDOWN_ENTRIES {
        last.retain(|_, previous| now_ms.saturating_sub(*previous) < cooldown_ms);
    }
    match last.get(&poke.stream()) {
        Some(&previous) if now_ms.saturating_sub(previous) < cooldown_ms => false,
        _ => {
            last.insert(poke.stream(), now_ms);
            true
        }
    }
}

/// 戳回去：只在工作线程上调用（会等 NapCat 的回执）
fn poke_back(poke: Poke) {
    let client = luo9_sdk::napcat::ApiClient::new(POKE_TIMEOUT);
    let outcome = if poke.group_id > 0 {
        client.group_poke(poke.group_id, poke.user_id)
    } else {
        client.friend_poke(poke.user_id)
    };
    match outcome {
        Ok(_) => info!(
            user_id = poke.user_id,
            group_id = poke.group_id,
            "notice: 被戳，回戳了一次"
        ),
        Err(error) => warn!(
            user_id = poke.user_id,
            group_id = poke.group_id,
            ?error,
            "notice: 回戳失败（NapCat 不可用？）"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice_of(json: &str) -> NoticePayload {
        match BusPayload::parse(json) {
            Some(BusPayload::Notice(notice)) => notice,
            _ => panic!("测试载荷必须是通知：{json}"),
        }
    }

    #[test]
    fn poke_at_her_is_recognised() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"poke","sub_type":"poke","user_id":10001,
                "target_id":123456789,"group_id":20001,"time":1704067200}}"#,
        );
        assert_eq!(
            aimed_at_me(&notice, 123456789),
            Some(Poke {
                user_id: 10001,
                group_id: 20001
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
            aimed_at_me(&notice, 123456789),
            Some(Poke {
                user_id: 10001,
                group_id: 0
            })
        );
    }

    #[test]
    fn poke_between_others_is_not_hers() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"poke","user_id":10001,"target_id":10002,"group_id":20001}}"#,
        );
        assert_eq!(aimed_at_me(&notice, 123456789), None);
    }

    #[test]
    fn her_own_poke_is_not_a_sensation() {
        let notice = notice_of(
            r#"{"Notice":{"notice_type":"poke","user_id":123456789,"target_id":123456789,"group_id":20001}}"#,
        );
        assert_eq!(aimed_at_me(&notice, 123456789), None);
    }

    #[test]
    fn feeling_line_names_the_group() {
        let poke = Poke {
            user_id: 10001,
            group_id: 20001,
        };
        assert_eq!(
            feeling_line(&poke, "阿伟", 1_704_067_200),
            "[QQ:10001|阿伟 08:00] 在群 20001 戳了你一下"
        );

        let private = Poke {
            user_id: 10001,
            group_id: 0,
        };
        assert_eq!(
            feeling_line(&private, "阿伟", 1_704_067_200),
            "[QQ:10001|阿伟 08:00] 戳了你一下"
        );
    }

    #[test]
    fn poke_back_waits_for_the_cooldown() {
        let poke = Poke {
            user_id: 910_001,
            group_id: 910_002,
        };
        assert!(allow_poke_back(30, poke, 1_000));
        assert!(!allow_poke_back(30, poke, 20_000), "窗口内不该再戳一次");
        assert!(allow_poke_back(30, poke, 31_000), "窗口过了可以再戳");

        // 冷却按对话流算：同一个人在另一个群是另一条流
        let elsewhere = Poke {
            user_id: 910_001,
            group_id: 910_003,
        };
        assert!(allow_poke_back(30, elsewhere, 32_000));
    }

    #[test]
    fn non_poke_notice_is_not_treated_as_a_poke() {
        let user = 910_101;
        handle(&format!(
            r#"{{"Notice":{{"notice_type":"group_recall","user_id":{user},"target_id":123456789,"group_id":20001}}}}"#
        ));
        let key = StreamKey {
            group_id: 20001,
            user_id: user,
        };
        let recorded = LAST_POKE_BACK
            .get()
            .is_some_and(|last| last.lock_recover().contains_key(&key));
        assert!(!recorded, "非 poke 通知被当成了戳一戳");
    }
}
