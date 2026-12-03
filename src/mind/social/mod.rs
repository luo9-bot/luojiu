//! L4 Social World Model：群聊作为一个持续社会环境的世界模型（方案书 v3 §三）
//!
//! 她在群里生活，不是处理消息。本模块为她持续维护一份社会感知：
//! - 谁在热聊、谁走了（参与者注意力，指数衰减）
//! - 现在有几条线在聊、哪条热哪条凉（话题线程，实词 + 时间连续性分割）
//! - 谁和谁熟（PairBond，一来一往累积）
//! - 有没有人在等她（未回应的提问）
//! - 她开口后有没有人接（被忽略感——连续人格的原料）
//!
//! 实现纪律（§1.1 第四命题）：
//! - 世界模型是**感知层**，不是决策层——只被两种方式消费：
//!   门控（低分不唤醒，"这轮没注意到"）与感官注入（[`context_block`]）。
//! - 零 LLM、零网络；纯逻辑与 IO 严格分离，单测全部走纯函数。
//! - 消息入口在 1ms 主循环上：**observe 纯内存更新，不碰磁盘**；
//!   状态由周期 tick（60s）统一落盘，读写经全局锁保证一致。

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::config;
use crate::mind::recall::{STOPWORDS, topic_overlap};
use crate::util;

// ── 常量（命名常量不进 config，有需要再提升）────────────────────

/// 并行话题上限
const MAX_THREADS: usize = 5;
/// 线程内保留的转述条数
const THREAD_MAX_MESSAGES: usize = 6;
/// 15 分钟无消息 → 强度减半的时间常数
const THREAD_IDLE_SECS: f32 = 900.0;
/// 1 小时无消息 → 关闭移除
const THREAD_CLOSE_SECS: u64 = 3600;
/// 归入既有线程所需的实词命中数
const MATCH_THRESHOLD: usize = 2;
/// 时间连续性：距线程上一条消息不超过该时长时，命中 1 个实词即可归入
/// （真人对话的连续性首先是时间性的：紧跟的回复几乎必然属于当前这条线）
const RECENT_JOIN_SECS: u64 = 90;
/// 短回复判定阈值：实词数低于它的消息只做时间挂靠，永不新建线程
const SHORT_CONTENT_CHARS: usize = 2;
/// 注意力时间常数（秒）：20 分钟衰减到 ~37%
const ATTENTION_TAU: f32 = 1200.0;
/// PairBond 上限
const PAIR_BOND_MAX: f32 = 1.0;
/// 参与者超过该时长无消息即从状态中淡出
const PARTICIPANT_TTL_SECS: u64 = 24 * 3600;

/// 注意力信号权重
const SIGNAL_PLAIN_MESSAGE: f32 = 0.15;
const SIGNAL_NAMED: f32 = 0.30;
const SIGNAL_AT: f32 = 0.70;
const SIGNAL_QUESTION_TO_BOT: f32 = 0.50;
const SIGNAL_ANSWERED_BY_PEER: f32 = 0.40;

/// 话题归入时线程强度的增量
const INTENSITY_STEP: f32 = 0.25;
/// 新建线程的初始强度
const INTENSITY_SPAWN: f32 = 0.3;
/// 感官渲染的"活跃"阈值：全部线程低于此值视为无事发生
const CONTEXT_MIN_INTENSITY: f32 = 0.15;

// ── SpeakScore 权重 ─────────────────────────────────────────────

/// 标定依据（2026-09-16~18 真实群聊回放）：旧权重下被门控拦下的 78 个
/// 批次最高分只有 0.2948，而门限是 0.30——裕度几乎为零，沉默与否由
/// 常量取整决定。根因是"刚说过话"的两个惩罚项（0.20 + 0.15）在密集群
/// 里长期全额生效：越热闹越说不上话。
///
/// 现在把这两个惩罚减半、时间尺度拉开（社交风险 10 分钟；连续发言按
/// 指数衰减而非布尔），并给"她在跟进一段对话"一个正项——被回应时说话
/// 是自然的，不该只被惩罚。
const W_TOPIC_RELEVANCE: f32 = 0.30;
const W_ATTENTION_MAX: f32 = 0.20;
const W_UNANSWERED: f32 = 0.15;
const W_INTIMACY: f32 = 0.15;
const W_FRESHNESS: f32 = 0.10;
/// 被点名/被跟进：由轮次焦点给出，是"该她说话"最硬的信号
const W_ADDRESSING: f32 = 0.25;
const W_FATIGUE: f32 = 0.15;
const W_SOCIAL_RISK: f32 = 0.10;
const W_RECENT_REPLY: f32 = 0.08;

/// 门限默认值。刻意落在评分分布的低分位，而不是压在"最该说的话"上：
/// 说不说最终由她自己在表达里决定，门控只用来挡明显不值得叫醒她的噪声。
pub(crate) const DEFAULT_SPEAK_GATE: f32 = 0.18;

/// 当前生效的开口门限（配置可覆盖默认值）
pub(crate) fn speak_gate() -> f32 {
    crate::config::get().humanity.speak_gate
}

/// 话题相关度的饱和分母：命中数达到它即记满分
const RELEVANCE_SATURATION: f32 = 6.0;
/// 线程新鲜窗口：最热线程该时长内有消息视为"正热"
const FRESH_WINDOW_SECS: u64 = 300;
/// 社交风险窗口：她该时长内说过话，再插话有风险
const SOCIAL_RISK_WINDOW_SECS: u64 = 600;
/// 连续发言窗口与衰减时间常数
///
/// 旧实现只有一个布尔（180 秒内说过就扣满），"1 分钟前回过"与
/// "2 分 59 秒前回过"惩罚完全相同，3 分钟一到又突然清零。
/// 改成随时间连续衰减："刚回完"扣得多、"聊了一会儿"扣得少。
const RECENT_REPLY_WINDOW_SECS: u64 = 600;
const RECENT_REPLY_TAU_SECS: f32 = 180.0;
/// 她发言后对方继续说话算"被回应"的窗口
const ANSWERED_WINDOW_SECS: u64 = 300;
/// PairBond 相邻一问一答的窗口
const ADJACENT_REPLY_SECS: u64 = 60;
/// 被忽略感的观察窗口：她开口后该时长内没人接就算挂在那里
const IGNORED_WINDOW_SECS: u64 = 600;

// ── 模型 ───────────────────────────────────────────────────────

/// 一个群的完整社会状态
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct SocialState {
    /// 参与者注意力表
    #[serde(default)]
    pub participants: HashMap<u64, Participant>,
    /// 活跃话题线程（最多 MAX_THREADS 个）
    #[serde(default)]
    pub topics: Vec<TopicThread>,
    /// 说话人熟悉度（无向；外层 key = 较小 uid，内层 key = 较大 uid）
    #[serde(default)]
    pub bonds: HashMap<u64, HashMap<u64, f32>>,
    /// 线程 id 分配器
    #[serde(default)]
    pub next_thread_id: usize,
    /// 上次整表衰减时间（unix 秒）
    #[serde(default)]
    pub updated_at: u64,
    /// 她最近一次开口的踪迹（被忽略感的锚点）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_bot_speech: Option<BotSpeechTrace>,
    /// 自她上次开口后没人接她话的消息数
    #[serde(default)]
    pub ignored_streak: u32,
}

/// 群聊参与者的注意力状态
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Participant {
    /// 0.0~1.0，指数衰减
    #[serde(default)]
    pub attention: f32,
    /// 最近一次发言（unix 秒）
    #[serde(default)]
    pub last_seen: u64,
}

/// 一个话题线程：一条并行展开的对话线
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TopicThread {
    pub id: usize,
    /// 话题标题：消息中的实词片段（≤10 字，无 LLM，只用于展示与匹配）
    pub title: String,
    pub participants: Vec<u64>,
    /// 0~1，消息密度滑窗值
    pub intensity: f32,
    /// 最近活跃（unix 秒）
    pub last_active: u64,
    /// 线程内最近的转述（旧在上，≤THREAD_MAX_MESSAGES 条）
    pub transcript: Vec<TranscriptLine>,
    /// 未回应的提问
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unanswered: Option<Question>,
    /// 线程内最近一条消息的发言人（PairBond 相邻判定用）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_speaker: Option<u64>,
    /// 线程内最近一条消息的时间（unix 秒）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_msg_at: Option<u64>,
}

/// 线程转述的一行：谁说了什么。
/// 结构化而非裸字符串：拉黑清洗可按 speaker 精确过滤，
/// 她自己的发言（is_bot）在线程里一眼可见——"我刚说过什么"。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TranscriptLine {
    pub speaker: u64,
    pub name: String,
    pub text: String,
    /// 她自己说的话
    #[serde(default)]
    pub is_bot: bool,
}

/// 未回应的提问：有人在等
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Question {
    pub from: u64,
    /// 原文（≤60 字，保留 @ 码以判断是否指向她）
    pub text: String,
}

/// 她最近一次开口的踪迹
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BotSpeechTrace {
    pub at: u64,
    /// 当时挂进去的线程（None = 当时群里没有活跃线）
    pub thread_id: Option<usize>,
}

// ── 内存态（主循环零 IO）───────────────────────────────────────

static STORE_LOCK: Mutex<()> = Mutex::new(());
static STATES: Mutex<Option<HashMap<u64, SocialState>>> = Mutex::new(None);

fn social_path(group_id: u64) -> PathBuf {
    config::data_dir()
        .join("mind")
        .join("social")
        .join(format!("{group_id}.json"))
}

/// 从磁盘读一份状态（缺失/损坏按空处理）
fn load_state_from_disk(group_id: u64) -> SocialState {
    let Ok(content) = fs::read_to_string(social_path(group_id)) else {
        return SocialState::default();
    };
    match serde_json::from_str::<SocialState>(&content) {
        Ok(state) => state,
        Err(e) => {
            warn!(group_id, error = %e, "social: 状态解析失败，按空处理");
            SocialState::default()
        }
    }
}

/// 落盘一份状态（原子写：临时文件 → fsync → rename，中断可恢复）
fn save_state_to_disk(group_id: u64, state: &SocialState) {
    let Ok(json) = serde_json::to_string(state) else {
        warn!(group_id, "social: 状态序列化失败");
        return;
    };
    if let Err(e) = crate::util::atomic_write(social_path(group_id), json) {
        warn!(group_id, error = %e, "social: 状态落盘失败");
    }
}

/// 拿到某群的内存状态句柄：无则从磁盘惰性加载
fn with_state<R>(group_id: u64, f: impl FnOnce(&mut SocialState) -> R) -> R {
    let _lock = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut states = STATES.lock().unwrap_or_else(|e| e.into_inner());
    let map = states.get_or_insert_with(HashMap::new);
    let state = map
        .entry(group_id)
        .or_insert_with(|| load_state_from_disk(group_id));
    f(state)
}

// ── 文本判定（纯函数）──────────────────────────────────────────

/// 消息中可归线的实词数（虚词/标点/空白不算——"哈哈哈"是零）
fn content_char_count(text: &str) -> usize {
    text.chars()
        .filter(|c| c.is_alphanumeric() && !STOPWORDS.contains(*c))
        .count()
}

/// 话题标题：取前 20 字，删停用字/标点/空白，截前 10 字；全虚词则取原文前 6 字
fn extract_title(text: &str) -> String {
    let head: String = text.chars().take(20).collect();
    let stripped: String = head
        .chars()
        .filter(|c| c.is_alphanumeric() && !STOPWORDS.contains(*c))
        .collect();
    let title: String = stripped.chars().take(10).collect();
    if title.is_empty() {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .take(6)
            .collect()
    } else {
        title
    }
}

/// 提问检测：含"？/?"、"X不X"正反问（你来不来/玩不玩）、固定疑问结构、
/// 或以疑问词结尾
fn is_question(text: &str) -> bool {
    let trimmed = text.trim_end();
    if trimmed.contains('？') || trimmed.contains('?') {
        return true;
    }
    if ["有没有", "是不是", "能不能", "要不要"]
        .iter()
        .any(|p| trimmed.contains(p))
    {
        return true;
    }
    // "X不X" 正反问：来不来、玩不玩、好不好（是/要/能已列于上面固定结构）
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.windows(3).any(|w| w[1] == '不' && w[0] == w[2]) {
        return true;
    }
    trimmed.ends_with("怎么")
        || trimmed.ends_with("多少")
        || trimmed
            .chars()
            .last()
            .is_some_and(|c| "吗呢谁几".contains(c))
}

/// 消息是否 @ 她
fn ats_bot(text: &str, self_qq: u64) -> bool {
    self_qq > 0 && text.contains(&format!("[CQ:at,qq={self_qq}]"))
}

/// 提问是否在等她（@她或点了她的名字）
fn question_targets_bot(q: &Question, self_qq: u64, bot_name: &str) -> bool {
    ats_bot(&q.text, self_qq) || util::mentions_name(&q.text, bot_name)
}

/// 转述文本上限：线程里只需要最近的话
fn clamp_text(text: &str) -> String {
    text.chars().take(60).collect()
}

/// bond 的无向 key 归一化：(小 uid, 大 uid)
fn bond_key(a: u64, b: u64) -> (u64, u64) {
    if a <= b { (a, b) } else { (b, a) }
}

fn bump_bond(bonds: &mut HashMap<u64, HashMap<u64, f32>>, a: u64, b: u64, delta: f32) {
    let (outer, inner) = bond_key(a, b);
    let entry = bonds.entry(outer).or_default();
    let value = entry.entry(inner).or_default();
    *value = (*value + delta).min(PAIR_BOND_MAX);
}

/// 判读一对接话人之间的关系档位
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BondLevel {
    /// ≥0.5 熟络
    Close,
    /// ≥0.25 认识
    Known,
    /// 陌生
    Stranger,
}

pub(crate) fn bond_level(familiarity: f32) -> BondLevel {
    if familiarity >= 0.5 {
        BondLevel::Close
    } else if familiarity >= 0.25 {
        BondLevel::Known
    } else {
        BondLevel::Stranger
    }
}

// ── 观察（核心逻辑，纯函数）────────────────────────────────────

/// 观察上下文：由调用方提供环境取值，保持核心逻辑可测
pub(crate) struct ObserveCtx<'a> {
    pub self_qq: u64,
    pub bot_name: &'a str,
    /// 发言者显示名（None → uid）
    pub display_name: Option<String>,
    /// 她 N 秒内是否回过这个人的话（被回应信号）
    pub is_follow_up: Box<dyn Fn(u64, u64) -> bool + 'a>,
}

/// 处理一条群消息对社会状态的影响。
///
/// 顺序：注意力 → 线程匹配归入/新建 → 提问检测 → PairBond → 被忽略感。
pub(crate) fn observe_event(
    state: &mut SocialState,
    ctx: &ObserveCtx,
    user_id: u64,
    text: &str,
    ts: u64,
) {
    if user_id == 0 || text.trim().is_empty() {
        return;
    }
    let self_qq = ctx.self_qq;
    let bot_name = ctx.bot_name;

    // ── 1. 参与者注意力：先衰减再叠加信号 ──
    let mut signal = SIGNAL_PLAIN_MESSAGE;
    if util::mentions_name(text, bot_name) {
        signal += SIGNAL_NAMED;
    }
    if ats_bot(text, self_qq) {
        signal += SIGNAL_AT;
    }
    // 之前发出、还没人接、且在等她的提问 → 她被点名了
    let waiting_on_her = state
        .topics
        .iter()
        .filter_map(|t| t.unanswered.as_ref())
        .any(|q| question_targets_bot(q, self_qq, bot_name));
    if waiting_on_her {
        signal += SIGNAL_QUESTION_TO_BOT;
    }
    // 她刚回过话，对方跟上来继续说——这是被回应
    if (ctx.is_follow_up)(user_id, ANSWERED_WINDOW_SECS) {
        signal += SIGNAL_ANSWERED_BY_PEER;
    }
    let p = state.participants.entry(user_id).or_default();
    p.attention = decay_value(p.attention, ts.saturating_sub(p.last_seen));
    p.attention = (p.attention + signal).clamp(0.0, 1.0);
    p.last_seen = ts;

    // 纯噪声（哈哈哈、纯表情、[图片]）：是社交出席，但不携带话题信息。
    // 只更新注意力与被忽略感，不进线程模型——避免垃圾线程碎片化。
    let text_core = text.replace("[图片]", "");
    let core_chars = content_char_count(&text_core);
    let called_her = called_her(ctx, text);
    if core_chars == 0 && !called_her && !is_question(&text_core) {
        note_engagement(state, user_id, None, ctx, text, ts);
        return;
    }

    // ── 2. 线程归属：实词命中 + 时间连续性 ──
    // ≥2 实词命中随时可归入；≥1 命中且时间紧跟（≤RECENT_JOIN_SECS）也算——
    // 紧跟的回复几乎必然属于当前这条线，这正是"回复 20 秒前旧话题"的解药。
    let best = state
        .topics
        .iter()
        .rev()
        .map(|t| {
            let corpus = format!(
                "{} {}",
                t.title,
                t.transcript
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            (t.id, t.last_msg_at, topic_overlap(&corpus, &text_core))
        })
        .filter(|&(_, last_at, hits)| {
            let contiguous = last_at.is_some_and(|at| ts.saturating_sub(at) <= RECENT_JOIN_SECS);
            hits >= MATCH_THRESHOLD || (hits >= 1 && contiguous)
        })
        .max_by_key(|&(_, _, hits)| hits)
        .map(|(id, _, _)| id);

    // 短回复（实词不足，如"来/嗯/好"）：紧跟某条线时挂靠为对它的参与，
    // 不转述、不开新线；无线可依时整个忽略——单字不该成为话题。
    let short_reply = best.is_none() && core_chars < SHORT_CONTENT_CHARS;
    let attach_target = if short_reply {
        state
            .topics
            .iter()
            .filter(|t| {
                t.last_msg_at
                    .is_some_and(|at| ts.saturating_sub(at) <= RECENT_JOIN_SECS)
            })
            .max_by_key(|t| t.last_msg_at.unwrap_or(0))
            .map(|t| t.id)
    } else {
        None
    };

    let joined = best
        .map(|id| (id, true))
        .or(attach_target.map(|id| (id, false)));

    let name = ctx
        .display_name
        .clone()
        .unwrap_or_else(|| user_id.to_string());

    match joined {
        Some((id, push_line)) => {
            // ── 3. 归入/挂靠既有线程 ──
            let Some(thread) = state.topics.iter_mut().find(|t| t.id == id) else {
                // 理论不可达：id 来自同一列表的迭代；防御性跳过
                return;
            };
            // 上一条留下提问且本条发言人不同 → 这是回应，有人等的事解决了
            if thread
                .unanswered
                .as_ref()
                .is_some_and(|q| q.from != user_id)
            {
                thread.unanswered = None;
            }
            // PairBond：相邻一问一答 +0.05，同线程共同出现 +0.01
            let adjacent = thread.last_speaker.is_some_and(|prev| prev != user_id)
                && thread
                    .last_msg_at
                    .is_some_and(|at| ts.saturating_sub(at) <= ADJACENT_REPLY_SECS);
            let mates: Vec<u64> = thread
                .participants
                .iter()
                .copied()
                .filter(|&m| m != user_id)
                .collect();
            for mate in mates {
                let bond = if adjacent && thread.last_speaker == Some(mate) {
                    0.05
                } else {
                    0.01
                };
                bump_bond(&mut state.bonds, mate, user_id, bond);
            }
            if push_line {
                push_transcript(
                    &mut thread.transcript,
                    TranscriptLine {
                        speaker: user_id,
                        name,
                        text: clamp_text(&text_core),
                        is_bot: false,
                    },
                );
            }
            if !thread.participants.contains(&user_id) {
                thread.participants.push(user_id);
            }
            thread.intensity = (thread.intensity + INTENSITY_STEP).min(1.0);
            thread.last_active = ts;
            thread.last_speaker = Some(user_id);
            thread.last_msg_at = Some(ts);
            note_engagement(state, user_id, Some(id), ctx, text, ts);
        }
        None if short_reply => {
            // 短回复但无线可依：只算出席
            note_engagement(state, user_id, None, ctx, text, ts);
        }
        None => {
            // ── 4. 新建线程；超出上限时移除最久不活跃的 ──
            if state.topics.len() >= MAX_THREADS
                && let Some(victim) = state
                    .topics
                    .iter()
                    .min_by_key(|t| t.last_active)
                    .map(|t| t.id)
            {
                state.topics.retain(|t| t.id != victim);
            }
            let id = state.next_thread_id;
            state.next_thread_id += 1;
            state.topics.push(TopicThread {
                id,
                title: extract_title(&text_core),
                participants: vec![user_id],
                intensity: INTENSITY_SPAWN,
                last_active: ts,
                transcript: vec![TranscriptLine {
                    speaker: user_id,
                    name,
                    text: clamp_text(&text_core),
                    is_bot: false,
                }],
                unanswered: None,
                last_speaker: Some(user_id),
                last_msg_at: Some(ts),
            });
            note_engagement(state, user_id, Some(id), ctx, text, ts);
        }
    }

    // ── 5. 提问检测：本条是否留下一个"有人在等"的提问 ──
    if is_question(&text_core)
        && let Some(thread) = state
            .topics
            .iter_mut()
            .find(|t| t.last_speaker == Some(user_id) && t.last_msg_at == Some(ts))
    {
        thread.unanswered = Some(Question {
            from: user_id,
            text: clamp_text(&text_core),
        });
    }
}

/// 记录"这条消息是否接了她的话"——被忽略感在这里生长或消解
fn note_engagement(
    state: &mut SocialState,
    user_id: u64,
    joined_thread: Option<usize>,
    ctx: &ObserveCtx,
    text: &str,
    ts: u64,
) {
    let Some(trace) = &state.last_bot_speech else {
        return;
    };
    let in_window = ts.saturating_sub(trace.at) <= IGNORED_WINDOW_SECS;
    let engaged = called_her(ctx, text)
        || (ctx.is_follow_up)(user_id, IGNORED_WINDOW_SECS)
        || matches!((trace.thread_id, joined_thread), (Some(t), Some(j)) if t == j);
    if engaged {
        state.last_bot_speech = None;
        state.ignored_streak = 0;
    } else if in_window {
        state.ignored_streak = state.ignored_streak.saturating_add(1);
    }
}

fn called_her(ctx: &ObserveCtx, text: &str) -> bool {
    util::mentions_name(text, ctx.bot_name) || ats_bot(text, ctx.self_qq)
}

fn push_transcript(transcript: &mut Vec<TranscriptLine>, line: TranscriptLine) {
    transcript.push(line);
    if transcript.len() > THREAD_MAX_MESSAGES {
        let drop = transcript.len() - THREAD_MAX_MESSAGES;
        transcript.drain(..drop);
    }
}

// ── 衰减与生命周期（纯函数）────────────────────────────────────

/// 指数衰减：value × exp(-Δt / τ)
fn decay_value(value: f32, elapsed_secs: u64) -> f32 {
    let dt = elapsed_secs as f32;
    value * (-dt / ATTENTION_TAU).exp()
}

/// 周期维护：全表注意力衰减 + 线程强度衰减/关闭 + 参与者淡出
pub(crate) fn evolve(state: &mut SocialState, now: u64) {
    let elapsed = now.saturating_sub(state.updated_at);
    for p in state.participants.values_mut() {
        p.attention = decay_value(p.attention, elapsed);
    }
    state
        .participants
        .retain(|_, p| now.saturating_sub(p.last_seen) < PARTICIPANT_TTL_SECS);

    state.topics.retain(|t| {
        let since = now.saturating_sub(t.last_active);
        since <= THREAD_CLOSE_SECS && (t.intensity > 0.08 || since < THREAD_IDLE_SECS as u64)
    });
    for t in &mut state.topics {
        let since = now.saturating_sub(t.last_active);
        t.intensity *= (-(since as f32) / THREAD_IDLE_SECS).exp();
    }

    state.updated_at = now;
}

// ── SpeakScore（纯函数）────────────────────────────────────────

/// 门控打分的输入（全部来自 SocialState + 既有状态系统，零 LLM）
pub(crate) struct SpeakScoreInput<'a> {
    /// 批次逐条消息 (说话人, 文本)——相关度逐条计算取最大，
    /// 避免跨话题拼接稀释命中
    pub utterances: &'a [(u64, &'a str)],
    /// 她的社交电量比例（0~1；未启用电量时传 1.0）
    pub battery_ratio: f32,
    /// 她与主要发言人的亲密度（0~1）
    pub intimacy: f32,
    /// 被点名/被跟进的强度（0.0 / 0.5 / 1.0），见 TurnFocus::addressing_strength
    pub addressing: f32,
    /// 她 N 秒内是否在本群说过话（由 SharedState 提供）
    pub spoke_within: Box<dyn Fn(u64) -> bool + 'a>,
    /// 她上次在本群说话距今多少秒（None = 从未或不可知）
    pub secs_since_spoke: Box<dyn Fn() -> Option<u64> + 'a>,
}

// ── 感官注入 ───────────────────────────────────────────────────

/// 强度档位词：很热 / 正聊 / 凉了
fn intensity_word(intensity: f32) -> &'static str {
    if intensity >= 0.6 {
        "很热"
    } else if intensity >= 0.3 {
        "正聊"
    } else {
        "凉了"
    }
}

/// 渲染"群里的势"感官块（感知语气，无指令；无活跃线程且无悬案时 None）。
///
/// `bot_spoke_ago`：她本群最近一次发言距今的秒数（None = 很久没说）。
pub(crate) fn render_context_block(
    state: &SocialState,
    now: u64,
    self_qq: u64,
    bot_spoke_ago: Option<u64>,
) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();

    let mut topics: Vec<&TopicThread> = state
        .topics
        .iter()
        .filter(|t| t.intensity >= CONTEXT_MIN_INTENSITY)
        .collect();
    topics.sort_by(|a, b| b.intensity.total_cmp(&a.intensity));

    if topics.len() >= 2 {
        lines.push("群里有几条话题线同时在走，别把不同人的话揉成一条".to_string());
    } else if topics.first().is_some_and(|topic| topic.intensity >= 0.6) {
        lines.push("群里现在比较热，大家接话很快".to_string());
    } else if !topics.is_empty() {
        lines.push("群里这会儿不算吵，接话可以自然一点".to_string());
    }

    for (i, t) in topics.iter().enumerate() {
        let names: Vec<String> = t
            .participants
            .iter()
            .filter(|&&uid| uid != self_qq)
            .map(|&uid| participant_name(state, uid, self_qq))
            .collect();
        let mut line = if i == 0 {
            format!("正在聊：「{}」（{}）", t.title, intensity_word(t.intensity))
        } else {
            format!(
                "另一条线：「{}」（{}）",
                t.title,
                intensity_word(t.intensity)
            )
        };
        if !names.is_empty() {
            line.push_str(&format!("——{} 在聊", names.join("、")));
        }
        if let Some(last) = t.transcript.last() {
            let who = if last.is_bot {
                "你".to_string()
            } else {
                last.name.clone()
            };
            line.push_str(&format!("；最近：{who}“{}”", last.text));
        }
        lines.push(line);

        // 未回应的提问单独成行："有人在等"
        if let Some(q) = &t.unanswered {
            let asker = participant_name(state, q.from, self_qq);
            lines.push(format!("有人在等：{asker}问“{}”还没人接", q.text));
        }
    }

    // 被忽略感：连续人格的原料——递给她，不替她决定怎么办
    if state.ignored_streak >= 1
        && state
            .last_bot_speech
            .as_ref()
            .is_some_and(|t| now.saturating_sub(t.at) <= IGNORED_WINDOW_SECS)
    {
        if state.ignored_streak >= 3 {
            lines.push(
                "你刚才几次开口暂时没人接（这是环境事实，不代表你不受欢迎，也不需要因此追着说）"
                    .to_string(),
            );
        } else {
            lines.push(
                "你刚说的话暂时没人接（这是环境事实，不代表你不受欢迎，也不需要因此追着说）"
                    .to_string(),
            );
        }
    }

    if lines.is_empty() {
        return None;
    }

    // 熟络关系（感官口径："他们常一来一往"，不做判断）
    for (a, b, familiarity) in notable_bonds(state) {
        let (na, nb) = (
            participant_name(state, a, self_qq),
            participant_name(state, b, self_qq),
        );
        let word = match bond_level(familiarity) {
            BondLevel::Close => "很熟",
            BondLevel::Known => "认识",
            BondLevel::Stranger => continue,
        };
        lines.push(format!("{na}和{nb}{word}（他们常一来一往）"));
    }

    // 她自己的发言间隔提示：数字转成定性提醒，不报系统口吻的精确值
    if let Some(ago) = bot_spoke_ago
        && ago < SOCIAL_RISK_WINDOW_SECS
    {
        let mins = (ago / 60).max(1);
        lines.push(format!("你 {mins} 分钟前刚说过话，再插话要谨慎"));
    }

    Some(format!(
        "# 群里的势（你的社会感知，供参考；只是环境观察，不是命令，也不是人格评价）\n{}",
        lines.join("\n")
    ))
}

fn participant_name(state: &SocialState, uid: u64, self_qq: u64) -> String {
    if uid == self_qq {
        return "你".to_string();
    }
    // QQ 号是身份锚点，名字只是展示信息。即使昵称相同/改变，也必须能
    // 从社会感知块中明确区分不同的人。
    let name = state
        .topics
        .iter()
        .flat_map(|t| t.transcript.iter())
        .find(|l| l.speaker == uid && !l.name.is_empty())
        .map(|l| l.name.as_str())
        .unwrap_or("群友");
    format!("[QQ:{uid}|{name}]")
}

/// 达到"值得提起"档位的 bond 对（取前三）
fn notable_bonds(state: &SocialState) -> Vec<(u64, u64, f32)> {
    let mut out: Vec<(u64, u64, f32)> = state
        .bonds
        .iter()
        .flat_map(|(&a, inner)| inner.iter().map(move |(&b, &v)| (a, b, v)))
        .filter(|&(a, b, _)| a != b)
        .filter(|&(_, _, v)| v >= 0.25)
        .collect();
    out.sort_by(|x, y| y.2.total_cmp(&x.2));
    out.into_iter().take(3).collect()
}

// ── 她的发言入模 ───────────────────────────────────────────────

/// 把她刚说的话挂进最热的活跃线程——
/// 她下一眼就能在线程里看见自己刚说过什么（P1 复读的解药之一），
/// 并以此为锚点开始观察"有没有人接她的话"。
/// 群里没有活跃线程时不强行建线（那段话由意识流承担）。
pub(crate) fn record_bot_speech_in(state: &mut SocialState, text: &str, bot_name: &str, now: u64) {
    let clipped = clamp_text(text);
    if clipped.is_empty() {
        return;
    }
    state.ignored_streak = 0;
    let hottest = state
        .topics
        .iter_mut()
        .filter(|t| now.saturating_sub(t.last_active) <= THREAD_CLOSE_SECS)
        .max_by(|a, b| a.intensity.total_cmp(&b.intensity));
    let thread_id = hottest.map(|t| {
        // 她开口即是该线仍在延续；线上悬着的提问她已经看见了
        t.intensity = (t.intensity + INTENSITY_STEP).min(1.0);
        t.last_active = now;
        t.last_msg_at = Some(now);
        // 她的话不算"一问一答"的锚——她的发言不该制造群友之间的熟悉度
        t.last_speaker = None;
        t.unanswered = None;
        push_transcript(
            &mut t.transcript,
            TranscriptLine {
                speaker: 0,
                name: bot_name.to_string(),
                text: clipped,
                is_bot: true,
            },
        );
        t.id
    });
    state.last_bot_speech = Some(BotSpeechTrace { at: now, thread_id });
}

// ── 清洗 ───────────────────────────────────────────────────────

/// 被拉黑用户的一切社会痕迹：participants、线程参与者、转述行、bonds
pub(crate) fn purge_user_in(state: &mut SocialState, user_id: u64) {
    state.participants.remove(&user_id);
    for t in &mut state.topics {
        t.participants.retain(|&uid| uid != user_id);
        t.transcript.retain(|l| l.speaker != user_id);
        if t.unanswered.as_ref().is_some_and(|q| q.from == user_id) {
            t.unanswered = None;
        }
        if t.last_speaker == Some(user_id) {
            t.last_speaker = None;
        }
    }
    state
        .topics
        .retain(|t| !t.participants.is_empty() || !t.transcript.is_empty());
    // 涉及他的 bond：以其为外层 key 的整条删除；作为内层 key 的逐个删除
    state.bonds.remove(&user_id);
    for inner_map in state.bonds.values_mut() {
        inner_map.remove(&user_id);
    }
    state.bonds.retain(|_, inner| !inner.is_empty());
}

// ── IO 包装（入口调用，observe 不落盘）─────────────────────────

/// 消息入口调用：观察一条群消息（纯内存更新，主循环零 IO）
pub(crate) fn observe_message(group_id: u64, user_id: u64, text: &str, ts: u64) {
    let cfg = config::get();
    let display_name = crate::person_info::get_display_name(user_id, group_id);
    let ctx = ObserveCtx {
        self_qq: cfg.self_qq,
        bot_name: &cfg.bot_name,
        display_name,
        is_follow_up: Box::new(move |uid, window| {
            crate::read_shared_state(|s| s.is_in_follow_up(group_id, uid, window))
        }),
    };
    with_state(group_id, |state| {
        observe_event(state, &ctx, user_id, text, ts);
        state.updated_at = util::now_secs();
    });
    debug!(group_id, user_id, "social: observed");
}

/// 周期维护：全表衰减 + 线程生命周期 + 落盘（check_periodic 对活跃群逐群调用）
pub(crate) fn tick(group_id: u64) {
    let snapshot = with_state(group_id, |state| {
        let had_content =
            !state.topics.is_empty() || !state.participants.is_empty() || state.next_thread_id > 0;
        if had_content {
            evolve(state, util::now_secs());
        }
        had_content.then(|| state.clone())
    });
    if let Some(state) = snapshot {
        save_state_to_disk(group_id, &state);
    }
}

/// 她刚说的话挂进最热线程（回复落地时调用，handler 线程，落盘代价可接受）
pub(crate) fn record_bot_speech(group_id: u64, text: &str) {
    let cfg = config::get();
    let snapshot = with_state(group_id, |state| {
        record_bot_speech_in(state, text, &cfg.bot_name, util::now_secs());
        state.updated_at = util::now_secs();
        state.clone()
    });
    save_state_to_disk(group_id, &snapshot);
}

/// 渲染"群里的势"感官块（voice::speak_group 注入用；无事发生时 None）
pub(crate) fn context_block(group_id: u64) -> Option<String> {
    let cfg = config::get();
    let spoke_ago = crate::read_shared_state(|s| s.last_reply_ago(group_id));
    with_state(group_id, |state| {
        render_context_block(state, util::now_secs(), cfg.self_qq, spoke_ago)
    })
}

/// 一次门控打分的完整分解
///
/// 打分本身是个加权和，但只有总分对调参毫无用处：门限该定在哪、
/// 哪个权重在真实群里长期压分，都必须看得见每一项。方案要求记录
/// `score_before_gate / gate_reason / selected_thread`，这里把"分数
/// 从哪来"一并留下——出问题时能直接回放复算，而不是猜。
#[derive(Debug, Clone, Copy)]
pub(crate) struct SpeakScoreBreakdown {
    /// 最终总分（用于与门限比较）
    pub total: f32,
    /// 话题相关度（0~1）
    pub topic_relevance: f32,
    /// 在场注意力最大值（0~1）
    pub attention_max: f32,
    /// 有人在等她的提问（0 或 1）
    pub unanswered_bonus: f32,
    /// 最热线程是否新鲜（0 或 1）
    pub thread_freshness: f32,
    /// 被点名/被跟进强度（0 / 0.5 / 1）
    pub addressing: f32,
    /// 疲劳（1 - 电量比例）
    pub fatigue: f32,
    /// 社交风险：她近期说过话（0 或 1）
    pub social_risk: f32,
    /// 连续发言惩罚（指数衰减后）
    pub recent_reply: f32,
    /// 她上次开口距今秒数（None = 从未或不可知）
    pub secs_since_spoke: Option<u64>,
}

impl SpeakScoreBreakdown {
    /// 单行可解析形态，便于从日志回放标定门限
    pub(crate) fn log_line(&self) -> String {
        format!(
            "total={:.4} relevance={:.3} attention={:.3} unanswered={:.0} fresh={:.0} addressing={:.2} fatigue={:.3} risk={:.0} recent={:.3} since_spoke={}",
            self.total,
            self.topic_relevance,
            self.attention_max,
            self.unanswered_bonus,
            self.thread_freshness,
            self.addressing,
            self.fatigue,
            self.social_risk,
            self.recent_reply,
            self.secs_since_spoke
                .map(|s| s.to_string())
                .unwrap_or_else(|| "-".to_string()),
        )
    }
}

/// 门控打分（`speak_and_deliver_group` 调用；被点名与危机路径不会进来）
///
/// `addressing` 来自 [`crate::conversation::turn::TurnFocus`]：1.0 = 有人
/// 点名找她，0.5 = 她刚回过的人在继续，0.0 = 谁也没冲她说话。
pub(crate) fn speak_score(
    group_id: u64,
    utterances: &[(u64, &str)],
    primary: u64,
    addressing: f32,
) -> SpeakScoreBreakdown {
    let cfg = config::get();
    let battery_ratio = if cfg.humanity.social_battery_enabled {
        crate::social_battery::level_percentage(&crate::social_battery::load())
    } else {
        1.0
    };
    let intimacy = crate::person_info::relationship::get_relationship(primary).intimacy;
    let input = SpeakScoreInput {
        utterances,
        battery_ratio,
        intimacy,
        addressing,
        spoke_within: Box::new(move |window| {
            crate::read_shared_state(|s| s.is_in_follow_up(group_id, 0, window))
        }),
        secs_since_spoke: Box::new(move || {
            crate::read_shared_state(|s| s.last_reply_ago(group_id))
        }),
    };
    let (bot_name, self_qq) = (cfg.bot_name.clone(), cfg.self_qq);
    let now = util::now_secs();
    let intimacy_component = W_INTIMACY * input.intimacy;
    with_state(group_id, |state| {
        let mut breakdown = speak_score_breakdown(state, now, &input, &bot_name, self_qq);
        // 亲密度不单独成项暴露（它是关系系统的输出），并入总分说明
        breakdown.total += intimacy_component;
        breakdown
    })
}

/// admin API：读取一份社会状态快照（供 WebUI 展示"群里的势"）
pub(crate) fn state_for_admin(group_id: u64) -> SocialState {
    with_state(group_id, |state| state.clone())
}

/// 磁盘上已有社会状态文件的群（含本进程未加载的）
pub(crate) fn known_group_ids() -> Vec<u64> {
    let mut ids: Vec<u64> = {
        let _lock = STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let states = STATES.lock().unwrap_or_else(|e| e.into_inner());
        states
            .as_ref()
            .map(|m| m.keys().copied().collect())
            .unwrap_or_default()
    };
    let dir = config::data_dir().join("mind").join("social");
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if let Ok(gid) = name.strip_suffix(".json").unwrap_or("").parse::<u64>() {
                ids.push(gid);
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// 被拉黑用户的一切社会痕迹清洗（内存 + 落盘，随零容忍/管理员拉黑调用）
pub(crate) fn purge_user(user_id: u64) {
    for group_id in known_group_ids() {
        let snapshot = with_state(group_id, |state| {
            purge_user_in(state, user_id);
            state.updated_at = util::now_secs();
            state.clone()
        });
        save_state_to_disk(group_id, &snapshot);
    }
}

// speak_score_of 里 unanswered 判定需要 bot_name/self_qq：
// 把它们并入打分上下文而不是塞进 Input（Input 只承载她的内在状态）
/// 计算这批消息对她的"开口势"及其分解（speak_score ∈ 约 [-0.5, 1.0]）。
///
/// 正项：话题相关、在场注意力、有人在等她、线程正热、被点名/被跟进。
/// 负项：疲惫、刚说过话（社交风险 / 连续发言）。
///
/// 亲密度项不在这里加：它由关系系统提供，调用点单独并入总分，
/// 这样本函数只依赖 `SocialState` + `SpeakScoreInput`，仍然纯粹可测。
/// unanswered 判定需要 bot_name/self_qq 环境值，故它们作独立参数传入。
fn speak_score_breakdown(
    state: &SocialState,
    now: u64,
    input: &SpeakScoreInput,
    bot_name: &str,
    self_qq: u64,
) -> SpeakScoreBreakdown {
    let hottest = state
        .topics
        .iter()
        .max_by(|a, b| a.intensity.total_cmp(&b.intensity));

    let topic_relevance = hottest
        .map(|t| {
            let corpus = format!(
                "{} {}",
                t.title,
                t.transcript
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            input
                .utterances
                .iter()
                .map(|(_, text)| topic_overlap(&corpus, text))
                .max()
                .unwrap_or(0) as f32
                / RELEVANCE_SATURATION
        })
        .unwrap_or(0.0)
        .min(1.0);

    let attention_max = input
        .utterances
        .iter()
        .map(|(uid, _)| uid)
        .filter_map(|uid| state.participants.get(uid))
        .map(|p| p.attention)
        .fold(0.0_f32, f32::max);

    let unanswered_bonus = if state.topics.iter().any(|t| {
        t.unanswered
            .as_ref()
            .is_some_and(|q| question_targets_bot(q, self_qq, bot_name))
    }) {
        1.0
    } else {
        0.0
    };

    let thread_freshness = hottest
        .map(|t| now.saturating_sub(t.last_active) <= FRESH_WINDOW_SECS)
        .unwrap_or(false) as i32 as f32;

    let fatigue = (1.0 - input.battery_ratio).clamp(0.0, 1.0);
    // 社交风险仍是布尔式（10 分钟内说过话 = 有插话风险），
    // 但连续发言改成随时间连续衰减：刚回完扣满，越久越轻。
    let social_risk = (input.spoke_within)(SOCIAL_RISK_WINDOW_SECS) as i32 as f32;
    let secs_since_spoke = (input.secs_since_spoke)();
    let recent_reply = match secs_since_spoke {
        Some(secs) if secs <= RECENT_REPLY_WINDOW_SECS => {
            (-(secs as f32) / RECENT_REPLY_TAU_SECS).exp()
        }
        _ => 0.0,
    };
    let addressing = input.addressing.clamp(0.0, 1.0);

    let total = W_TOPIC_RELEVANCE * topic_relevance
        + W_ATTENTION_MAX * attention_max
        + W_UNANSWERED * unanswered_bonus
        + W_FRESHNESS * thread_freshness
        + W_ADDRESSING * addressing
        - W_FATIGUE * fatigue
        - W_SOCIAL_RISK * social_risk
        - W_RECENT_REPLY * recent_reply;

    SpeakScoreBreakdown {
        total,
        topic_relevance,
        attention_max,
        unanswered_bonus,
        thread_freshness,
        addressing,
        fatigue,
        social_risk,
        recent_reply,
        secs_since_spoke,
    }
}


// ── 测试 ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
