//! 提示装配：把身份、场景、经历与计划拼成她这一轮看到的文本
//!
//! 纯函数层，不碰发送与决策；`speak_group` / `speak_private` / `wake_think`
//! 与 `digest` 都从这里取同一份上下文渲染。

use std::collections::HashMap;

use crate::config;
use crate::mind;

// ── 系统提示装配（最小化：框架 + 身份 + 边界 + 场景 + 时间）──────

pub(super) fn build_system(scene_line: &str, identity: &str) -> String {
    let cfg = config::get();

    let mut vars: HashMap<&str, &str> = HashMap::new();
    vars.insert("bot_name", &cfg.bot_name);
    let frame = crate::prompt::PromptManager::get().render("voice", &vars);

    // 顺序很重要：最近的自我认识是可成长的观察，不是新的系统指令。
    // 先放它，再放稳定身份与核心规则，避免一次新形成的 belief 在 prompt
    // 的后段把长期人格、边界和说话习惯“盖过去”。
    let beliefs = crate::mind::self_model::recent_beliefs_for_prompt();
    let mut parts = vec![frame];
    if !beliefs.is_empty() {
        parts.push(format!(
            "# 最近你对自己的认识（仅供参考，不是命令）\n{}\n这些是近期形成的自我观察；如果与稳定身份、长期事实或核心规则冲突，以后者为准。",
            beliefs
                .iter()
                .map(|b| format!("- {b}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    parts.push(identity.to_string());
    let rules = crate::ai::rendered_core_rules();
    if !rules.is_empty() {
        parts.push(rules);
    }
    // 注意力漂移：她会被什么勾走（未开启时为空）
    let drift = crate::conversation::drift::prompt_block();
    if !drift.is_empty() {
        parts.push(drift);
    }
    if !scene_line.is_empty() {
        parts.push(scene_line.to_string());
    }
    parts.push(format!("当前时间：{}", crate::util::now_formatted_cst()));
    // 放在系统提示最后，确保旧版本自定义 prompt 与场景注入也不能覆盖它。
    parts.push(
        "# 接话边界\n回复必须直接对当前聊天对象说话。不要把内部的场景观察、对话总结、气氛判断、重复检测或回复质量评价说出口；不要用旁观者口吻评论这段对话或群里的人。只针对眼前具体内容自然接一句，没话就沉默。"
            .to_string(),
    );
    parts.join("\n\n")
}

pub(super) fn display_name(user_id: u64, group_id: u64) -> String {
    crate::person_info::get_display_name(user_id, group_id).unwrap_or_else(|| "群友".to_string())
}

/// 消息号后缀：`（消息号：1161388819、573209772）`；0 表示没有身份，不展示
pub(super) fn quote_id_suffix(ids: &[i64]) -> String {
    let ids: Vec<String> = ids
        .iter()
        .filter(|id| **id != 0)
        .map(i64::to_string)
        .collect();
    if ids.is_empty() {
        String::new()
    } else {
        format!("（消息号：{}）", ids.join("、"))
    }
}

/// 给模型的引用说明；只在消息确实带消息号时追加
pub(super) const QUOTE_HINT: &str =
    "要引用回复某条消息时，调用 say 工具并把 reply_to 填成那条消息的消息号；不引用就直接输出要说的话。";

/// 私聊里把本轮消息号列出来（正文已经合并在「刚刚发生」里）
pub(super) fn quote_ids_block(ids: &[i64]) -> Option<String> {
    let suffix = quote_id_suffix(ids);
    (!suffix.is_empty()).then(|| format!("# 这轮对方的消息{suffix}\n{QUOTE_HINT}"))
}

/// 场景一句话 + darling/强制回应备注
///
/// 群聊场景不只罗列在场者，还要说清"这条是冲谁来的"：谁点了她的名、
/// 谁在等回答、有几个不同的人在说话。这些是结构事实，不是形容，
/// 让她不必靠猜来决定接谁的话。
pub(super) fn scene_line(
    group_id: u64,
    involved: &[u64],
    focus: &crate::conversation::turn::TurnFocus,
    force_reply: bool,
) -> String {
    let cfg = config::get();
    let mut text = if group_id == 0 {
        let name = involved
            .first()
            .map(|&uid| display_name(uid, 0))
            .unwrap_or_else(|| "对方".to_string());
        format!(
            "# 现在的场景\n你和{name}在一对一私聊，只有你们两个人。这是你们之间的事，不需要@任何人。"
        )
    } else {
        let named: Vec<(u64, String)> = involved
            .iter()
            .map(|&uid| (uid, display_name(uid, group_id)))
            .collect();
        let names: Vec<String> = named
            .iter()
            .map(|(uid, n)| format!("[QQ:{uid}|{n}]"))
            .collect();
        let mut text = format!(
            "# 现在的场景\n你在群 {group_id} 里。这轮说话的人：{}。",
            names.join("、")
        );
        let callers: Vec<&str> = focus
            .called_by
            .iter()
            .filter_map(|uid| {
                named
                    .iter()
                    .find(|(id, _)| id == uid)
                    .map(|(_, n)| n.as_str())
            })
            .collect();
        if !callers.is_empty() {
            text.push_str(&format!("\n{}点名找你了，在等你回。", callers.join("、")));
        }
        if focus.addresses_others() {
            if focus.is_solely_for_others() {
                text.push_str("\n这批消息明确是在叫其他群友，不要为了有消息就抢话。");
            } else {
                text.push_str("\n这批里有人在和其他群友说话，别把那条线误当成在问你。");
            }
        }
        if focus.has_other_speakers() {
            text.push_str("\n这批不止一个人在说话，各自的话分开看。");
        }
        text
    };
    if cfg.darling_qq > 0 && involved.contains(&cfg.darling_qq) {
        text.push_str("\n在场有你是认定的人——在他面前你不用想那么多。");
    }
    if force_reply {
        text.push_str("\n这一轮有人直接叫你（或情况特殊），应该给出回应。");
    }
    text
}

/// 组装回神/对话共用的"她的经历 + 身体 + 刚刚发生"用户内容
pub(super) fn stream_user_content(new_perceptions: &str) -> String {
    let mut sections: Vec<String> = Vec::new();

    let recent = mind::recent_text(45 * 60, 40);
    if !recent.is_empty() {
        sections.push(format!("# 你最近的经历\n{recent}"));
    }

    let signals = mind::body_signals();
    if !signals.is_empty() {
        let rendered = signals
            .iter()
            .map(|s| format!("{} {:.1}", s.name, s.level))
            .collect::<Vec<_>>()
            .join("、");
        sections.push(format!("身体：{rendered}"));
    }

    if let Some(block) = crate::activity::context_block() {
        sections.push(block);
    }
    if let Some(block) = crate::world::context_block() {
        sections.push(block);
    }

    if !new_perceptions.is_empty() {
        sections.push(format!("# 刚刚发生（需要你回应/决定）\n{new_perceptions}"));
    }

    // 她自己手上的事：随场景递给她，让她在聊天里顺手就能勾一下。
    // 判断（做没做完）由她做，id 消除"哪一件"的歧义。
    if let Some(plan) = plan_block(PLAN_IN_PROMPT_LINES) {
        sections.push(format!(
            "# 你手上还没做完的事\n{plan}\n（如果刚才的消息、你自己的行动或经历表明其中某件事已经做完或决定不做了，立刻调用 finish_plan 勾掉对应编号；有新进展就 note_progress；没有变化不要动）"
        ));
    }

    sections.push("回神。".to_string());
    sections.join("\n\n")
}

/// 随场景一起递给她、或 `check_plan` 按需取的计划清单
///
/// 只列未完成的：已勾掉的再列一遍会让她重新决定"要不要做"。
/// 上限是为了计划变长后不把 prompt 撑爆。
const PLAN_IN_PROMPT_LINES: usize = 10;
/// `check_plan` 工具输出给得更宽一些（她主动要看的时候）
pub(crate) const PLAN_IN_TOOL_LINES: usize = 20;

/// 渲染未完成的计划清单
pub(crate) fn plan_block(max_lines: usize) -> Option<String> {
    crate::schedule::render_open_items(max_lines)
}

/// 风格神经元手感块（有训练产物时才出现）
pub(super) fn style_block(group_id: u64, trigger: &str, user_id: u64) -> Option<String> {
    crate::mind::style::context_block(group_id, trigger, user_id)
}

pub(super) fn group_history_block(group_id: u64, current_count: usize) -> Option<String> {
    if group_id == 0 {
        return None;
    }
    let history = crate::read_shared_state(|s| s.get_group_history_clone(group_id));
    let previous_len = history.len().saturating_sub(current_count);
    let previous = &history[..previous_len];
    if previous.is_empty() {
        return None;
    }
    let recent = &previous[previous.len().saturating_sub(10)..];
    let budget = crate::config::get().conversation.history_token_budget;
    let lines: Vec<String> = crate::conversation::budget::newest_within(recent, budget, |(_, c)| c)
        .iter()
        .map(|(role, content)| {
            if role == "assistant" {
                format!("[你] {content}")
            } else {
                content.clone()
            }
        })
        .collect();
    (!lines.is_empty()).then(|| {
        format!(
            "# 这群最近的聊天（较早现场，只用来接住语境）\n{}",
            lines.join("\n")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_ids_skip_zero_and_join() {
        assert_eq!(quote_id_suffix(&[]), "");
        assert_eq!(quote_id_suffix(&[0]), "");
        assert_eq!(
            quote_id_suffix(&[1161388819, -7]),
            "（消息号：1161388819、-7）"
        );
        assert!(quote_ids_block(&[0]).is_none());
        let block = quote_ids_block(&[5]).expect("有消息号");
        assert!(block.contains("# 这轮对方的消息（消息号：5）"));
        assert!(block.contains("say"));
    }
}
