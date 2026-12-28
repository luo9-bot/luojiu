//! 发言前的自我二次判定
//!
//! 主模型生成草稿后，由另一个只负责审阅的智能体看同一份聊天材料（含当前轮图片），
//! 判断草稿是否准确、自然、适合直接发出去。通过才发送；需要修改时带具体意见
//! 让主模型重写一次；审阅认为不该说则保持沉默。
//!
//! 审阅本身是质量门槛，不是安全滤壳：防注入与内容安全仍由原有链路独立负责。
//! 审阅接口不可用或输出无法解析时放行原草稿并留痕，避免额外故障让对话失声。

use std::collections::HashMap;

use tracing::{debug, warn};

use crate::ai::{ALL_TOOL_NAMES, ChatMessage};

/// 审阅后允许直接发送的最终结果
pub(crate) enum Outcome {
    /// 可以发出去的最终回复（原草稿或重写后的版本）
    Reply(String),
    /// 审阅认为这一轮不该说
    Silent,
}

/// 审阅者的判定
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    Pass,
    Revise { feedback: String },
    Silent,
}

/// 重写时用来表示“保持沉默”的固定标记
const SILENT_MARKER: &str = "（沉默）";

fn reviewer_system_prompt() -> String {
    let cfg = crate::config::get();
    let max_chars = cfg.style.max_reply_chars.to_string();
    let mut vars = HashMap::new();
    vars.insert("bot_name", cfg.bot_name.as_str());
    vars.insert("max_reply_chars", max_chars.as_str());
    crate::prompt::PromptManager::get().render("self_review", &vars)
}

fn review_material(history: &[(String, String)], user_content: &str, draft: &str) -> String {
    let mut sections = Vec::new();
    sections.push(format!("# 她当时看到的聊天材料\n{user_content}"));
    if !history.is_empty() {
        let lines: Vec<String> = history
            .iter()
            .rev()
            .take(10)
            .rev()
            .map(|(role, content)| {
                let speaker = if role == "assistant" { "她" } else { "对方" };
                format!("[{speaker}] {content}")
            })
            .collect();
        sections.push(format!("# 最近对话\n{}", lines.join("\n")));
    }
    sections.push(format!("# 她准备发出的回复草稿\n{draft}"));
    sections
        .push("请以旁观智能体的视角判断这条草稿现在能不能直接发出去。只输出 JSON。".to_string());
    sections.join("\n\n")
}

/// 解析审阅者返回的 JSON 判定
pub(crate) fn parse_verdict(raw: &str) -> Option<Verdict> {
    let json = crate::ai::extract_json(raw)?;
    let value: serde_json::Value = serde_json::from_str(&json).ok()?;
    let verdict = value.get("verdict")?.as_str()?.trim().to_ascii_lowercase();
    let reason = value
        .get("reason")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .trim();
    let feedback = value
        .get("feedback")
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .trim();
    match verdict.as_str() {
        "pass" => Some(Verdict::Pass),
        "silent" => Some(Verdict::Silent),
        "revise" => {
            let guidance = if feedback.is_empty() {
                reason
            } else {
                feedback
            };
            let feedback = if guidance.is_empty() {
                "重新看一眼当前消息和图片，改成自然、贴合当前场景的接话。".to_string()
            } else {
                guidance.to_string()
            };
            Some(Verdict::Revise { feedback })
        }
        _ => None,
    }
}

fn is_silence_marker(text: &str) -> bool {
    matches!(
        text.trim(),
        "（沉默）" | "(沉默)" | "沉默" | "不说" | "（保持沉默）" | "(保持沉默)" | "finish"
    )
}

/// 审阅草稿并在需要时让主模型重写一次
///
/// primary_system / history / user_content / images 是主模型生成草稿时
/// 使用的同一份材料；images 必须已经通过 vision::prepare_chat_images 处理。
pub(crate) fn review_reply(
    primary_system: &str,
    history: &[(String, String)],
    user_content: &str,
    images: &[String],
    draft: &str,
) -> Outcome {
    let reviewer = reviewer_system_prompt();
    if reviewer.trim().is_empty() {
        warn!("self_review: 审阅提示词为空，放行原草稿");
        return Outcome::Reply(draft.to_string());
    }

    let material = review_material(history, user_content, draft);
    let messages = vec![
        ChatMessage::text("system", reviewer),
        ChatMessage::user_with_images(material, images),
    ];
    let raw = match crate::ai::analyze_messages(crate::ai::ModelTier::Main, messages, "self_review") {
        Ok(raw) => raw,
        Err(error) => {
            warn!(%error, "self_review: 审阅调用失败，放行原草稿");
            return Outcome::Reply(draft.to_string());
        }
    };
    let verdict = match parse_verdict(&raw) {
        Some(verdict) => verdict,
        None => {
            warn!(
                preview = %crate::util::truncate_chars(&raw, 120),
                "self_review: 审阅结果无法解析，放行原草稿"
            );
            return Outcome::Reply(draft.to_string());
        }
    };

    match verdict {
        Verdict::Pass => {
            debug!("self_review: 草稿通过");
            Outcome::Reply(draft.to_string())
        }
        Verdict::Silent => {
            debug!("self_review: 审阅认为不该说，保持沉默");
            Outcome::Silent
        }
        Verdict::Revise { feedback } => {
            debug!(feedback = %feedback, "self_review: 草稿需要修改");
            revise(
                primary_system,
                history,
                user_content,
                images,
                draft,
                &feedback,
            )
        }
    }
}

fn revise(
    primary_system: &str,
    history: &[(String, String)],
    user_content: &str,
    images: &[String],
    draft: &str,
    feedback: &str,
) -> Outcome {
    let mut messages = Vec::with_capacity(history.len() + 4);
    messages.push(ChatMessage::text("system", primary_system));
    for (role, content) in history {
        messages.push(ChatMessage::text(role, content.clone()));
    }
    messages.push(ChatMessage::user_with_images(user_content, images));
    messages.push(ChatMessage::text("assistant", draft));
    messages.push(ChatMessage::text(
        "user",
        format!(
            "（发出去之前，另一个审阅者看了你的草稿：{feedback}）\n\
             请重新看一遍当前消息（有图片时也一起看图片），按审阅意见重写最终要发出去的话。\n\
             只输出发言本身，不要解释、不要复述审阅意见。如果这轮不该说话，只输出：{SILENT_MARKER}"
        ),
    ));
    let raw = match crate::ai::complete_messages(messages, "self_review_rewrite") {
        Ok(raw) => raw,
        Err(error) => {
            warn!(%error, "self_review: 按审阅意见重写失败，保持沉默");
            return Outcome::Silent;
        }
    };
    let bot_name = &crate::config::get().bot_name;
    let cleaned = super::clean_voice_reply(&raw, bot_name);
    if is_silence_marker(&cleaned) {
        debug!("self_review: 重写后选择沉默");
        return Outcome::Silent;
    }
    match super::guard_voice_reply(&cleaned, bot_name, ALL_TOOL_NAMES) {
        Some(reply) => Outcome::Reply(reply),
        None => {
            warn!("self_review: 重写结果未通过出口守门，保持沉默");
            Outcome::Silent
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pass_and_revise_and_silent() {
        assert_eq!(parse_verdict(r#"{"verdict":"pass"}"#), Some(Verdict::Pass));
        assert_eq!(
            parse_verdict(r#"{"verdict":"silent","reason":"不该接"}"#),
            Some(Verdict::Silent)
        );
        assert_eq!(
            parse_verdict(
                r#"{"verdict":"revise","reason":"复读了图片描述","feedback":"只回应她问的事"}"#
            ),
            Some(Verdict::Revise {
                feedback: "只回应她问的事".to_string()
            })
        );
    }

    #[test]
    fn revise_falls_back_to_reason_or_default_feedback() {
        assert_eq!(
            parse_verdict(r#"{"verdict":"revise","reason":"答非所问","feedback":null}"#),
            Some(Verdict::Revise {
                feedback: "答非所问".to_string()
            })
        );
        match parse_verdict(r#"{"verdict":"revise"}"#) {
            Some(Verdict::Revise { feedback }) => assert!(!feedback.is_empty()),
            other => panic!("应得到带兜底意见的 revise，实际 {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_or_malformed_verdict() {
        assert_eq!(parse_verdict("not json"), None);
        assert_eq!(parse_verdict(r#"{"verdict":"rewrite"}"#), None);
        assert_eq!(
            parse_verdict(r#"{"verdict":"PASS","reason":"自然"}"#),
            Some(Verdict::Pass)
        );
    }

    #[test]
    fn recognizes_silence_markers() {
        assert!(is_silence_marker("（沉默）"));
        assert!(is_silence_marker(" 沉默 "));
        assert!(!is_silence_marker("我沉默地看着你"));
    }
}