//! 她对自己说话形状的观察：问句收尾、附和开场、客服腔与重复起手语
//!
//! "别总反问""要有自己的看法"这两句话早就写在 `defaults/core_rules.prompt` 里了。
//! 她读得到，但她不知道**这一小段对话里**自己已经连问了三句、连着附和了三句——
//! 提示词是对所有时刻说的，"你刚才又推回去了"才对此刻的她成立。
//!
//! 本模块只做一件事：数她**自己刚说出口的话**的形状，连续到阈值时把这件事当作
//! 她的体验递回下一轮。感受归她，改不改口也归她：不禁止问句、不改写内容、不参与门控。
//! 与 `mind/social` 的"你刚说的话没人接"是同一形状的第二个观察。

mod opener;

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config;
use crate::util::{self, CachedJson};

/// 连续几次就把这件事递给她。2 = "第二次就已经在重复了"，再高就成了事后总结。
const STREAK_THRESHOLD: u32 = 2;
/// 这么久没说话，旧账不再提——她早就换了话题，翻旧账比问句更不像人。
const STALE_SECS: u64 = 30 * 60;
/// 状态文件保留的会话数上限：长期运行也不让文件无限长
const MAX_SCOPES: usize = 200;

/// 附和开场的最大长度：再长就是"先接一句、再说自己的"，不是纯附和
const ECHO_MAX_CHARS: usize = 10;

/// 附和开场：接住了对方的话，却没说出自己的判断
const ECHO_OPENERS: [&str; 10] = [
    "确实",
    "也是",
    "没错",
    "对的",
    "对啊",
    "是啊",
    "有道理",
    "说得对",
    "嗯嗯",
    "哈哈对",
];

/// 问句收尾。
///
/// 不能只看问号：日常中文大量省略标点（"然后呢""你说呢"），而"呢"本身既可以是
/// 问句也可以是陈述（"我还没吃呢"）。所以收尾词按**具体形态**列举，
/// 宁可漏掉一个问句，也不要凭空告诉她"你刚才在问"。
const QUESTION_TAILS: [&str; 14] = [
    "？",
    "?",
    "吗",
    "么",
    "你呢",
    "他呢",
    "她呢",
    "然后呢",
    "后来呢",
    "结果呢",
    "你说呢",
    "怎么了",
    "为什么",
    "怎么办",
];

/// 客服 / 说明书腔的强信号：群里的人很少这样说话
const ASSISTANT_MARKERS: [&str; 23] = [
    "建议你",
    "你可以试试",
    "可以试试",
    "不妨",
    "首先",
    "其次",
    "总之",
    "综上",
    "步骤如下",
    "第一步",
    "第二步",
    "希望对你",
    "希望能帮",
    "有什么问题",
    "随时问我",
    "作为AI",
    "作为 AI",
    "一般来说",
    "大概率",
    "通常来说",
    "具体来说",
    "需要注意的是",
    "一般是",
];

/// 像在写说明或客服回复：有强信号，或者用了编号/项目符号排版
fn looks_like_assistant_tone(reply: &str) -> bool {
    if ASSISTANT_MARKERS
        .iter()
        .any(|marker| reply.contains(*marker))
    {
        return true;
    }
    reply.lines().any(|line| {
        let line = line.trim_start();
        if line.starts_with("- ") || line.starts_with("• ") {
            return true;
        }
        let mut chars = line.chars();
        matches!(chars.next(), Some(ch) if ch.is_ascii_digit())
            && matches!(chars.next(), Some('.' | '、' | ')'))
    })
}

// ── 模型 ───────────────────────────────────────────────────────

/// 观察的会话范围。群聊按群号、私聊按人，两个命名空间不混。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Group(u64),
    Private(u64),
}

impl Scope {
    /// 状态文件里的键：`g<群号>` / `p<QQ号>`
    pub(super) fn key(self) -> String {
        match self {
            Scope::Group(id) => format!("g{id}"),
            Scope::Private(id) => format!("p{id}"),
        }
    }
}

/// 一句话的形状：她这一轮是怎么开口、怎么收尾的
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Shape {
    /// 以问句收尾（把话头推回给对方）
    pub question_tail: bool,
    /// 以附和开场（"确实""也是"）
    pub echo_open: bool,
    /// 像在写说明/客服回复（列步骤、给建议）
    pub assistant_tone: bool,
    /// 首个文字气泡命中的固定起手语
    opener: Option<&'static str>,
}

/// 一个会话的连击计数
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Habit {
    #[serde(default)]
    pub question_streak: u32,
    #[serde(default)]
    pub echo_streak: u32,
    #[serde(default)]
    pub assistant_streak: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opener: Option<opener::Run>,
    /// 最后一次观察时刻（unix 秒），用于过期判定
    #[serde(default)]
    pub updated_at: u64,
}

/// 落盘的整体状态
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    habits: HashMap<String, Habit>,
}

// ── 纯函数：分类 / 计数 / 渲染 ─────────────────────────────────

/// 她说出口的这一句是什么形状
///
/// 分段（`|^|` / 换行）取首段判开场、末段判收尾：她可以一段附和、另一段反问，
/// 两件事同时成立。
pub(crate) fn shape(reply: &str) -> Shape {
    let segments: Vec<String> = reply
        .split("|^|")
        .flat_map(|part| part.split('\n'))
        // 去掉 CQ 码，避免 `[CQ:face,id=1]` 之类干扰收尾判定
        .map(util::strip_cq_codes)
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect();

    let (Some(opening), Some(tail)) = (segments.first(), segments.last()) else {
        return Shape::default();
    };

    // 附和是一句短开场（"确实""也是，哈哈"）；"确实，我觉得 B 更好"是给了判断的，
    // 不该被算成附和——先接一句再补自己的看法，正是想要的样子。
    let short_opening = opening.chars().count() <= ECHO_MAX_CHARS;

    Shape {
        question_tail: QUESTION_TAILS.iter().any(|suffix| tail.ends_with(suffix)),
        echo_open: short_opening
            && ECHO_OPENERS
                .iter()
                .any(|opener| opening.starts_with(opener)),
        opener: opener::identify(opening),
        assistant_tone: looks_like_assistant_tone(&segments.join("\n")),
    }
}

impl Habit {
    /// 读观察和接续连击用同一个时间窗口，不能靠一次新发言唤醒过期计数。
    fn recent(&self, now: u64) -> Option<&Self> {
        (self.updated_at != 0 && now.saturating_sub(self.updated_at) <= STALE_SECS).then_some(self)
    }

    fn has_streaks(&self) -> bool {
        self.question_streak > 0
            || self.echo_streak > 0
            || self.assistant_streak > 0
            || self.opener.is_some()
    }
}

/// 有连击就记录本轮时间，连击中断也要落盘；连续普通回复不写盘。
fn apply(habit: &mut Habit, shape: Shape, now: u64) -> bool {
    let empty = Habit::default();
    let last = habit.recent(now).unwrap_or(&empty);
    let advance = |count: u32, hit: bool| match hit {
        true => count.saturating_add(1),
        false => 0,
    };
    let next = Habit {
        question_streak: advance(last.question_streak, shape.question_tail),
        echo_streak: advance(last.echo_streak, shape.echo_open),
        assistant_streak: advance(last.assistant_streak, shape.assistant_tone),
        opener: shape
            .opener
            .map(|phrase| opener::Run::next(last.opener.as_ref(), phrase)),
        updated_at: now,
    };
    let persist = habit.has_streaks() || next.has_streaks();
    *habit = next;
    persist
}

/// 把连击渲染成她自己的体验句；没到阈值、或已经过期就什么都不说
fn render(habit: &Habit, now: u64) -> Option<String> {
    let habit = habit.recent(now)?;
    let mut lines: Vec<String> = Vec::new();
    if habit.question_streak >= STREAK_THRESHOLD {
        lines.push(format!(
            "你连着 {} 句都用问句收尾了——想知道的早问完了，这一回先说你自己的。",
            habit.question_streak
        ));
    }
    if habit.echo_streak >= STREAK_THRESHOLD {
        lines.push(format!(
            "你连着 {} 句都是以附和开场（「确实」「也是」这一类）——接话之前先给出你自己的判断。",
            habit.echo_streak
        ));
    }
    if habit.assistant_streak >= STREAK_THRESHOLD {
        lines.push(format!(
            "你连着 {} 句都像在给客户写说明（先下结论、再列办法）——这一回先说你自己怎么看，或者一句吐槽，别端着。",
            habit.assistant_streak
        ));
    }
    lines.extend(habit.opener.as_ref().and_then(opener::Run::observation));
    if lines.is_empty() {
        return None;
    }

    Some(format!(
        "# 你刚才说话的样子（你自己的观察，不是命令）\n{}",
        lines.join("\n")
    ))
}

// ── 状态存取（回复落地时写，渲染时只读）────────────────────────

static STORE: CachedJson<Store> = CachedJson::new(store_path, "voice_habits");

fn store_path() -> PathBuf {
    config::data_dir().join("mind").join("voice_habits.json")
}

/// 落盘前就地裁剪
///
/// 磁盘与内存是同一份状态：只裁剪副本，上限就只在文件里成立——内存里的会话
/// 依旧无限增长，下一次写盘又原样写回去。
fn trim(state: &mut Store) {
    if state.habits.len() <= MAX_SCOPES {
        return;
    }
    let mut by_age: Vec<(String, u64)> = state
        .habits
        .iter()
        .map(|(key, habit)| (key.clone(), habit.updated_at))
        .collect();
    // 新的在前；超出的（最久没动的会话）丢掉
    by_age.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    for (key, _) in by_age.into_iter().skip(MAX_SCOPES) {
        state.habits.remove(&key);
    }
}

// ── 入口：观察与注入 ───────────────────────────────────────────

/// 回复落地时调用：观察她刚发出去的那一句
///
/// 只在批次处理线程上被调用（不在 1ms 主循环里），一次小文件写。
pub(crate) fn observe(scope: Scope, reply: &str) {
    let shape = shape(reply);
    let now = util::now_secs();
    STORE.update_if(|state| {
        let habit = state.habits.entry(scope.key()).or_default();
        if !apply(habit, shape, now) {
            // 前后都没有连击，不必落盘
            return None;
        }
        trim(state);
        Some(())
    });
}

/// 渲染"你刚才说话的样子"，供 voice 注入（不到阈值时 None）
pub(crate) fn context_block(scope: Scope) -> Option<String> {
    let state = STORE.load();
    let habit = state.habits.get(&scope.key())?;
    render(habit, util::now_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_reads_both_ends_of_one_reply() {
        assert!(shape("吃了吗").question_tail);
        assert!(shape("然后呢").question_tail);
        assert!(shape("你说呢？").question_tail);
        assert!(!shape("我还没吃呢").question_tail, "陈述里的呢不算问句");
        // 分段：一段附和、一段反问，两件事同时成立
        let both = shape("确实不错|^|那你呢？");
        assert!(both.echo_open && both.question_tail);
        // 表情包/CQ 码不构成附和
        assert_eq!(shape("[CQ:face,id=1]"), Shape::default());
        assert!(!shape("哈哈哈哈").question_tail);
        // "确实，我觉得 B 更好"给了判断，不算附和
        assert!(!shape("确实，我觉得 B 更好").echo_open);
        assert!(shape("也是，哈哈").echo_open);
    }

    #[test]
    fn apply_breaks_streak_on_a_normal_sentence() {
        let mut habit = Habit::default();
        assert!(apply(&mut habit, shape("吃了吗？"), 100));
        assert!(apply(&mut habit, shape("那你呢"), 101));
        assert_eq!(habit.question_streak, 2);

        assert!(apply(&mut habit, shape("我刚吃完"), 102), "清零也是变化");
        assert_eq!(habit.question_streak, 0);

        // 已经是 0 又说了陈述句：没有任何计数移动，调用方不必落盘
        assert!(!apply(&mut habit, shape("在忙"), 103));
    }

    #[test]
    fn render_only_speaks_above_threshold_and_before_it_goes_stale() {
        let mut habit = Habit::default();
        apply(&mut habit, shape("那你呢"), 100);
        assert!(render(&habit, 101).is_none(), "一句还不构成习惯");

        apply(&mut habit, shape("你说呢"), 102);
        let block = render(&habit, 103).expect("两句问句收尾应当被看见");
        assert!(block.contains("连着 2 句"), "应报出真实连击数: {block}");
        assert!(block.contains("你自己的"), "应当要她说自己的");
        assert!(!block.contains("确实"), "没有附和就不该提附和");

        // 30 分钟后不再翻旧账
        assert!(render(&habit, 102 + STALE_SECS + 1).is_none());
    }

    #[test]
    fn scope_keys_stay_in_separate_namespaces() {
        assert_ne!(Scope::Group(123).key(), Scope::Private(123).key());
    }

    #[test]
    fn assistant_tone_is_seen_and_normal_chat_is_not() {
        assert!(shape("建议你先重装试试").assistant_tone);
        assert!(shape("1. 重启 Steam\n2. 删掉 dll").assistant_tone);
        assert!(shape("steamui.dll 加载失败，一般是更新没走完").assistant_tone);
        assert!(!shape("哪只眼睛看见的").assistant_tone);
        assert!(!shape("面条，荷包蛋煎糊了一个").assistant_tone);
        assert!(!shape("确实不错|^|那你呢？").assistant_tone);
    }

    #[test]
    fn render_calls_out_two_assistant_style_replies() {
        let mut habit = Habit::default();
        apply(&mut habit, shape("建议你先重装一下"), 100);
        assert!(render(&habit, 101).is_none());
        apply(&mut habit, shape("首先删掉那个 dll，然后重启"), 102);
        let block = render(&habit, 103).expect("两句客服腔应当被看见");
        assert!(block.contains("连着 2 句"));
        assert!(block.contains("客户写说明"));
        apply(&mut habit, shape("重装呗"), 104);
        assert_eq!(habit.assistant_streak, 0);
    }

    #[test]
    fn counts_only_the_first_text_opener_once_per_turn() {
        let mut habit = Habit::default();
        apply(
            &mut habit,
            shape("[CQ:face,id=1]|^| 说实话我选蓝的\n说实话不贵"),
            100,
        );
        assert!(render(&habit, 100).is_none());
        apply(&mut habit, shape("说实话，还是有点贵"), 101);
        assert!(render(&habit, 101).is_none());
        apply(&mut habit, shape("说实话|^|我也没试过"), 102);
        let block = render(&habit, 103).expect("三次同样的起手语应该被看见");
        assert!(block.contains("连着 3 轮都拿「说实话」起头"));
        assert!(!block.contains("我也没试过"));

        assert!(apply(&mut habit, shape("你说实话啊\n说实话才行"), 104));
        assert!(render(&habit, 104).is_none());
        assert!(!apply(&mut habit, shape("等打折吧"), 105));
    }

    #[test]
    fn changing_the_opener_restarts_the_run_even_across_reload() {
        let mut habit = Habit::default();
        assert!(apply(&mut habit, shape("我觉得蓝的好看"), 100));
        assert!(apply(&mut habit, shape("我感觉红的更好"), 101));
        let json = serde_json::to_string(&habit).expect("应能保存起手语");
        assert!(!json.contains("红的更好"));
        let mut restored: Habit = serde_json::from_str(&json).expect("应能读取起手语");
        apply(&mut restored, shape("我感觉挺值的"), 102);
        assert!(render(&restored, 102).is_none());
        apply(&mut restored, shape("我感觉能穿"), 103);
        let block = render(&restored, 104).expect("重载后仍能接着计数");
        assert!(block.contains("「我感觉」"));
        assert!(!block.contains("我觉得"));
        apply(&mut restored, shape("老实说有点小"), 105);
        assert!(render(&restored, 105).is_none());
    }

    #[test]
    fn stale_runs_cannot_resume_with_a_new_reply() {
        let mut habit = Habit::default();
        apply(&mut habit, shape("说真的你去吗"), 100);
        apply(&mut habit, shape("说真的要走了？"), 101);
        let boundary = 101 + STALE_SECS;
        apply(&mut habit, shape("说真的你呢"), boundary);
        let block = render(&habit, boundary).expect("窗口边界仍可接续");
        assert!(block.contains("问句收尾") && block.contains("「说真的」"));
        let later = boundary + STALE_SECS + 1;
        assert!(render(&habit, later).is_none());
        assert!(apply(&mut habit, shape("说真的几点了？"), later));
        assert!(render(&habit, later).is_none());
        assert_eq!(habit.question_streak, 1);
    }

    #[test]
    fn only_builtin_phrases_can_enter_the_observation() {
        let json = r#"{"opener":{"phrase":"说真的，额外的文字","count":3},"updated_at":10}"#;
        let habit: Habit = serde_json::from_str(json).expect("应能读取状态");
        assert!(render(&habit, 11).is_none());
    }

    #[test]
    fn old_state_without_assistant_streak_still_loads() {
        let old = r#"{"question_streak":1,"echo_streak":0,"updated_at":5}"#;
        let habit: Habit = serde_json::from_str(old).expect("旧状态应当能读");
        assert_eq!(habit.assistant_streak, 0);
        assert!(habit.opener.is_none());
        assert_eq!(habit.question_streak, 1);
    }
}
