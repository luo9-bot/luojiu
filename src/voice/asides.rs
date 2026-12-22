//! 括号动作旁白的剔除
//!
//! `conversation.action_descriptions` 关闭时，提示词会要求她不写"（笑了笑）"，
//! 但提示词只是请求，模型仍会偶尔写出来。这里在发言出口确定性地删掉它们。
//!
//! 只删**看得出是动作或神态**的短括号：括号里要带动作/神态词、不超过
//! [`MAX_ASIDE_CHARS`] 个字、且不含数字与运算符。补充说明（"那个游戏（原神）"）、
//! 算式和颜文字都原样保留。

/// 超过这个长度的括号内容多半是正经说明
const MAX_ASIDE_CHARS: usize = 12;

const CUES: &[&str] = &[
    "笑", "叹", "哭", "哼", "摸", "抱", "盯", "瞥", "戳", "捂", "挠", "眨", "蹭", "扑", "缩", "瞪",
    "愣", "趴", "歪头", "耸肩", "摇头", "点头", "抬头", "低头", "探头", "嘟嘴", "撇嘴", "鼓脸",
    "脸红", "小声", "挥手", "托腮", "凑近", "沉默", "思考",
];

fn is_aside(inner: &str) -> bool {
    let inner = inner.trim();
    !inner.is_empty()
        && inner.chars().count() <= MAX_ASIDE_CHARS
        && !inner
            .chars()
            .any(|c| c.is_ascii_digit() || "=+-*/^<>＝＋".contains(c))
        && CUES.iter().any(|cue| inner.contains(cue))
}

/// 删掉一段发言里的动作旁白，其余文字原样保留
pub(super) fn strip_action_asides(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut rest = segment;
    while let Some(open) = rest.find(['（', '(']) {
        let (before, tail) = rest.split_at(open);
        out.push_str(before);
        let mut chars = tail.char_indices();
        let open_len = chars.next().map_or(0, |(_, c)| c.len_utf8());
        let close = chars.find(|(_, c)| matches!(c, '）' | ')'));
        match close {
            Some((at, c)) if is_aside(&tail[open_len..at]) => rest = &tail[at + c.len_utf8()..],
            _ => {
                out.push_str(&tail[..open_len]);
                rest = &tail[open_len..];
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::strip_action_asides;

    #[test]
    fn removes_action_asides_in_any_position() {
        assert_eq!(strip_action_asides("（笑了笑）好呀"), "好呀");
        assert_eq!(strip_action_asides("才不要(小声)"), "才不要");
        assert_eq!(strip_action_asides("嗯（歪头）什么"), "嗯什么");
        assert_eq!(strip_action_asides("（叹气）"), "");
    }

    #[test]
    fn keeps_explanations_math_and_kaomoji() {
        for text in [
            "那个游戏（原神）还行",
            "算出来是(1+2)*3",
            "开心(｡･ω･｡)",
            "（这一段是很长很长的补充说明还提到了笑话）",
            "没闭合（笑",
        ] {
            assert_eq!(strip_action_asides(text), text);
        }
    }
}
