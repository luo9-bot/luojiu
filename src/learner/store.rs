//! 表达学习数据结构和持久化

use crate::util::CachedJson;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ExpressionHabit {
    pub situation: String,
    pub style: String,
    pub count: u32,
    pub source_group: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) enum JargonType {
    Pinyin,
    English,
    Chinese,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct JargonEntry {
    pub content: String,
    pub jargon_type: JargonType,
    pub meaning: String,
    pub source_group: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LearnerStore {
    pub expressions: Vec<ExpressionHabit>,
    pub jargon: Vec<JargonEntry>,
    pub last_learned: HashMap<u64, u64>,
}

static STORE: CachedJson<LearnerStore> = CachedJson::new(store_path, "learner");

pub(crate) fn store_path() -> std::path::PathBuf {
    crate::config::data_dir().join("learner.json")
}

pub(crate) fn load_store() -> LearnerStore {
    STORE.load()
}

/// 原子读改写并落盘：表达与黑话按群归并时不能整份覆盖别的群的学习结果
pub(crate) fn update_store<R>(change: impl FnOnce(&mut LearnerStore) -> R) -> R {
    STORE.update(change)
}

pub(crate) const LEARN_INTERVAL_SECS: u64 = 30;
pub(crate) const MIN_MESSAGES: usize = 5;
pub(crate) const SIMILARITY_THRESHOLD: f64 = 0.75;
/// 每个群最多攒这么多条待学习素材；超了丢最旧的，避免安静群长期占内存
pub(crate) const PENDING_MAX: usize = 80;
/// 单条素材进模型前最多保留的字符数
pub(crate) const MESSAGE_MAX_CHARS: usize = 120;
