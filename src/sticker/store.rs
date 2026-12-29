//! 洛玖表情包数据结构和持久化

use crate::util::CachedJson;
use serde::{Deserialize, Serialize};

/// 表情包条目
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StickerEntry {
    /// SHA256 哈希（唯一标识）
    pub hash: String,
    /// 文件路径（相对 data 目录）
    pub path: String,
    /// 情绪标签（逗号分隔）
    pub description: String,
    /// 情绪标签列表
    pub emotions: Vec<String>,
    /// VLM 生成的自然语言描述（用于 AI 上下文，持久化避免重复 VLM 调用）
    #[serde(default)]
    pub vlm_description: Option<String>,
    /// 使用次数
    pub query_count: u32,
    /// 是否已注册（可用）
    pub is_registered: bool,
    /// 是否被封禁
    pub is_banned: bool,
    /// 是否为内置表情（ne_sticker），永不被动替换
    pub is_builtin: bool,
    /// 注册时间
    pub registered_at: u64,
    /// 最后使用时间
    pub last_used_at: u64,
}

/// 表情包存储
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct StickerStore {
    pub stickers: Vec<StickerEntry>,
}

static STORE: CachedJson<StickerStore> = CachedJson::new(store_path, "sticker");

pub(crate) fn store_path() -> std::path::PathBuf {
    crate::config::data_dir().join("stickers.json")
}

/// 原子读改写并落盘：并发注册/计数/封禁不会互相覆盖
pub(crate) fn update_store<R>(change: impl FnOnce(&mut StickerStore) -> R) -> R {
    STORE.update(change)
}

/// 添加条目与落盘是同一步：读改写在一次锁内完成，并发注册不会互相覆盖
///
/// 同 hash 已存在时不覆盖并返回 false。
pub(crate) fn add_entry_and_save(entry: StickerEntry) -> bool {
    STORE.update(|store| {
        if store
            .stickers
            .iter()
            .any(|existing| existing.hash == entry.hash)
        {
            return false;
        }
        store.stickers.push(entry);
        true
    })
}

pub(crate) fn sticker_dir() -> std::path::PathBuf {
    crate::config::data_dir().join("sticker")
}

/// 内置表情包（NeSticker）目录
pub(crate) fn builtin_sticker_dir() -> std::path::PathBuf {
    crate::config::data_dir().join("ne_sticker")
}

pub(crate) fn load_store() -> StickerStore {
    STORE.load()
}

/// 按哈希查找表情包条目
pub(crate) fn find_entry_by_hash(hash: &str) -> Option<StickerEntry> {
    load_store().stickers.into_iter().find(|e| e.hash == hash)
}

/// 更新表情包的 VLM 自然语言描述（找不到就不改，落盘由缓存统一负责）
pub(crate) fn update_vlm_description(hash: &str, description: &str) {
    STORE.update(|store| {
        if let Some(entry) = store.stickers.iter_mut().find(|e| e.hash == hash) {
            entry.vlm_description = Some(description.to_string());
        }
    });
}

