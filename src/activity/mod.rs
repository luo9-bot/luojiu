//! 活动：她正在做的事，是一个真实占用注意力的过程
//!
//! 旧实现的"活动"是关键词嗅探她说过的话（"休息"→ 睡 8 小时），起一个
//! 固定时长的定时器，最后只写两条日志——没有任何消费方。说出来的活动
//! 没有内容、没有痕迹、没有代价，这就是"模拟感"的来源。
//!
//! 现在的活动是三件真实的事：
//!
//! 1. **由行为开合，不由措辞开合**：她用 `do_activity` 工具真的开始做、
//!    真的停下（表达与回神两条路径共用），不再从她的话里猜
//! 2. **有真实素材**：看直播时，[`crate::world`] 递进来的是真实房间的
//!    标题、在线人数、真实弹幕——她说起这件事时引用的细节是真的；
//!    看着的时候还会按 `world.watch_glance_secs` 的节奏把此刻现场写进
//!    意识流（[`glance_live`]）；停下时素材汇成一条经历入流，供回忆与日记引用
//! 3. **有代价**：活动占用她的注意力（[`occupancy`]）——回消息变慢、
//!    话变短、被打断是常态。手上有事的人不会永远秒回
//!
//! 铁律：本模块只记机械事实（何时开始、什么类型、素材原文），
//! 不替她解释"看得开心吗"——那是她的表达，不是状态注解。

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tracing::{debug, info};

use crate::config;
use crate::util::{self, MutexExt};

// ── 活动类型 ────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ActivityKind {
    /// 看直播（素材来自真实的直播间）
    WatchLive,
    /// 打游戏
    Gaming,
    /// 看书/看视频/看资讯
    Reading,
    /// 训练/运动
    Training,
    /// 吃饭
    Eating,
    /// 工作/学习
    Working,
    /// 外出
    Outing,
    /// 洗澡
    Bathing,
    /// 睡觉/休息
    Sleeping,
    /// 其他（标题说明）
    Other,
}

impl ActivityKind {
    /// 工具参数里的 token（英文短词，模型不容易串味）
    pub(crate) fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "watch_live" | "live" => Some(Self::WatchLive),
            "gaming" | "game" => Some(Self::Gaming),
            "reading" | "read" => Some(Self::Reading),
            "training" | "sport" => Some(Self::Training),
            "eating" | "eat" => Some(Self::Eating),
            "working" | "work" | "study" => Some(Self::Working),
            "outing" | "out" => Some(Self::Outing),
            "bathing" | "bath" | "shower" => Some(Self::Bathing),
            "sleeping" | "sleep" => Some(Self::Sleeping),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::WatchLive => "watch_live",
            Self::Gaming => "gaming",
            Self::Reading => "reading",
            Self::Training => "training",
            Self::Eating => "eating",
            Self::Working => "working",
            Self::Outing => "outing",
            Self::Bathing => "bathing",
            Self::Sleeping => "sleeping",
            Self::Other => "other",
        }
    }

    pub(crate) fn describe(self) -> &'static str {
        match self {
            Self::WatchLive => "看直播",
            Self::Gaming => "打游戏",
            Self::Reading => "看书/看视频",
            Self::Training => "训练/运动",
            Self::Eating => "吃饭",
            Self::Working => "工作/学习",
            Self::Outing => "外出",
            Self::Bathing => "洗澡",
            Self::Sleeping => "睡觉/休息",
            Self::Other => "手上的事",
        }
    }

    /// 占用注意力的强度 0.0~1.0：越占用，回消息越慢越短
    pub(crate) fn intensity(self) -> f32 {
        match self {
            Self::WatchLive => 0.55,
            Self::Gaming => 0.8,
            Self::Reading => 0.6,
            Self::Training => 0.7,
            Self::Eating => 0.4,
            Self::Working => 0.85,
            Self::Outing => 0.5,
            Self::Bathing => 0.9,
            Self::Sleeping => 1.0,
            Self::Other => 0.5,
        }
    }

    /// 默认时长（秒）：到点自动收尾；看直播由下播事件提前收尾
    fn default_duration(self) -> u64 {
        match self {
            Self::WatchLive => 7200,
            Self::Gaming => 7200,
            Self::Reading => 3600,
            Self::Training => 1800,
            Self::Eating => 1200,
            Self::Working => 7200,
            Self::Outing => 3600,
            Self::Bathing => 1200,
            Self::Sleeping => 28800,
            Self::Other => 3600,
        }
    }
}

/// 活动阶段（进度是机械事实，感受是她的事）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActivityPhase {
    JustStarted,
    InProgress,
    NearEnd,
}

impl ActivityPhase {
    fn from_progress(progress: f64) -> Self {
        if progress >= 0.8 {
            Self::NearEnd
        } else if progress >= 0.1 {
            Self::InProgress
        } else {
            Self::JustStarted
        }
    }
}

// ── 会话 ────────────────────────────────────────────────────────

/// 一次正在进行的活动
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ActivitySession {
    pub kind: ActivityKind,
    /// 这件事具体是什么（看直播时是直播间的真实标题）
    pub title: String,
    /// 看直播时绑定的真实房间
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<u64>,
    pub started_at: u64,
    pub expires_at: u64,
    /// 真实素材（世界层递进来的转述行，原文保存）
    #[serde(default)]
    pub facts: Vec<String>,
    /// 上次「看一眼」的时刻（0 = 旧数据里还没有这个字段，按开始时刻算）
    #[serde(default)]
    pub last_look_at: u64,
    /// `facts` 里已经看到第几条（旧数据为 0，下一眼会把存着的素材一起看）
    #[serde(default)]
    pub looked_facts: usize,
}

/// 会话素材上限：够她引用，不撑爆 prompt
const FACT_CAP: usize = 24;
/// prompt 里带几行素材：带太多就成了逐字转播
const FACTS_IN_PROMPT: usize = 6;
/// 一次「看一眼」最多带几条新弹幕进意识流（整段素材仍留在会话里）
const LOOK_FACTS_IN_STREAM: usize = 3;

impl ActivitySession {
    fn new(kind: ActivityKind, title: String, room_id: Option<u64>, now: u64) -> Self {
        ActivitySession {
            kind,
            title,
            room_id,
            started_at: now,
            expires_at: now + kind.default_duration(),
            facts: Vec::new(),
            last_look_at: now,
            looked_facts: 0,
        }
    }

    fn elapsed_secs(&self, now: u64) -> u64 {
        now.saturating_sub(self.started_at)
    }

    fn progress_at(&self, now: u64) -> f64 {
        let total = self.expires_at.saturating_sub(self.started_at).max(1);
        (self.elapsed_secs(now) as f64 / total as f64).min(1.0)
    }

    fn phase_at(&self, now: u64) -> ActivityPhase {
        ActivityPhase::from_progress(self.progress_at(now))
    }

    /// 一行机械描述：看直播《深夜电台》（七海Nana7mi）
    fn describe_line(&self) -> String {
        let Some(title) = crate::world::sanitize_prompt_input(&self.title, 30) else {
            return self.kind.describe().to_string();
        };
        format!("{}《{}》", self.kind.describe(), title)
    }

    fn push_fact(&mut self, line: String) {
        self.facts.push(line);
        if self.facts.len() > FACT_CAP {
            let drop = self.facts.len() - FACT_CAP;
            self.facts.drain(..drop);
            // 游标跟着素材一起回退：旧素材被挤掉后不把新素材误算成看过的
            self.looked_facts = self.looked_facts.saturating_sub(drop);
        }
    }

    /// 看直播的「看一眼」到点没有：到点就记下这次看的时刻并取出上次之后的新素材
    ///
    /// `interval` 为 0 表示关闭；小于 60 秒按 60 秒。旧会话没有 `last_look_at`
    /// 时以开始时刻为基准，避免升级后一上来就补发。
    fn take_look(&mut self, now: u64, interval: u64) -> Option<Vec<String>> {
        if self.kind != ActivityKind::WatchLive || interval == 0 {
            return None;
        }
        let base = if self.last_look_at == 0 {
            self.started_at
        } else {
            self.last_look_at
        };
        if now.saturating_sub(base) < interval.max(60) {
            return None;
        }
        self.last_look_at = now;
        let start = self.looked_facts.min(self.facts.len());
        let fresh = self.facts[start..].to_vec();
        self.looked_facts = self.facts.len();
        Some(fresh)
    }

    /// 「看一眼」入意识流的一行机械转述：多久了、此刻现场是什么、刚看到什么
    fn look_line(&self, now: u64, name: &str, brief: &str, fresh: &[String]) -> String {
        let minutes = self.elapsed_secs(now).div_ceil(60).max(1);
        let name = crate::world::sanitize_prompt_input(name, 32)
            .unwrap_or_else(|| "直播间".to_string());
        let brief = crate::world::sanitize_prompt_input(brief, 120).unwrap_or_default();
        let mut line = format!(
            "[看直播·{name} {}] 看了 {minutes} 分钟：{brief}",
            util::hh_mm(now)
        );
        let sample: Vec<String> = fresh
            .iter()
            .rev()
            .take(LOOK_FACTS_IN_STREAM)
            .filter_map(|fact| crate::world::sanitize_prompt_input(fact, 100))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if !sample.is_empty() {
            line.push_str(&format!("；刚看到 {}", sample.join(" / ")));
        }
        line
    }
}

// ── 状态（当前会话 + 落盘恢复） ─────────────────────────────────

#[derive(Debug, Default, Serialize, Deserialize)]
struct ActivityStore {
    #[serde(default)]
    current: Option<ActivitySession>,
}

static STATE: Mutex<Option<ActivityStore>> = Mutex::new(None);

fn store_path() -> std::path::PathBuf {
    config::data_dir().join("mind").join("activity.json")
}

fn with_store<R>(f: impl FnOnce(&mut ActivityStore) -> R) -> R {
    let mut guard = STATE.lock_recover();
    let store = guard.get_or_insert_with(|| util::load_at(&store_path(), "activity"));
    f(store)
}

// ── 开合 ────────────────────────────────────────────────────────

/// 开始一件事（非直播类）。已在做别的就先收尾。
///
/// 返回给她的确认文字（机械事实，不带抒情）。
pub(crate) fn begin(kind: ActivityKind, title: &str) -> String {
    if kind == ActivityKind::WatchLive {
        // 看直播必须绑定真实房间，走专门的入口
        return match begin_watch_live() {
            Ok(text) => text,
            Err(text) => text,
        };
    }
    let now = util::now_secs();
    let title = crate::world::sanitize_prompt_input(title, 30).unwrap_or_default();
    let session = ActivitySession::new(kind, title, None, now);
    let line = session.describe_line();
    let handover = install_session(session);
    let mut out = String::new();
    if let Some(previous) = handover {
        // 手上的事没做完就被放下：照实收尾入流
        let dropped = finish_session(&previous, now);
        out.push_str(&format!("（{dropped}先放下了）"));
    }
    info!(kind = kind.token(), title = %line, "activity: started");
    out.push_str(&format!("开始：{line}。"));
    crate::mind::push_acted(format!("开始{line}"));
    out
}

/// 替换当前活动并立即落盘，返回被替下的一件事
fn install_session(session: ActivitySession) -> Option<ActivitySession> {
    with_store(|store| {
        let previous = store.current.replace(session);
        util::save_at(&store_path(), "activity", store);
        previous
    })
}

/// 开始看直播：绑定一个**此刻真的在播**的真实房间
///
/// 没有房间在播就诚实地说没有——"我在看直播"必须是真的。
pub(crate) fn begin_watch_live() -> Result<String, String> {
    // 先巡一圈：她要知道"此刻"的真实状态，而不是上次巡到的旧闻
    crate::world::refresh_now();
    let rooms = crate::world::live_brief();
    if rooms.is_empty() {
        return Err("你想看的直播这会儿都没开。".to_string());
    }
    let Some((picked, state)) = rooms.iter().find_map(|room| {
        let state = room.state.as_ref()?;
        state.is_live().then(|| (room, state.clone()))
    }) else {
        return Err("你关注的房间这会儿都没在播。".to_string());
    };
    let now = util::now_secs();
    let session = ActivitySession::new(
        ActivityKind::WatchLive,
        state.title.clone(),
        Some(picked.room_id),
        now,
    );
    let line = session.describe_line();
    let handover = install_session(session);
    if let Some(previous) = handover {
        finish_session(&previous, now);
    }
    info!(room_id = picked.room_id, title = %state.title, "activity: 开始看直播");
    crate::mind::push_acted(format!("看起了直播：{}（{}）", state.brief(), picked.name));
    Ok(format!(
        "开始看：{line}（{} 的直播间，{}）。",
        picked.name,
        state.brief()
    ))
}

/// 收尾手上正在做的事
///
/// 返回给她的一句确认；素材汇成一条经历入流（供回忆/日记引用）。
pub(crate) fn stop() -> Option<String> {
    let now = util::now_secs();
    let finished = with_store(|store| {
        let session = store.current.take();
        util::save_at(&store_path(), "activity", store);
        session
    })?;
    Some(finish_session(&finished, now))
}

/// 把一个会话记成已发生的事：日志 + 一句行动 + 素材入流，返回收尾句
fn finish_session(session: &ActivitySession, now: u64) -> String {
    let line = session.describe_line();
    let minutes = session.elapsed_secs(now).div_ceil(60).max(1);
    info!(kind = session.kind.token(), minutes, "activity: finished");
    crate::mind::push_acted(format!("{line}告一段落"));
    finish_sensation(&line, &session.facts, minutes);
    format!("{line}（{minutes} 分钟）")
}

/// 下播事件：她若正在看这个房间，这件事到此为止
pub(crate) fn on_live_ended(room_id: u64) {
    let watching = with_store(|store| {
        store
            .current
            .as_ref()
            .is_some_and(|s| s.room_id == Some(room_id))
    });
    if watching {
        let _ = stop();
    }
}

/// 收尾时把素材汇成一条经历入流（转述 + 引号的机械事实）
fn finish_sensation(line: &str, facts: &[String], minutes: u64) {
    if minutes > 0 {
        crate::mind::stream::push(crate::mind::StreamEvent::new(
            crate::mind::StreamKind::Sensation,
            format!("[回看] {line}（{minutes} 分钟）"),
        ));
    }
    if facts.is_empty() {
        return;
    }
    let sample: Vec<&str> = facts.iter().rev().take(4).map(String::as_str).collect();
    crate::mind::stream::push(crate::mind::StreamEvent::new(
        crate::mind::StreamKind::Sensation,
        format!("[回看] {line}期间的片段：{}", sample.join(" / ")),
    ));
}

// ── 素材 ────────────────────────────────────────────────────────

/// 世界层递进来的事实（目前是弹幕）
///
/// 只有她正在看**同一个房间**时才算数：不在场就听不到。
pub(crate) fn note_world_facts(room_id: u64, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    with_store(|store| {
        let Some(session) = store.current.as_mut() else {
            return;
        };
        if session.room_id != Some(room_id) {
            return;
        }
        for line in lines {
            session.push_fact(line.clone());
        }
        util::save_at(&store_path(), "activity", store);
    });
}

/// 看直播中途的「看一眼」：到点就把正在看的房间此刻的真实概况与上次之后
/// 新看到的素材记成一条感官入流。
///
/// 只在 `world.watch_glance_secs`（0 关闭）到点且她正在看**同一个房间**时发生；
/// 由既有世界巡视线程调用，不新增线程、不调用模型。
pub(crate) fn glance_live(room_id: u64, name: &str, brief: &str) {
    let interval = config::get().world.watch_glance_secs;
    let now = util::now_secs();
    let line = with_store(|store| {
        let session = store.current.as_mut()?;
        if session.room_id != Some(room_id) {
            return None;
        }
        let fresh = session.take_look(now, interval)?;
        let line = session.look_line(now, name, brief, &fresh);
        util::save_at(&store_path(), "activity", store);
        Some(line)
    });
    if let Some(line) = line {
        crate::mind::stream::push(crate::mind::stream::StreamEvent::new(
            crate::mind::stream::StreamKind::Sensation,
            line,
        ));
    }
}

// ── 呈现与占用 ──────────────────────────────────────────────────

/// prompt 里的"你正在做的事"块（体验呈现，不带行为指令）
pub(crate) fn context_block() -> Option<String> {
    let now = util::now_secs();
    let session = with_store(|store| store.current.clone())?;
    let minutes = session.elapsed_secs(now).div_ceil(60).max(1);
    let mut lines = vec![
        "# 你正在做的事".to_string(),
        format!(
            "{}（{}，已经 {} 分钟）——这件事正占着你的眼睛和手。",
            session.describe_line(),
            session.phase_at(now).label(),
            minutes
        ),
    ];
    if !session.facts.is_empty() {
        let start = session.facts.len().saturating_sub(FACTS_IN_PROMPT);
        let rendered: Vec<String> = session.facts[start..]
            .iter()
            .filter_map(|fact| crate::world::sanitize_prompt_input(fact, 100))
            .collect();
        if !rendered.is_empty() {
            lines.push(format!("刚刚真实发生：\n{}", rendered.join("\n")));
        }
    }
    // 此刻现场：量出来的在线轨迹 + 弹幕节奏——她说起这场时的“热闹/冷清”是有依据的
    if let Some(room_id) = session.room_id
        && let Some(texture) = crate::world::live_texture(room_id)
    {
        lines.push(format!("此刻现场：{texture}"));
    }
    Some(lines.join("\n"))
}

impl ActivityPhase {
    fn label(self) -> &'static str {
        match self {
            Self::JustStarted => "刚开始",
            Self::InProgress => "正投入",
            Self::NearEnd => "快到尾声",
        }
    }
}

/// 注意力占用 0.0~1.0：手上有事的人回消息更慢、话更少
pub(crate) fn occupancy() -> f32 {
    let now = util::now_secs();
    let Some(session) = with_store(|store| store.current.clone()) else {
        return 0.0;
    };
    let phase_factor = match session.phase_at(now) {
        ActivityPhase::JustStarted => 0.8,
        ActivityPhase::InProgress => 1.0,
        // 快结束了反而收心，开始留意周围
        ActivityPhase::NearEnd => 0.7,
    };
    session.kind.intensity() * phase_factor
}

/// 周期检查：到点自动收尾（活动不该永远挂着）
pub(crate) fn check_activity_progress() {
    let now = util::now_secs();
    let expired = with_store(|store| {
        let done = store
            .current
            .as_ref()
            .is_some_and(|s| now >= s.expires_at)
            .then(|| store.current.take());
        if done.is_some() {
            util::save_at(&store_path(), "activity", store);
        }
        done.flatten()
    });
    if let Some(session) = expired {
        debug!(kind = session.kind.token(), "activity: 到点收尾");
        finish_session(&session, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(kind: ActivityKind, now: u64) -> ActivitySession {
        ActivitySession::new(kind, "深夜电台".into(), Some(42), now)
    }

    #[test]
    fn tool_tokens_round_trip() {
        for kind in [
            ActivityKind::WatchLive,
            ActivityKind::Gaming,
            ActivityKind::Reading,
            ActivityKind::Training,
            ActivityKind::Eating,
            ActivityKind::Working,
            ActivityKind::Outing,
            ActivityKind::Bathing,
            ActivityKind::Sleeping,
            ActivityKind::Other,
        ] {
            assert_eq!(ActivityKind::from_token(kind.token()), Some(kind));
        }
        assert_eq!(ActivityKind::from_token("看直播"), None, "只认工具 token");
    }

    #[test]
    fn progress_and_phase_follow_the_clock() {
        let now = 1_000_000;
        let s = session(ActivityKind::WatchLive, now);
        assert_eq!(s.phase_at(now), ActivityPhase::JustStarted);
        // 一半处正投入
        let half = now + (s.expires_at - s.started_at) / 2;
        assert_eq!(s.phase_at(half), ActivityPhase::InProgress);
        // 八成处快到尾声
        let near = now + (s.expires_at - s.started_at) * 4 / 5;
        assert_eq!(s.phase_at(near), ActivityPhase::NearEnd);
    }

    #[test]
    fn facts_are_capped_and_prompt_shows_the_tail() {
        let mut s = session(ActivityKind::WatchLive, 0);
        for i in 0..FACT_CAP + 10 {
            s.push_fact(format!("[弹幕·路人{i}] “话”"));
        }
        assert_eq!(s.facts.len(), FACT_CAP, "素材表有上限");
        assert!(s.facts.last().expect("非空").contains("路人33"));
    }

    #[test]
    fn intensity_says_work_costs_more_attention_than_eating() {
        assert!(ActivityKind::Working.intensity() > ActivityKind::Eating.intensity());
        assert!(ActivityKind::Sleeping.intensity() >= 1.0);
    }

    #[test]
    fn describe_line_carries_the_real_title() {
        let s = session(ActivityKind::WatchLive, 0);
        assert_eq!(s.describe_line(), "看直播《深夜电台》");
        let mut bare = session(ActivityKind::Other, 0);
        bare.title = String::new();
        assert_eq!(bare.describe_line(), "手上的事");
    }

    #[test]
    fn look_fires_on_its_own_clock_and_only_while_watching() {
        let start = 1_000_000;
        let mut s = session(ActivityKind::WatchLive, start);
        s.push_fact("甲".into());
        assert!(s.take_look(start + 599, 600).is_none(), "没到点不看");
        let fresh = s.take_look(start + 600, 600).expect("到点看一眼");
        assert_eq!(fresh, vec!["甲".to_string()]);
        assert!(s.take_look(start + 900, 600).is_none(), "看完重新计时");
        s.push_fact("乙".into());
        let fresh = s.take_look(start + 1200, 600).expect("下一眼");
        assert_eq!(fresh, vec!["乙".to_string()], "只带上一次之后新看到的");
        let mut other = session(ActivityKind::Gaming, start);
        assert!(other.take_look(start + 7200, 600).is_none(), "只有看直播有这个节奏");
        assert!(s.take_look(start + 1800, 0).is_none(), "间隔 0 关闭");
    }

    #[test]
    fn old_session_without_look_fields_starts_from_watch_start() {
        let start = 1_000_000;
        let mut s = session(ActivityKind::WatchLive, start);
        s.last_look_at = 0;
        assert!(s.take_look(start + 599, 600).is_none());
        assert!(s.take_look(start + 600, 600).is_some());
    }

    #[test]
    fn look_marker_survives_fact_trimming() {
        let start = 1_000_000;
        let mut s = session(ActivityKind::WatchLive, start);
        for i in 0..FACT_CAP {
            s.push_fact(format!("旧{i}"));
        }
        let _ = s.take_look(start + 600, 600).expect("到点");
        for i in 0..10 {
            s.push_fact(format!("新{i}"));
        }
        let fresh = s.take_look(start + 1200, 600).expect("到点");
        assert_eq!(fresh.len(), 10, "只算上次之后新到的");
        assert!(fresh[0].contains("新0"), "{fresh:?}");
        assert!(fresh[9].contains("新9"), "{fresh:?}");
    }

    #[test]
    fn look_line_reports_when_where_and_what() {
        let start = 1_000_000;
        let s = session(ActivityKind::WatchLive, start);
        let bare = s.look_line(start + 600, "七海", "《深夜电台》在线 120 人", &[]);
        assert!(bare.contains("[看直播·七海 "), "{bare}");
        assert!(bare.contains("看了 10 分钟"), "{bare}");
        assert!(bare.contains("《深夜电台》在线 120 人"), "{bare}");
        assert!(!bare.contains("刚看到"), "{bare}");
        let fresh = vec![
            "甲".to_string(),
            "乙".to_string(),
            "丙".to_string(),
            "丁".to_string(),
        ];
        let line = s.look_line(start + 600, "七海", "《深夜电台》", &fresh);
        assert!(line.contains("刚看到"), "{line}");
        assert!(line.contains("乙") && line.contains("丁"), "只带最近三条：{line}");
        assert!(!line.contains("甲"), "不把整段素材搬进流：{line}");
    }
}
