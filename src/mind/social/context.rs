//! 把社会状态渲染成她读得懂的一段感官文本
//!
//! 只做"翻译"：话题线程、被忽略感、熟络关系与发言间隔都按环境事实陈述，
//! 不带指令，也不替她决定要不要说话。

use super::{SocialState, TopicThread, BondLevel, bond_level, CONTEXT_MIN_INTENSITY, IGNORED_WINDOW_SECS, SOCIAL_RISK_WINDOW_SECS};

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
