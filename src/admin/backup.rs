//! 数据备份：JSON 状态文件副本与状态库整库快照
//!
//! 两类备份的语义不同，所以各自一个桶：
//!
//! - `backups/archive/`：`archive.json` 的历史副本，恢复就是覆盖回去。
//! - `backups/state_db/`：整个 SQLite 状态库的一致快照，恢复会回滚**所有**表
//!   （会话、提醒、配额都在内），页面上必须把这句话写出来。
//!
//! 类型名来自 HTTP 请求体，**所有**路径拼装都从 [`kind_of`] + [`resolve`] 走：
//! 一处直接 `join` 就是一次任意文件读取/删除。

use std::path::{Path, PathBuf};

use tracing::{debug, info, warn};

use crate::config;

/// 每类备份保留的份数
const KEEP_PER_KIND: usize = 20;

/// 状态库快照的桶名，同时也是它在 API 里的类型名
const STATE_DB: &str = "state_db";

/// 备份的两种语义
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// 单个 JSON 状态文件的历史副本
    Json,
    /// 整库快照
    StateDb,
}

impl Kind {
    fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::StateDb => "db",
        }
    }

    fn bucket(self) -> &'static str {
        match self {
            Self::Json => "archive",
            Self::StateDb => STATE_DB,
        }
    }
}

/// 请求里的类型名 → 备份种类
///
/// 三个状态库领域（情绪/黑名单/工作记忆）共用同一份整库快照：
/// 它们的"备份"本来就是同一张库，按领域存三份只会得到三份相同的整库副本。
fn kind_of(data_type: &str) -> Option<Kind> {
    match data_type {
        "archive" => Some(Kind::Json),
        "emotion" | "blocklist" | "working_memory" | STATE_DB => Some(Kind::StateDb),
        _ => None,
    }
}

/// 备份文件名：`{桶名}_{本地年月日}_{本地时分秒}.{后缀}`
///
/// 用可读时间而不是"第几天"：`prune` 按文件名排序决定删哪份，
/// 只有同一格式、同一宽度的时间前缀才让这个排序等于时间序。
fn stamp(secs: u64) -> String {
    let (year, month, day) = crate::util::ts_to_ymd_cst(secs);
    let secs_of_day = crate::util::secs_of_day_cst(secs);
    format!(
        "{year:04}{month:02}{day:02}_{:02}{:02}{:02}",
        secs_of_day / 3600,
        (secs_of_day / 60) % 60,
        secs_of_day % 60
    )
}

fn bucket_dir(kind: Kind) -> PathBuf {
    config::data_dir().join("backups").join(kind.bucket())
}

/// JSON 备份的来源文件（当前只有归档）
fn json_source() -> PathBuf {
    config::data_dir().join("archive.json")
}

/// 新建一份备份，返回落盘路径
fn create(kind: Kind) -> Result<PathBuf, String> {
    let dir = bucket_dir(kind);
    std::fs::create_dir_all(&dir).map_err(|error| format!("创建备份目录失败: {error}"))?;
    let target = dir.join(format!(
        "{}_{}.{}",
        kind.bucket(),
        stamp(crate::util::now_secs()),
        kind.extension()
    ));
    match kind {
        Kind::Json => {
            let source = json_source();
            if !source.is_file() {
                return Err("没有可备份的状态文件".into());
            }
            std::fs::copy(&source, &target)
                .map_err(|error| format!("复制状态文件失败: {error}"))?;
        }
        Kind::StateDb => crate::db::db()
            .snapshot_into(&target)
            .map_err(|error| format!("状态库快照失败: {error}"))?,
    }
    prune(&dir);
    debug!(path = ?target, "backup: created");
    Ok(target)
}

/// 只保留最新的 [`KEEP_PER_KIND`] 份
///
/// 两类备份都要裁：只给 JSON 裁、给状态库快照留口子，等于让
/// 每一次情绪/黑名单改动都多一份整库文件，永不回收。
fn prune(dir: &Path) {
    let mut entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(reader) => reader.filter_map(|entry| entry.ok()).map(|e| e.path()).collect(),
        Err(_) => return,
    };
    if entries.len() <= KEEP_PER_KIND {
        return;
    }
    // 文件名里的时间前缀同宽同序，字典序即时间序
    entries.sort();
    let stale = entries.len() - KEEP_PER_KIND;
    for path in entries.into_iter().take(stale) {
        std::fs::remove_file(&path).ok();
    }
}

/// 改数据之前先留一份
///
/// 调用点不知道自己的类型属于哪个桶（它们只知道自己改的是"情绪"/"黑名单"/…），
/// 映射在这里做；未知类型留一条 warn，而不是静默成功。
pub(crate) fn before_modify(data_type: &str) {
    match kind_of(data_type) {
        Some(kind) => {
            if let Err(error) = create(kind) {
                warn!(data_type, %error, "backup: 改动前备份失败");
            }
        }
        None => warn!(data_type, "backup: 未知的数据类型，未做备份"),
    }
}

/// 创建一份备份（管理页"创建"按钮）
pub(crate) fn create_for(data_type: &str) -> Result<(), String> {
    let kind = kind_of(data_type).ok_or_else(|| format!("未知的备份类型: {data_type}"))?;
    create(kind).map(|_| ())
}

/// 文件名的形状校验：字符集、长度、后缀
fn check_filename(filename: &str, extension: &str) -> Result<(), String> {
    if filename.is_empty() || filename.len() > 128 {
        return Err("备份文件名长度不合法".into());
    }
    if !filename
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        return Err("备份文件名含非法字符".into());
    }
    if !filename.ends_with(&format!(".{extension}")) {
        return Err(format!("备份文件名必须以 .{extension} 结尾"));
    }
    Ok(())
}

/// 把 (类型, 文件名) 解析成一个确实存在的备份路径
fn resolve(data_type: &str, filename: &str) -> Result<(Kind, PathBuf), String> {
    let kind = kind_of(data_type).ok_or_else(|| format!("未知的备份类型: {data_type}"))?;
    check_filename(filename, kind.extension())?;
    let path = bucket_dir(kind).join(filename);
    if !path.is_file() {
        return Err("备份文件不存在".into());
    }
    Ok((kind, path))
}

/// 列出某类型的备份
pub(crate) fn list(data_type: &str) -> Result<serde_json::Value, String> {
    let kind = kind_of(data_type).ok_or_else(|| format!("未知的备份类型: {data_type}"))?;
    let dir = bucket_dir(kind);
    let mut items = Vec::new();
    if let Ok(reader) = std::fs::read_dir(&dir) {
        for entry in reader.filter_map(|entry| entry.ok()) {
            let name = entry.file_name().to_string_lossy().to_string();
            let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
            items.push(serde_json::json!({
                "filename": name,
                "size": size,
                "restorable": true,
            }));
        }
    }
    // 新的在前
    items.sort_by(|a, b| {
        b["filename"]
            .as_str()
            .unwrap_or("")
            .cmp(a["filename"].as_str().unwrap_or(""))
    });
    Ok(serde_json::json!({
        "type": kind.bucket(),
        "hint": if kind == Kind::StateDb {
            "整库快照：恢复会把状态库回滚到快照时刻（会话、提醒、配额等全部在内）"
        } else {
            "状态文件副本：恢复只覆盖对应的 JSON 文件"
        },
        "backups": items,
    }))
}

/// 备份总览（管理页首屏）
pub(crate) fn list_all_types() -> serde_json::Value {
    let kinds = [("archive", Kind::Json), (STATE_DB, Kind::StateDb)];
    let mut counts = serde_json::Map::new();
    for (label, kind) in kinds {
        let dir = bucket_dir(kind);
        let count = std::fs::read_dir(&dir)
            .map(|reader| reader.filter_map(|entry| entry.ok()).count())
            .unwrap_or(0);
        counts.insert(label.to_string(), serde_json::json!(count));
    }
    serde_json::json!({
        "types": ["archive", STATE_DB],
        "counts": counts,
    })
}

/// 删除一份备份
pub(crate) fn remove(data_type: &str, filename: &str) -> Result<(), String> {
    let (_, path) = resolve(data_type, filename)?;
    std::fs::remove_file(&path).map_err(|error| format!("删除失败: {error}"))?;
    info!(data_type, filename, "backup: deleted");
    Ok(())
}

/// 恢复
///
/// 恢复之前先给"现在的状态"留一份，否则恢复错了就没有回头路。
pub(crate) fn restore(data_type: &str, filename: &str) -> Result<(), String> {
    let (kind, backup_path) = resolve(data_type, filename)?;
    match kind {
        Kind::Json => {
            before_modify("archive");
            std::fs::copy(&backup_path, json_source())
                .map_err(|error| format!("恢复失败: {error}"))?;
        }
        Kind::StateDb => {
            before_modify(STATE_DB);
            crate::db::db()
                .restore_from_snapshot(&backup_path)
                .map_err(|error| format!("整库恢复失败: {error}"))?;
        }
    }
    info!(data_type, filename, "backup: restored");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_path_segments_and_foreign_suffixes() {
        for bad in [
            "../../config.yaml",
            "..\\..\\config.yaml",
            "/etc/passwd",
            "",
            "a b.json",
            "x.json.exe",
        ] {
            assert!(
                check_filename(bad, "json").is_err(),
                "应拒绝非法备份文件名: {bad}"
            );
        }
        // 后缀必须与该类型的真实产物一致
        assert!(check_filename("archive_20872.json", "db").is_err());
        assert!(check_filename("archive_20261211_093000.json", "json").is_ok());
        assert!(check_filename("state_db_20261211_093000.db", "db").is_ok());
    }

    #[test]
    fn unknown_types_are_rejected_before_touching_disk() {
        // 类型白名单与文件名校验都发生在 path 拼装之前，
        // 因此这些断言不需要初始化数据目录。
        assert!(resolve("memory", "x.json").is_err());
        assert!(resolve("archive", "../x.json").is_err());
        assert!(resolve("emotion", "old.json").is_err());
    }

    #[test]
    fn the_three_state_db_domains_share_one_bucket() {
        for data_type in ["emotion", "blocklist", "working_memory", STATE_DB] {
            assert_eq!(kind_of(data_type), Some(Kind::StateDb), "{data_type}");
        }
        assert_eq!(kind_of("archive"), Some(Kind::Json));
        assert_eq!(kind_of("conversations"), None);
    }

    #[test]
    fn timestamps_sort_in_time_order() {
        let earlier = stamp(1_766_000_000);
        let later = stamp(1_766_000_060);
        assert_eq!(earlier.len(), later.len());
        assert!(earlier < later, "{earlier} 应排在 {later} 之前");
    }
}
