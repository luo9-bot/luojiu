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

pub(crate) fn save_store(store: &LearnerStore) {
    STORE.store(store);
}

pub(crate) const LEARN_INTERVAL_SECS: u64 = 30;
pub(crate) const MIN_MESSAGES: usize = 5;
pub(crate) const SIMILARITY_THRESHOLD: f64 = 0.75;
