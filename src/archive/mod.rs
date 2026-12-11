use serde::{Deserialize, Serialize};

fn archive_path() -> std::path::PathBuf {
    crate::config::data_dir().join("archive.json")
}

// ── 数据结构 ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ArchivedWorkingMemory {
    pub group_id: u64,
    pub user_id: u64,
    pub content: String,
    pub timestamp: u64,
    pub bot_replied: bool,
    pub archived_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ArchivedLongTermMemory {
    pub user_id: u64,
    pub content: String,
    pub importance: String,
    pub created: u64,
    pub archived_at: u64,
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub(crate) struct ArchiveStore {
    pub working_memory: Vec<ArchivedWorkingMemory>,
    pub long_term: Vec<ArchivedLongTermMemory>,
}

/// 归档状态文件：路径固定，读写都走 `util::json` 的唯一实现
static ARCHIVE: crate::util::JsonFile = crate::util::JsonFile::new(archive_path, "archive");

impl ArchiveStore {
    fn load() -> Self {
        ARCHIVE.load()
    }

    fn save(&self) {
        ARCHIVE.save(self);
    }
}

// ── 归档操作 ─────────────────────────────────────────────────

/// 归档过期的群聊工作记忆
pub(crate) fn archive_working_memory(entries: Vec<(u64, crate::working_memory::Entry)>) {
    if entries.is_empty() {
        return;
    }
    let mut store = ArchiveStore::load();
    let now = crate::util::now_secs();
    for (group_id, entry) in entries {
        store.working_memory.push(ArchivedWorkingMemory {
            group_id,
            user_id: entry.user_id,
            content: entry.content,
            timestamp: entry.timestamp,
            bot_replied: entry.bot_replied,
            archived_at: now,
        });
    }
    store.save();
}

/// 归档长期记忆 (用户遗忘或过期时)
pub(crate) fn archive_long_term_memory(user_id: u64, entries: Vec<crate::memory::MemoryEntry>) {
    if entries.is_empty() {
        return;
    }
    let mut store = ArchiveStore::load();
    let now = crate::util::now_secs();
    for entry in entries {
        let importance = match entry.importance {
            crate::memory::Importance::Permanent => "permanent",
            crate::memory::Importance::Important => "important",
            crate::memory::Importance::Normal => "normal",
        };
        store.long_term.push(ArchivedLongTermMemory {
            user_id,
            content: entry.content,
            importance: importance.to_string(),
            created: entry.created,
            archived_at: now,
        });
    }
    store.save();
}

/// 返回归档统计 (用于启动日志)
pub(crate) fn stats() -> (usize, usize) {
    let store = ArchiveStore::load();
    (store.working_memory.len(), store.long_term.len())
}
