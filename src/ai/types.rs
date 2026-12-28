use serde::{Deserialize, Serialize};

// ── Function Call (Tool Use) 相关结构体 ────────────────────────

#[derive(Serialize, Clone)]
pub(crate) struct Tool {
    #[serde(rename = "type")]
    pub tool_type: String,
    pub function: FunctionDef,
}

#[derive(Serialize, Clone)]
pub(crate) struct FunctionDef {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct ToolCall {
    pub function: ToolCallFunction,
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct ToolCallFunction {
    pub name: String,
    pub arguments: String,
}

// ── API 请求/响应结构体 ──────────────────────────────────────

#[derive(Serialize)]
pub(crate) struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub frequency_penalty: f64,
    pub presence_penalty: f64,
    pub temperature: f64,
    pub top_p: f64,
    pub max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<Tool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<serde_json::Value>,
    /// DeepSeek 思考模式控制：{"type": "disabled"} 禁用思考，提升 tool_calls 返回率
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<serde_json::Value>,
    /// 结构化 JSON 输出约束（如 {"type":"json_object"}）
    #[serde(rename = "response_format", skip_serializing_if = "Option::is_none")]
    pub response_format: Option<serde_json::Value>,
}

// ── 多模态消息内容 ──────────────────────────────────────────────

/// 一条消息的 content：纯文本仍是字符串，带图片时是内容分段数组
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub(crate) enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrlPart },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct ImageUrlPart {
    pub url: String,
}

impl MessageContent {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// 取纯文本；响应即使按内容分段返回，也只拼接 text 段
    pub(crate) fn plain_text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Parts(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    ContentPart::ImageUrl { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct ChatMessage {
    pub role: String,
    #[serde(default)]
    pub content: Option<MessageContent>,
    #[serde(default)]
    pub tool_calls: Option<Vec<ToolCall>>,
}

impl ChatMessage {
    pub(crate) fn text(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.to_owned(),
            content: Some(MessageContent::text(content)),
            tool_calls: None,
        }
    }

    /// 当前轮用户消息：文本占位在前，每张图前标明 [图片N] 再附 image_url
    pub(crate) fn user_with_images(text: impl Into<String>, images: &[String]) -> Self {
        let text = text.into();
        if images.is_empty() {
            return Self::text("user", text);
        }
        let mut parts = Vec::with_capacity(images.len() * 2 + 1);
        parts.push(ContentPart::Text { text });
        for (index, url) in images.iter().enumerate() {
            parts.push(ContentPart::Text {
                text: format!("[图片{}]", index + 1),
            });
            parts.push(ContentPart::ImageUrl {
                image_url: ImageUrlPart { url: url.clone() },
            });
        }
        Self {
            role: "user".to_owned(),
            content: Some(MessageContent::Parts(parts)),
            tool_calls: None,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ChatResponse {
    pub choices: Vec<ChatChoice>,
    #[serde(default)]
    pub usage: Option<Usage>,
}

#[derive(Deserialize)]
pub(crate) struct Usage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    #[serde(default)]
    pub prompt_cache_hit_tokens: u32,
    #[serde(default)]
    pub prompt_cache_miss_tokens: u32,
}

#[derive(Deserialize)]
pub(crate) struct ChatChoice {
    pub message: ChatMessage,
    /// 上游截断原因：`"length"` 表示输出没写完，工具调用参数可能只剩一半
    #[serde(default)]
    pub finish_reason: Option<String>,
}

impl ChatChoice {
    /// 是否因输出长度上限被截断
    pub(crate) fn truncated_by_length(&self) -> bool {
        self.finish_reason.as_deref() == Some("length")
    }
}

/// 工具调用参数必须是完整 JSON 对象；空串视为无参（部分后端对无参工具返回 ""）
pub(crate) fn parse_tool_arguments(raw: &str) -> Result<serde_json::Value, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(serde_json::json!({}));
    }
    let value: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|_| "工具调用参数不是完整 JSON")?;
    if value.is_object() {
        Ok(value)
    } else {
        Err("工具调用参数不是对象")
    }
}

/// 工具执行结果（表达管线的工具循环使用）
pub(crate) enum ToolOutcome {
    /// 把执行结果回传给模型，继续本轮推理
    Continue(String),
    /// 立即结束循环且不产生任何发言（如 finish 工具 = 她选择沉默）
    Abort,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multimodal_user_message_serializes_as_content_parts() {
        let msg = ChatMessage::user_with_images(
            "看这个[图片1]",
            &["data:image/png;base64,AAA".to_string()],
        );
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["content"][0]["type"], "text");
        assert_eq!(json["content"][0]["text"], "看这个[图片1]");
        assert_eq!(json["content"][1]["type"], "text");
        assert_eq!(json["content"][1]["text"], "[图片1]");
        assert_eq!(json["content"][2]["type"], "image_url");
        assert_eq!(json["content"][2]["image_url"]["url"], "data:image/png;base64,AAA");
    }

    #[test]
    fn text_messages_keep_string_content_and_parse_part_responses() {
        let json = serde_json::to_value(ChatMessage::text("user", "你好")).unwrap();
        assert_eq!(json["content"], "你好");
        let parsed: ChatMessage = serde_json::from_value(serde_json::json!({
            "role": "assistant",
            "content": [
                {"type": "text", "text": "第一段"},
                {"type": "image_url", "image_url": {"url": "x"}}
            ]
        }))
        .unwrap();
        assert_eq!(parsed.content.unwrap().plain_text(), "第一段");
    }

    #[test]
    fn finish_reason_length_marks_truncated_choice() {
        let parsed: ChatResponse = serde_json::from_value(serde_json::json!({
            "choices": [{
                "message": {"role": "assistant", "content": "写到一半"},
                "finish_reason": "length"
            }]
        }))
        .unwrap();
        assert!(parsed.choices[0].truncated_by_length());
        let normal: ChatResponse = serde_json::from_value(serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": "完整"}}]
        }))
        .unwrap();
        assert!(
            !normal.choices[0].truncated_by_length(),
            "旧响应没有 finish_reason 不当作截断"
        );
    }

    #[test]
    fn tool_arguments_reject_truncated_or_non_object_json() {
        assert_eq!(
            parse_tool_arguments("{\"text\":\"你好\"}").unwrap()["text"],
            "你好"
        );
        assert!(
            parse_tool_arguments("").unwrap().is_object(),
            "空参数按无参工具处理"
        );
        assert!(
            parse_tool_arguments("{\"text\":\"写到一半").is_err(),
            "截断 JSON 必须拒绝"
        );
        assert!(
            parse_tool_arguments("[1,2]").is_err(),
            "工具参数必须是对象"
        );
    }
}