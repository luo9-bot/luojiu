//! 只观察固定的起手语，不从聊天正文里截取任意前缀带回下一轮。

use serde::{Deserialize, Serialize};

/// 口头禅偶尔连用很自然，第三次用同一句铺垫才值得留意。
const THRESHOLD: u32 = 3;
const PHRASES: &[&str] = &[
    "说实话",
    "说真的",
    "老实说",
    "有一说一",
    "怎么说呢",
    "不得不说",
    "说白了",
    "我觉得",
    "我感觉",
];

pub(super) fn identify(opening: &str) -> Option<&'static str> {
    PHRASES.iter().copied().find(|s| opening.starts_with(s))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Run {
    phrase: String,
    count: u32,
}

impl Run {
    pub(super) fn next(previous: Option<&Self>, phrase: &'static str) -> Self {
        let count = previous
            .filter(|run| run.phrase == phrase)
            .map_or(1, |run| run.count.saturating_add(1));
        Self {
            phrase: phrase.to_owned(),
            count,
        }
    }

    pub(super) fn observation(&self) -> Option<String> {
        // 从状态文件读回的短语也只按内置原文展示。
        let phrase = PHRASES.iter().find(|&&s| s == self.phrase)?;
        (self.count >= THRESHOLD).then(|| {
            format!(
                "你连着 {} 轮都拿「{phrase}」起头了。这回不铺垫，直接接对方那句话也挺自然。",
                self.count
            )
        })
    }
}
