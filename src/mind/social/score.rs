//! 门控打分（SpeakScore）：把"她该不该在这个群里开口"拆成可回放的每一项
//!
//! 从 `social/mod.rs` 拆出的纯函数层：不写状态、不落盘，只读
//! [`super::SocialState`] 与 [`super::SpeakScoreInput`]。分解结果由
//! `conversation::handler` 记进 growth_lab，用于事后标定门限。

use super::*;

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

/// 打分分解：`speak_score` 的纯函数内核
///
/// 正项：话题相关、在场注意力、有人在等她、线程正热、被点名/被跟进。
/// 负项：疲惫、刚说过话（社交风险 / 连续发言）。
///
/// 亲密度项不在这里加：它由关系系统提供，调用点单独并入总分，
/// 这样本函数只依赖 `SocialState` + `SpeakScoreInput`，仍然纯粹可测。
/// `unanswered` 判定需要 bot_name/self_qq 环境值，故它们作独立参数传入
/// （`Input` 只承载她的内在状态）。
pub(super) fn speak_score_breakdown(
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
                .map(|(_, text)| {
                    let text =
                        crate::conversation::perception::without_placeholders(text);
                    topic_overlap(&corpus, &text)
                })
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
