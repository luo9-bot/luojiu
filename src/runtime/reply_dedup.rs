/// 回复去重与频率追踪器
///
/// 跟踪最近发送的回复内容和表情包，防止重复和频率失控。
/// 1. ReplyEffectTracker → 追踪回复后用户反馈
/// 2. reply_follow_up_secs → 冷却控制
/// 3. Sticker 去重 → exclude_hashes 参数
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::util::MutexExt;

// ── 进程级共享台账 ──────────────────────────────────────────────
// 私聊每条批次由独立线程处理，thread_local 的台账在每个新线程里都是空的：
// 私聊的回复去重和「最近发过的表情包」因此从未生效。群聊与私聊共用一份进程级
// 状态，跨线程仍然记得刚说过什么、刚发过哪张表情包。
static GLOBAL_DEDUP: OnceLock<Mutex<ReplyDedupTracker>> = OnceLock::new();

fn tracker() -> &'static Mutex<ReplyDedupTracker> {
    GLOBAL_DEDUP.get_or_init(|| Mutex::new(ReplyDedupTracker::new()))
}

/// 在共享 tracker 中记录一条已发送的回复
pub(crate) fn record(group_id: u64, text: &str) {
    tracker().lock_recover().record_reply(group_id, text);
}

/// 检查是否与最近发送的回复重复（精确哈希 + 相似度）
pub(crate) fn is_duplicate(group_id: u64, text: &str) -> bool {
    tracker()
        .lock_recover()
        .has_recent_similar_reply(group_id, text, 0.85)
}

/// 记录一条已发送的表情包
pub(crate) fn record_sticker(group_id: u64, hash: &str) {
    tracker().lock_recover().record_sticker(group_id, hash);
}

/// 获取最近的表情包哈希列表（用于排除）
pub(crate) fn get_recent_sticker_hashes(group_id: u64, max_age_secs: u64) -> Vec<String> {
    tracker()
        .lock_recover()
        .get_recent_sticker_hashes(group_id, max_age_secs)
}

/// 一条已发送的回复记录
#[derive(Debug, Clone)]
pub(crate) struct ReplyRecord {
    /// 回复文本
    pub text: String,
}

/// 一条已发送的表情记录
#[derive(Debug, Clone)]
pub(crate) struct StickerRecord {
    pub hash: String,
    pub sent_at: Instant,
}

/// 最近回复缓存
const MAX_RECENT_REPLIES: usize = 16;
/// 最近表情缓存
const MAX_RECENT_STICKERS: usize = 32;

/// 回复去重状态
pub(crate) struct ReplyDedupTracker {
    /// 按群组存最近回复 (group_id -> VecDeque<ReplyRecord>)
    group_replies: HashMap<u64, VecDeque<ReplyRecord>>,
    /// 按群组存最近表情 (group_id -> VecDeque<StickerRecord>)
    group_stickers: HashMap<u64, VecDeque<StickerRecord>>,
    /// 已发送文本的完全匹配哈希 (用于跨群去重)
    reply_text_hashes: VecDeque<u64>,
}

impl ReplyDedupTracker {
    pub(crate) fn new() -> Self {
        Self {
            group_replies: HashMap::new(),
            group_stickers: HashMap::new(),
            reply_text_hashes: VecDeque::with_capacity(MAX_RECENT_REPLIES),
        }
    }

    /// 记录一条已发送的回复
    pub(crate) fn record_reply(&mut self, group_id: u64, text: &str) {
        let hash = text_hash(text);
        self.reply_text_hashes.push_back(hash);
        if self.reply_text_hashes.len() > MAX_RECENT_REPLIES {
            self.reply_text_hashes.pop_front();
        }

        let entry = self.group_replies.entry(group_id).or_default();
        entry.push_back(ReplyRecord {
            text: text.to_string(),
        });
        if entry.len() > MAX_RECENT_REPLIES {
            entry.pop_front();
        }
    }

    /// 记录一条已发送的表情包
    pub(crate) fn record_sticker(&mut self, group_id: u64, hash: &str) {
        let entry = self.group_stickers.entry(group_id).or_default();
        entry.push_back(StickerRecord {
            hash: hash.to_string(),
            sent_at: Instant::now(),
        });
        if entry.len() > MAX_RECENT_STICKERS {
            entry.pop_front();
        }
    }

    /// 检查最近是否发过非常相似的回复
    pub(crate) fn has_recent_similar_reply(
        &self,
        group_id: u64,
        text: &str,
        threshold: f64,
    ) -> bool {
        let hash = text_hash(text);
        // 精确哈希匹配（快速路径）
        if self.reply_text_hashes.iter().any(|&h| h == hash) {
            return true;
        }
        // 群组级别相似度检查（慢路径）
        if let Some(replies) = self.group_replies.get(&group_id) {
            for record in replies.iter().rev().take(8) {
                if text_similarity(text, &record.text) > threshold {
                    return true;
                }
            }
        }
        false
    }

    /// 获取最近的表情包哈希列表（用于排除）
    pub(crate) fn get_recent_sticker_hashes(
        &self,
        group_id: u64,
        max_age_secs: u64,
    ) -> Vec<String> {
        self.group_stickers
            .get(&group_id)
            .map(|stickers| {
                stickers
                    .iter()
                    .rev()
                    .filter(|s| s.sent_at.elapsed().as_secs() < max_age_secs)
                    .take(16)
                    .map(|s| s.hash.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// 简单的文本哈希（用于快速去重）
fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // 归一化：去空格、转小写
    let normalized: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect();
    normalized.hash(&mut hasher);
    hasher.finish()
}

/// 计算两个文本的相似度（基于字符交集 + 完全匹配检测）
fn text_similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    // 归一化后比较
    let na: String = a.chars().filter(|c| !c.is_whitespace()).collect();
    let nb: String = b.chars().filter(|c| !c.is_whitespace()).collect();
    if na.len() < 2 || nb.len() < 2 {
        return if na == nb { 1.0 } else { 0.0 };
    }
    // 完全匹配
    if na == nb {
        return 1.0;
    }
    // 字符交集相似度
    let set_a: std::collections::HashSet<char> = na.chars().collect();
    let common = nb.chars().filter(|c| set_a.contains(c)).count();
    common as f64 / na.len().max(nb.len()) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_text_hash_same() {
        assert_eq!(text_hash("你好吗"), text_hash("你好吗"));
    }

    #[test]
    fn test_text_hash_normalized() {
        assert_eq!(text_hash(" 你好 "), text_hash("你好"));
    }

    #[test]
    fn test_text_similarity_identical() {
        assert!((text_similarity("今天天气真好", "今天天气真好") - 1.0).abs() < 0.01);
    }

    #[test]
    fn test_text_similarity_different() {
        assert!(text_similarity("abc", "xyz") < 0.5);
    }

    #[test]
    fn test_recent_similar() {
        let mut tracker = ReplyDedupTracker::new();
        tracker.record_reply(1, "好的我知道了");
        assert!(tracker.has_recent_similar_reply(1, "好的我知道了", 0.9));
    }

    #[test]
    fn replies_and_stickers_are_shared_across_threads() {
        let reply_group = 987_654_321;
        let sticker_group = 987_654_322;
        let handle = std::thread::spawn(move || {
            record(reply_group, "跨线程也要记得刚说过的话");
            record_sticker(sticker_group, "hash_shared");
        });
        handle.join().expect("记录线程正常结束");
        assert!(
            is_duplicate(reply_group, "跨线程也要记得刚说过的话"),
            "私聊批次在独立线程上处理，回复去重必须跨线程生效"
        );
        assert_eq!(
            get_recent_sticker_hashes(sticker_group, 300),
            vec!["hash_shared".to_string()],
            "最近表情包台账也要跨线程共享，才能避免连续发同一张"
        );
        assert!(
            get_recent_sticker_hashes(sticker_group + 1, 300).is_empty(),
            "不同会话的最近表情包互不串线"
        );
    }
}
