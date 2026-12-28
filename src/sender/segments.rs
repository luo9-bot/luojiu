//! 消息分段处理：系统消息分段与 AI 回复气泡整形

/// 消息分段分隔符
pub(crate) const SEGMENT_SEP: &str = "|^|";

/// 单次发送最多拆分的消息条数：真人连发一般不会超过 3~4 条
const MAX_SEGMENT_COUNT: usize = 4;

/// 可以自然断句的标点：句末与句中的停顿都算候选断点
const BREAK_PUNCTUATION: &[char] = &[
    '，', ',', '。', '.', '！', '!', '？', '?', '、', '；', ';', '：', ':', '…',
];

/// 紧跟在标点后的收尾符号，断句时随前一个气泡一起保留
const CLOSING_PUNCTUATION: &[char] = &['”', '’', '」', '』', '）', ')', '"', '\'', ']', '】', '》'];

/// 规范化消息分段分隔符：将 AI 生成的不完整 "|^" 或 "^|" 补全为 "|^|"
pub(crate) fn normalize_segment_sep(reply: &str) -> String {
    let mut normalized = reply.replace("\r\n", "\n");
    while normalized.contains("\n\n") {
        normalized = normalized.replace("\n\n", "\n");
    }

    if !normalized.contains('^') {
        return normalized;
    }

    let chars: Vec<char> = normalized.chars().collect();
    let len = chars.len();
    let mut is_sep: Vec<bool> = vec![false; len];

    for i in 0..len {
        if chars[i] != '^' {
            continue;
        }
        let has_pipe_before = i > 0 && chars[i - 1] == '|';
        let has_pipe_after = i + 1 < len && chars[i + 1] == '|';
        if has_pipe_before || has_pipe_after {
            is_sep[i] = true;
            if has_pipe_before {
                is_sep[i - 1] = true;
            }
            if has_pipe_after {
                is_sep[i + 1] = true;
            }
        }
    }

    let mut out = String::with_capacity(len + 8);
    let mut i = 0;
    while i < len {
        if is_sep[i] {
            while i < len && is_sep[i] {
                i += 1;
            }
            out.push_str("|^|");
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }

    out
}

/// 清理 AI 回复：移除自记忆标签、Unicode emoji
///
/// 所有 AI 生成的消息发送前都应经过此函数。
/// 不改动她的文字本身——空格是自然的停顿，语气由她自己控制。
pub(crate) fn clean_reply(reply: &str) -> String {
    // 1. 移除自记忆分类标签 [经历] [反思] [计划] [感受]
    const SELF_TAGS: &[&str] = &["[经历]", "[反思]", "[计划]", "[感受]"];
    let mut result = reply.to_string();
    for tag in SELF_TAGS {
        result = result.replace(tag, "");
    }

    // 2. 移除 Unicode emoji（AI 不应发送 emoji，使用表情包系统代替）
    result = crate::emoji::strip_emoji(&result);

    // 3. 规范化连续分段符
    result.replace("|^||^|", "|^|")
}

/// 单独成一条气泡时显得像「话说一半」的句尾续接标点
const TRAILING_CONTINUATION: &[char] = &['，', ',', '、', '；', ';'];

/// 按 `|^|` 和换行拆出原始片段（先不处理标点与超量合并）
fn split_raw_segments(normalized_reply: &str) -> Vec<String> {
    if normalized_reply.contains(SEGMENT_SEP) {
        normalized_reply
            .split(SEGMENT_SEP)
            .flat_map(|s| s.split('\n'))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        normalized_reply
            .split('\n')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

/// 收起单独一条气泡末尾的续接标点：真人发完一句不会还挂着逗号等别人接
fn strip_trailing_continuation(segment: &str) -> String {
    segment
        .trim()
        .trim_end_matches(TRAILING_CONTINUATION)
        .trim_end()
        .to_string()
}

/// 限制分段数量：超出部分并入最后一段（保留换行，避免不同段落粘连）
fn cap_segment_count(mut segments: Vec<String>) -> Vec<String> {
    if segments.len() > MAX_SEGMENT_COUNT {
        let overflow: String = segments.split_off(MAX_SEGMENT_COUNT).join("\n");
        if let Some(last) = segments.last_mut() {
            last.push('\n');
            last.push_str(&overflow);
        }
    }
    segments
}

/// 将已规范化的系统消息按 `|^|` 和换行分割为最终发送片段
///
/// 系统命令、提醒投递保持逐行/分段原样发送；拆成多条时每条气泡各自收起句尾
/// 逗号/顿号/分号；超出条数上限合并成一条时，合并内部的换行保留原来的逗号，
/// 只收起整条最后多余的续接标点。
pub(crate) fn split_segments(normalized_reply: &str) -> Vec<String> {
    let raw = split_raw_segments(normalized_reply);
    if raw.is_empty() {
        return raw;
    }
    let split_into_multiple = raw.len() > 1;
    let mut segments = cap_segment_count(raw);

    if split_into_multiple {
        segments = segments
            .into_iter()
            .map(|segment| strip_trailing_continuation(&segment))
            .filter(|segment| !segment.is_empty())
            .collect();
    }
    segments
}

/// 文本是否以停顿/句末标点结尾（忽略收尾引号与括号）
fn ends_with_break(text: &str) -> bool {
    for c in text.chars().rev() {
        if c.is_whitespace() || CLOSING_PUNCTUATION.contains(&c) {
            continue;
        }
        return BREAK_PUNCTUATION.contains(&c);
    }
    false
}

/// 文本是否以停顿标点开头
fn starts_with_break(text: &str) -> bool {
    text.chars()
        .find(|c| !c.is_whitespace())
        .is_some_and(|c| BREAK_PUNCTUATION.contains(&c))
}

/// 把几段短话并成一段：缺标点的交界补中文逗号，已有标点保持原样
fn merge_raw_segments(raw: &[String]) -> String {
    let mut merged = String::new();
    for segment in raw {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        if !merged.is_empty() && !ends_with_break(&merged) && !starts_with_break(segment) {
            merged.push('，');
        }
        merged.push_str(segment);
    }
    strip_trailing_continuation(&merged)
}

/// 把超过长度上限的一段话按标点自然断句，优先在标点后断开
///
/// 句尾续接标点会被收起；完全没有标点的长句在最近的上限位置硬分。
fn split_text_to_limit(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(1);
    let chars: Vec<char> = text.chars().collect();
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        while start < chars.len() && chars[start].is_whitespace() {
            start += 1;
        }
        if start >= chars.len() {
            break;
        }
        if chars.len() - start <= limit {
            let tail: String = chars[start..].iter().collect();
            let tail = strip_trailing_continuation(&tail);
            if !tail.is_empty() {
                chunks.push(tail);
            }
            break;
        }
        let hard_end = start + limit;
        let mut end = hard_end;
        for candidate in (start + 1..=hard_end).rev() {
            if !BREAK_PUNCTUATION.contains(&chars[candidate - 1]) {
                continue;
            }
            let mut after = candidate;
            while after < chars.len() && CLOSING_PUNCTUATION.contains(&chars[after]) {
                after += 1;
            }
            if after <= hard_end {
                end = after;
                break;
            }
        }
        let chunk: String = chars[start..end].iter().collect();
        let chunk = strip_trailing_continuation(&chunk);
        if !chunk.is_empty() {
            chunks.push(chunk);
        }
        start = end;
    }
    chunks
}

/// 把一次 AI 回复整形为气泡序列
///
/// - 几句话加起来不超过上限时并成一条，缺标点的交界补逗号；
/// - 超过上限时优先在标点处断句，每条不超过上限；没有标点的长句按上限硬分；
/// - 最多 4 条气泡，超出部分并入最后一条。
pub(crate) fn shape_ai_reply(normalized_reply: &str, max_chars: usize) -> Vec<String> {
    let raw = split_raw_segments(normalized_reply);
    if raw.is_empty() {
        return raw;
    }
    let merged = merge_raw_segments(&raw);
    if merged.is_empty() {
        return Vec::new();
    }
    let limit = max_chars.max(1);
    let bubbles = if merged.chars().count() <= limit {
        vec![merged]
    } else {
        split_text_to_limit(&merged, limit)
    };
    cap_segment_count(bubbles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_incomplete_separators() {
        assert_eq!(normalize_segment_sep("嗯^|好"), "嗯|^|好");
        assert_eq!(normalize_segment_sep("嗯|^好"), "嗯|^|好");
        assert_eq!(normalize_segment_sep("嗯|^||^|好"), "嗯|^|好");
        assert_eq!(normalize_segment_sep("嗯\n\n好"), "嗯\n好");
        // 单个 ^ 不是分隔符
        assert_eq!(normalize_segment_sep("a^b"), "a^b");
    }

    #[test]
    fn splits_by_separator_and_newline() {
        assert_eq!(split_segments("嗯|^|好|^|再见"), vec!["嗯", "好", "再见"]);
        assert_eq!(split_segments("嗯\n好"), vec!["嗯", "好"]);
        assert_eq!(split_segments("嗯|^|好\n再见"), vec!["嗯", "好", "再见"]);
        // 空段被剔除
        assert_eq!(split_segments("嗯|^|\n|^|好"), vec!["嗯", "好"]);
    }

    #[test]
    fn overflow_segments_join_with_newline() {
        let joined = split_segments("一|^|二|^|三|^|四|^|五|^|六");
        assert_eq!(joined.len(), MAX_SEGMENT_COUNT);
        assert_eq!(joined[0], "一");
        assert_eq!(joined[3], "四\n五\n六");
    }

    #[test]
    fn within_limit_stays_unmerged() {
        assert_eq!(split_segments("一|^|二|^|三|^|四").len(), 4);
    }

    #[test]
    fn trailing_commas_are_dropped_when_bubbles_are_split() {
        assert_eq!(
            split_segments("我觉得，|^|还是算了，|^|你呢"),
            vec!["我觉得", "还是算了", "你呢"]
        );
        assert_eq!(
            split_segments("先这样，\n再想想；\n最后再说"),
            vec!["先这样", "再想想", "最后再说"]
        );
        assert_eq!(
            split_segments("我觉得，"),
            vec!["我觉得，"],
            "没有拆成多条时保持原样"
        );
    }

    #[test]
    fn merged_overflow_keeps_inner_comma_but_drops_the_final_one() {
        let merged = split_segments("一，|^|二，|^|三，|^|四，|^|五，|^|六，");
        assert_eq!(merged.len(), MAX_SEGMENT_COUNT);
        assert_eq!(merged[0], "一");
        assert_eq!(merged[1], "二");
        assert_eq!(merged[2], "三");
        assert_eq!(
            merged[3], "四，\n五，\n六",
            "合并成一条时内部逗号要保留，只收起最后多余的逗号"
        );
    }

    #[test]
    fn short_reply_merges_into_one_bubble() {
        assert_eq!(
            shape_ai_reply("泡面汤不给我喝了|^|你今天怎么回事", 30),
            vec!["泡面汤不给我喝了，你今天怎么回事"]
        );
        assert_eq!(
            shape_ai_reply("猜的\n又没规定土豆必须是女的", 30),
            vec!["猜的，又没规定土豆必须是女的"]
        );
        assert_eq!(
            shape_ai_reply("吃了吗？|^|没吃", 30),
            vec!["吃了吗？没吃"]
        );
        assert_eq!(
            shape_ai_reply("我觉得，|^|还是算了", 30),
            vec!["我觉得，还是算了"]
        );
    }

    #[test]
    fn single_short_reply_stays_one_bubble() {
        assert_eq!(shape_ai_reply("嗯", 30), vec!["嗯"]);
        assert_eq!(shape_ai_reply("一二三四五", 5), vec!["一二三四五"]);
        assert!(shape_ai_reply(" \n ", 30).is_empty());
    }

    #[test]
    fn long_reply_splits_at_punctuation_within_limit() {
        let limit = 10;
        let bubbles = shape_ai_reply("今天天气真不错，我们出去玩吧，顺便买点吃的", limit);
        assert_eq!(bubbles, vec!["今天天气真不错", "我们出去玩吧", "顺便买点吃的"]);
        assert!(bubbles.iter().all(|b| b.chars().count() <= limit));
    }

    #[test]
    fn long_reply_without_punctuation_hard_splits() {
        let bubbles = shape_ai_reply(&"啊".repeat(25), 10);
        let lengths: Vec<usize> = bubbles.iter().map(|b| b.chars().count()).collect();
        assert_eq!(lengths, vec![10, 10, 5]);
        assert_eq!(bubbles.concat(), "啊".repeat(25));
    }

    #[test]
    fn very_long_reply_keeps_at_most_four_bubbles() {
        let text = "一二三四五六七八九十".repeat(3);
        let bubbles = shape_ai_reply(&text, 5);
        assert_eq!(bubbles.len(), MAX_SEGMENT_COUNT);
        let total: usize = bubbles.iter().map(|b| b.replace('\n', "").chars().count()).sum();
        assert_eq!(total, 30);
        assert!(bubbles[3].contains('\n'));
    }

    #[test]
    fn zero_limit_falls_back_to_one_char() {
        assert_eq!(shape_ai_reply("嗯好", 0), vec!["嗯", "好"]);
    }
}