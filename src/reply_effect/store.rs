//! 回复效果数据结构和持久化

use crate::util::CachedJson;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) enum EffectStatus {
    Pending,
    Finalized,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct FollowupMessage {
    pub user_id: u64,
    pub content: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReplyEffectRecord {
    pub reply_text: String,
    pub target_user: u64,
    pub group_id: u64,
    pub sent_at: u64,
    pub followups: Vec<FollowupMessage>,
    pub asi_score: Option<f64>,
    pub status: EffectStatus,
    /// 训练留档 replies.db 的行 id——评分定稿时把 reward 写回（旧记录无此字段）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_reply_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct EffectStore {
    pub records: Vec<ReplyEffectRecord>,
}

static STORE: CachedJson<EffectStore> = CachedJson::new(store_path, "reply_effect");

pub(crate) fn store_path() -> std::path::PathBuf {
    crate::config::data_dir().join("reply_effects.json")
}

pub(crate) fn load_store() -> EffectStore {
    STORE.load()
}

pub(crate) fn save_store(store: &EffectStore) {
    STORE.store(store);
}

pub(crate) const OBSERVATION_WINDOW: u64 = 600;
pub(crate) const MAX_FOLLOWUPS: usize = 10;
pub(crate) const MAX_ACTIVE_RECORDS: usize = 20;
