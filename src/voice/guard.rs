//! 发言出口清理与守门：去掉包裹引号/自我前缀，过滤工具泄漏与转写复读

use tracing::warn;

use super::asides;
use crate::config;

/// 最小化清理：去掉包裹引号和"名字："前缀
///
/// 不做任何"人性手术"——她的语气由她自己控制，
/// 分段、标点、表情都保持原样交给发送端按 |^| 和换行分泡。
pub(super) fn clean_voice_reply(reply: &str, bot_name: &str) -> String {
    let mut text = reply.trim().to_string();

    // 去掉成对包裹的引号（模型偶尔会把整条发言包进引号）
    for (open, close) in [("“", "”"), ("\"", "\""), ("「", "」")] {
        if text.starts_with(open) && text.ends_with(close) && text.chars().count() > 2 {
            text = text[open.len()..text.len() - close.len()]
                .trim()
                .to_string();
        }
    }

    // 去掉 "洛玖：" / "洛玖:" 式的自我前缀
    let prefix = format!("{bot_name}：");
    if let Some(rest) = text.strip_prefix(&prefix) {
        text = rest.trim().to_string();
    }
    let prefix = format!("{bot_name}:");
    if let Some(rest) = text.strip_prefix(&prefix) {
        text = rest.trim().to_string();
    }

    text
}

/// 出口守门：过滤绝不该成为发言的内容
///
/// 逐段剔除两类污染（与发送端一致地按 |^| 和换行分段）：
/// - 工具调用语法泄漏（finish(reason: ...) 之类被当成文字输出）
/// - 记忆流转写格式的复读（土豆：[土豆 15:16] “finish”）
///
/// 工具泄漏是**整轮污染**：模型一旦把工具调用写进正文，同一轮的
/// 其它段落也都在同一种错乱状态里（真实案例：`然后呢?你要干嘛|^|say 内容|^|
/// 那个人机的梗玩过好几轮了`）。此时不能只剔坏段——把剩下的话发出去
/// 等于把她半句内心独白当成发言。整轮按沉默收场，比发错话更像人。
///
/// 转写复读是**分段污染**：只剔掉复读段，同一轮的正常发言保留。
pub(super) fn guard_voice_reply(reply: &str, bot_name: &str, tool_names: &[&str]) -> Option<String> {
    let cleaned = clean_voice_reply(reply, bot_name);
    let (cleaned, had_html) = crate::util::strip_html_tags(&cleaned);
    if had_html {
        warn!(reply = %reply, "voice: 已剥离模型输出中的 HTML 标签");
    }
    let cleaned = if cleaned.contains("[CQ:") {
        warn!(reply = %reply, "voice: 已剥离模型输出中的 CQ 码");
        crate::util::strip_cq_codes(&cleaned)
    } else {
        cleaned
    };
    if cleaned.is_empty() {
        return None;
    }

    let segments: Vec<&str> = cleaned
        .split("|^|")
        .flat_map(|s| s.split('\n'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    // 逐段检查：一段工具泄漏 ⇒ 整轮不可信（判定与剔除的范围不同）
    if let Some(leaked) = segments
        .iter()
        .find_map(|s| crate::ai::detect_leaked_tool_call(s, tool_names))
    {
        warn!(
            tool = leaked,
            reply = %cleaned,
            "voice: blocked leaked tool call, whole turn treated as silence"
        );
        return None;
    }

    let kept: Vec<&str> = segments
        .into_iter()
        .filter(|s| {
            if crate::ai::is_transcribed_echo(s) {
                warn!(segment = %s, "voice: blocked transcribed echo in reply");
                false
            } else {
                true
            }
        })
        .collect();

    // 用户关掉动作描述后，出口处按同一设置确定性剔除括号旁白
    let allow_actions = config::get().conversation.action_descriptions;
    let spoken: Vec<String> = kept
        .into_iter()
        .map(|s| {
            if allow_actions {
                s.to_string()
            } else {
                asides::strip_action_asides(s)
            }
        })
        .filter(|s| !s.is_empty())
        .collect();

    if spoken.is_empty() {
        return None;
    }
    Some(spoken.join("|^|"))
}
