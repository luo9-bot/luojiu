//! 发言前的自我二次判定
//!
//! 主模型生成草稿后，由另一个只负责审阅的智能体看同一份聊天材料（含当前轮图片），
//! 判断草稿是否准确、自然、适合直接发出去。通过才发送；需要修改时带具体意见
//! 让主模型重写一次；审阅认为不该说则保持沉默。
//!
//! 审阅同时用 JSON Output 给草稿与每一句打反驳度、情绪标签和情绪强度；软件在
//! 审阅结果之上按近期趋势收紧反驳度上限，连续顶回去时把上限从 0.65 收紧到 0.35。
//!
//! 审阅本身是质量门槛，不是安全滤壳：防注入与内容安全仍由原有链路独立负责。
//! 审阅接口不可用或输出无法解析时放行原草稿并留痕，避免额外故障让对话失声。

use std::collections::HashMap;

use tracing::{debug, warn};

use crate::ai::{ALL_TOOL_NAMES, ChatMessage};
use crate::mind::rebuttal::{self, Assessment, SentenceMood};
use crate::mind::voice_habits::Scope;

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

/// 审阅者的判定与逐句评估
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Judgement {
    pub verdict: Verdict,
    pub assessment: Assessment,
}

/// 重写时用来表示“保持沉默”的固定标记
const SILENT_MARKER: &str = "（沉默）";

fn reviewer_system_prompt(scope: Option<Scope>) -> String {
    let cfg = crate::config::get();
    let max_chars = cfg.style.max_reply_chars.to_string();
    let rebuttal_limit = rebuttal::limit_for(scope).to_string();
    let mut vars = HashMap::new();
    vars.insert("bot_name", cfg.bot_name.as_str());
    vars.insert("max_reply_chars", max_chars.as_str());
    vars.insert("rebuttal_limit", rebuttal_limit.as_str());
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

fn parse_score(item: &serde_json::Value, key: &str) -> Option<f32> {
    let value = item.get(key)?.as_f64()? as f32;
    value.is_finite().then(|| value.clamp(0.0, 1.0))
}

fn parse_sentences(value: &serde_json::Value) -> Vec<SentenceMood> {
    let Some(items) = value.get("sentences").and_then(|item| item.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let text = item.get("text")?.as_str()?.trim();
            if text.is_empty() {
                return None;
            }
            let emotion = item
                .get("emotion")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("neutral")
                .to_string();
            Some(SentenceMood {
                text: text.to_string(),
                emotion,
                intensity: parse_score(item, "intensity").unwrap_or(0.5),
                rebuttal: parse_score(item, "rebuttal").unwrap_or(0.0),
            })
        })
        .collect()
}

/// 解析审阅者返回的 JSON 判定与逐句情绪/反驳评估
pub(crate) fn parse_verdict(raw: &str) -> Option<Judgement> {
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
    let verdict = match verdict.as_str() {
        "pass" => Verdict::Pass,
        "silent" => Verdict::Silent,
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
            Verdict::Revise { feedback }
        }
        _ => return None,
    };
    let sentences = parse_sentences(&value);
    let sentence_max = sentences
        .iter()
        .map(|sentence| sentence.rebuttal)
        .fold(0.0_f32, f32::max);
    let assessment = Assessment {
        rebuttal: parse_score(&value, "rebuttal")
            .unwrap_or(0.0)
            .max(sentence_max),
        sentences,
    };
    Some(Judgement {
        verdict,
        assessment,
    })
}

fn is_silence_marker(text: &str) -> bool {
    matches!(
        text.trim(),
        "（沉默）" | "(沉默)" | "沉默" | "不说" | "（保持沉默）" | "(保持沉默)" | "finish"
    )
}

fn remember(scope: Option<Scope>, assessment: &Assessment) {
    if let Some(scope) = scope {
        rebuttal::observe(scope, assessment);
    }
}

/// 审阅草稿并在需要时让主模型重写一次
///
/// primary_system / history / user_content / images 是主模型生成草稿时
/// 使用的同一份材料；images 必须已经通过 vision::prepare_chat_images 处理。
/// scope 用于记录近期反驳度；回神没有具体会话时传 None，只按默认上限判断。
pub(crate) fn review_reply(
    primary_system: &str,
    history: &[(String, String)],
    user_content: &str,
    images: &[String],
    draft: &str,
    scope: Option<Scope>,
) -> Outcome {
    let reviewer = reviewer_system_prompt(scope);
    if reviewer.trim().is_empty() {
        warn!("self_review: 审阅提示词为空，放行原草稿");
        return Outcome::Reply(draft.to_string());
    }

    let material = review_material(history, user_content, draft);
    let messages = vec![
        ChatMessage::text("system", reviewer),
        ChatMessage::user_with_images(material, images),
    ];
    let raw = match crate::ai::analyze_messages_json(
        crate::ai::ModelTier::Main,
        messages,
        "self_review",
    ) {
        Ok(raw) => raw,
        Err(error) => {
            warn!(%error, "self_review: 审阅调用失败，放行原草稿");
            return Outcome::Reply(draft.to_string());
        }
    };
    let mut judgement = match parse_verdict(&raw) {
        Some(judgement) => judgement,
        None => {
            warn!(
                preview = %crate::util::truncate_chars(&raw, 120),
                "self_review: 审阅结果无法解析，放行原草稿"
            );
            return Outcome::Reply(draft.to_string());
        }
    };
    let limit = rebuttal::limit_for(scope);
    if judgement.assessment.rebuttal > limit
        && !matches!(judgement.verdict, Verdict::Silent)
    {
        judgement.verdict = Verdict::Revise {
            feedback: format!(
                "这条草稿的反驳度是 {:.2}，超过当前允许上限 {:.2}（0~1）。不要跟对方顶牛：先把对方的话接住，真有不同意见也只轻轻点出最关键的一处，或者先不反驳。",
                judgement.assessment.rebuttal, limit
            ),
        };
    }
    debug!(
        rebuttal = judgement.assessment.rebuttal,
        limit,
        sentences = judgement.assessment.sentences.len(),
        "self_review: 反驳度评估完成"
    );

    match judgement.verdict {
        Verdict::Pass => {
            debug!("self_review: 草稿通过");
            remember(scope, &judgement.assessment);
            Outcome::Reply(draft.to_string())
        }
        Verdict::Silent => {
            debug!("self_review: 审阅认为不该说，保持沉默");
            Outcome::Silent
        }
        Verdict::Revise { feedback } => {
            debug!(feedback = %feedback, "self_review: 草稿需要修改");
            let outcome = revise(
                primary_system,
                history,
                user_content,
                images,
                draft,
                &feedback,
            );
            if matches!(&outcome, Outcome::Reply(_)) {
                remember(scope, &judgement.assessment);
            }
            outcome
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
    let cleaned = super::guard::clean_voice_reply(&raw, bot_name);
    if is_silence_marker(&cleaned) {
        debug!("self_review: 重写后选择沉默");
        return Outcome::Silent;
    }
    match super::guard::guard_voice_reply(&cleaned, bot_name, ALL_TOOL_NAMES) {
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

    fn verdict_of(raw: &str) -> Option<Verdict> {
        parse_verdict(raw).map(|judgement| judgement.verdict)
    }

    #[test]
    fn parses_pass_and_revise_and_silent() {
        assert_eq!(verdict_of(r#"{"verdict":"pass"}"#), Some(Verdict::Pass));
        assert_eq!(
            verdict_of(r#"{"verdict":"silent","reason":"不该接"}"#),
            Some(Verdict::Silent)
        );
        assert_eq!(
            verdict_of(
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
            verdict_of(r#"{"verdict":"revise","reason":"答非所问","feedback":null}"#),
            Some(Verdict::Revise {
                feedback: "答非所问".to_string()
            })
        );
        match verdict_of(r#"{"verdict":"revise"}"#) {
            Some(Verdict::Revise { feedback }) => assert!(!feedback.is_empty()),
            other => panic!("应得到带兜底意见的 revise，实际 {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_or_malformed_verdict() {
        assert_eq!(parse_verdict("not json").map(|j| j.verdict), None);
        assert_eq!(parse_verdict(r#"{"verdict":"rewrite"}"#).map(|j| j.verdict), None);
        assert_eq!(
            verdict_of(r#"{"verdict":"PASS","reason":"自然"}"#),
            Some(Verdict::Pass)
        );
    }

    #[test]
    fn parses_rebuttal_and_sentence_emotions() {
        let raw = r#"{"verdict":"pass","reason":"还行","feedback":"","rebuttal":0.3,"sentences":[
            {"text":"你错了","emotion":"annoyed","intensity":0.8,"rebuttal":0.75},
            {"text":"但是也行","emotion":"neutral","intensity":0.4,"rebuttal":0.25}
        ]}"#;
        let judgement = parse_verdict(raw).expect("应当解析成功");
        assert_eq!(judgement.verdict, Verdict::Pass);
        assert!((judgement.assessment.rebuttal - 0.75).abs() < 1e-6, "整条反驳度不应低于最强一句");
        assert_eq!(judgement.assessment.sentences.len(), 2);
        assert_eq!(judgement.assessment.sentences[0].emotion, "annoyed");
        assert!((judgement.assessment.sentences[0].intensity - 0.8).abs() < 1e-6);
        assert!((judgement.assessment.sentences[0].rebuttal - 0.75).abs() < 1e-6);
        assert!((judgement.assessment.sentences[1].rebuttal - 0.25).abs() < 1e-6);
    }

    #[test]
    fn clamps_emotion_scores_and_fills_empty_emotion() {
        let raw = r#"{"verdict":"revise","reason":"太冲","feedback":"收一点","rebuttal":9,"sentences":[{"text":"滚","emotion":"","intensity":7,"rebuttal":4}]}"#;
        let judgement = parse_verdict(raw).expect("应当解析成功");
        assert!((judgement.assessment.rebuttal - 1.0).abs() < 1e-6);
        assert_eq!(judgement.assessment.sentences[0].emotion, "neutral");
        assert!((judgement.assessment.sentences[0].intensity - 1.0).abs() < 1e-6);
        assert!((judgement.assessment.sentences[0].rebuttal - 1.0).abs() < 1e-6);
        let low = parse_verdict(r#"{"verdict":"pass","rebuttal":-2.5,"sentences":[{"text":"好","emotion":"warm"}]}"#)
            .expect("应当解析成功");
        assert_eq!(low.assessment.rebuttal, 0.0);
        assert_eq!(low.assessment.sentences[0].intensity, 0.5, "缺省强度取中值");
        assert_eq!(low.assessment.sentences[0].rebuttal, 0.0);
    }

    #[test]
    fn recognizes_silence_markers() {
        assert!(is_silence_marker("（沉默）"));
        assert!(is_silence_marker(" 沉默 "));
        assert!(!is_silence_marker("我沉默地看着你"));
    }
}