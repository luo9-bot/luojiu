//! 历史上下文的 token 预算
//!
//! 只按条数限制历史，挡不住"几条超长消息"：有人贴一段日志、一篇长文，
//! 之后每一轮请求都要为它再付一次钱，模型的注意力也被旧长文占走。
//! 这里从最新一条往回装，装到预算为止；装不下的更早内容不再随请求发送
//! （它们仍在会话历史里，照常参与滚动摘要）。
//!
//! token 数是本地估算，不追求与服务端计费一致：中日韩等非 ASCII 字符按
//! 1 个 token，ASCII 按 4 个字符 1 个 token，每条消息另加固定开销。

/// 每条消息的结构开销（角色标记、分隔符）
const PER_MESSAGE_OVERHEAD: usize = 4;

/// 估算一段文本的 token 数
pub(crate) fn estimate_tokens(text: &str) -> usize {
    let (ascii, wide) = text.chars().fold((0usize, 0usize), |(ascii, wide), c| {
        if c.is_ascii() {
            (ascii + 1, wide)
        } else {
            (ascii, wide + 1)
        }
    });
    wide + ascii.div_ceil(4)
}

/// 取能装进预算的最新一段（保持原顺序）
///
/// 最新一条无论多长都保留：宁可这一轮超一点，也不能让她看不到刚发生的话。
pub(crate) fn newest_within<T>(items: &[T], budget: usize, text_of: impl Fn(&T) -> &str) -> &[T] {
    let mut used = 0usize;
    let kept = items
        .iter()
        .rev()
        .take_while(|item| {
            used += estimate_tokens(text_of(item)) + PER_MESSAGE_OVERHEAD;
            used <= budget
        })
        .count();
    let kept = kept.max(1).min(items.len());
    &items[items.len() - kept..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_wide_and_ascii_text() {
        assert_eq!(estimate_tokens("你好呀"), 3);
        assert_eq!(estimate_tokens("abcdefgh"), 2);
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn keeps_newest_suffix_in_order() {
        let items = ["一二三四五六", "七八", "九十"];
        // 每条另加 4：最后两条共 12，第一条要再加 10
        assert_eq!(newest_within(&items, 12, |s| s), ["七八", "九十"]);
        assert_eq!(newest_within(&items, 100, |s| s), items);
    }

    #[test]
    fn newest_item_survives_even_over_budget() {
        let items = ["短", "这一条特别特别长"];
        assert_eq!(newest_within(&items, 1, |s| s), ["这一条特别特别长"]);
        assert!(newest_within::<&str>(&[], 1, |s| s).is_empty());
    }
}
