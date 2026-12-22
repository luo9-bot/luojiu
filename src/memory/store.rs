use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// 记忆重要性
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) enum Importance {
    Permanent,
    Important,
    Normal,
}

/// 记忆生命周期状态。旧版 JSON 缺少该字段时按 Active 处理。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MemoryLifecycle {
    #[default]
    Active,
    Frozen,
    Protected,
    Trashed,
}

/// 记忆条目
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MemoryEntry {
    pub content: String,
    pub importance: Importance,
    pub created: u64,
    pub last_accessed: u64,
    pub access_count: u32,
    /// 情绪冲击（-10~+10，正=快乐，负=痛苦）。旧数据缺省为 None。
    /// 冲击极强的记忆平时被压着，偶尔以闪回的方式突现。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emotional_impact: Option<f32>,
    /// 生命周期状态；缺失字段代表旧版活动记忆。
    #[serde(default)]
    pub lifecycle: MemoryLifecycle,
}

impl MemoryEntry {
    /// 新建一条记忆：创建与最后访问同为 `now`，访问计数从 1 开始
    pub(crate) fn new(
        content: &str,
        importance: Importance,
        now: u64,
        emotional_impact: Option<f32>,
    ) -> Self {
        Self {
            content: content.to_string(),
            importance,
            created: now,
            last_accessed: now,
            access_count: 1,
            emotional_impact,
            lifecycle: MemoryLifecycle::Active,
        }
    }
}

// ── 无内存缓存，直接读写磁盘 ─────────────────────────────────────

// ── 文件路径 ────────────────────────────────────────────────────

fn memory_dir() -> PathBuf {
    crate::config::data_dir().join("memory")
}

fn user_path(user_id: u64) -> PathBuf {
    memory_dir().join("users").join(format!("{}.json", user_id))
}

fn group_dir(group_id: u64) -> PathBuf {
    memory_dir().join("groups").join(group_id.to_string())
}

fn group_user_path(group_id: u64, user_id: u64) -> PathBuf {
    group_dir(group_id).join(format!("{}.json", user_id))
}

// ── 文件 I/O ────────────────────────────────────────────────────
//
// 读写都走 `crate::util` 的唯一实现。这里原先自带的 `load_json`/`save_json`
// 与其它六处逐字相同，只是解析失败时更安静（连 warn 都没有）——
// 重复的不是代码，是失败时的行为。

/// 单用户记忆文件
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct MemoryFile {
    pub entries: Vec<MemoryEntry>,
}

// ── CRUD ────────────────────────────────────────────────────────

pub(crate) fn load_user_memory(user_id: u64) -> MemoryFile {
    crate::util::load_at(&user_path(user_id), "memory")
}

pub(crate) fn save_user_memory(user_id: u64, mem: &MemoryFile) {
    crate::util::save_at(&user_path(user_id), "memory", mem);
}

pub(crate) fn load_group_user_memory(group_id: u64, user_id: u64) -> MemoryFile {
    crate::util::load_at(&group_user_path(group_id, user_id), "memory")
}

pub(crate) fn save_group_user_memory(group_id: u64, user_id: u64, mem: &MemoryFile) {
    crate::util::save_at(&group_user_path(group_id, user_id), "memory", mem);
}

/// 初始化：创建存储目录
pub(crate) fn init() {
    let new_dir = memory_dir();
    fs::create_dir_all(new_dir.join("users")).ok();
    fs::create_dir_all(new_dir.join("groups")).ok();
}

/// 有记忆的用户数量
pub(crate) fn load_user_count() -> usize {
    all_user_ids().len()
}

/// 获取所有有记忆的用户列表
pub(crate) fn all_user_ids() -> Vec<u64> {
    let dir = memory_dir().join("users");
    let mut ids = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && name.ends_with(".json")
                && let Ok(uid) = name.trim_end_matches(".json").parse::<u64>()
            {
                ids.push(uid);
            }
        }
    }
    ids
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn old_memory_json_defaults_to_active_lifecycle() {
        let json = r#"{"content":"用户喜欢咖啡","importance":"Important","created":1,"last_accessed":2,"access_count":3}"#;
        let entry: MemoryEntry = serde_json::from_str(json).expect("旧版记忆应继续可读取");
        assert_eq!(entry.lifecycle, MemoryLifecycle::Active);
    }

    #[test]
    fn lifecycle_serializes_as_stable_snake_case_values() {
        assert_eq!(serde_json::to_string(&MemoryLifecycle::Protected).unwrap(), "\"protected\"");
        assert_eq!(serde_json::from_str::<MemoryLifecycle>("\"trashed\"").unwrap(), MemoryLifecycle::Trashed);
    }
}
