//! 全量清理旧数据：把数据目录里除配置、人设（及可选表情包）外的旧数据移到 `old/` 归档
//!
//! 不在管理后台请求里直接搬：运行中的状态库、归档 SQLite 与日志句柄会占住文件，进程内还有
//! 内存缓存。页面只登记待执行标记，插件下次启动时在配置/日志/数据库打开前由 [`apply_pending`] 执行。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 必须保留的配置文件名
pub(crate) const CONFIG_FILE: &str = "config.yaml";
/// 必须保留的人设与提示词目录
pub(crate) const PROMPTS_DIR: &str = "prompts";
/// 旧数据归档根目录
pub(crate) const OLD_DIR: &str = "old";
/// 待执行清理标记
pub(crate) const PENDING_FILE: &str = ".wipe-pending.json";
/// 归档内的操作记录文件名
pub(crate) const MANIFEST_FILE: &str = "操作记录.json";
/// 操作名：同时写进归档目录名与操作记录
pub(crate) const OPERATION: &str = "全量清理";
/// 表情包相关的数据目录顶层条目
pub(crate) const STICKER_ENTRIES: [&str; 3] = ["stickers.json", "sticker", "ne_sticker"];

fn default_keep_stickers() -> bool {
    true
}

/// 待执行清理标记内容
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PendingWipe {
    #[serde(default = "default_keep_stickers")]
    pub keep_stickers: bool,
    #[serde(default)]
    pub requested_at: u64,
}

/// 一次清理的归档记录
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct ArchiveRecord {
    pub name: String,
    pub operation: String,
    pub created_at: u64,
    pub keep_stickers: bool,
    #[serde(default)]
    pub kept: Vec<String>,
    #[serde(default)]
    pub moved: Vec<String>,
    #[serde(default)]
    pub failed: Vec<String>,
}

/// 待执行标记路径
pub(crate) fn pending_path(data: &Path) -> PathBuf {
    data.join(PENDING_FILE)
}

/// 登记一次待执行的清理；重复登记覆盖为最新选择
pub(crate) fn request_pending(data: &Path, keep_stickers: bool, now: u64) -> Result<PendingWipe, String> {
    fs::create_dir_all(data).map_err(|error| format!("创建数据目录失败: {error}"))?;
    let pending = PendingWipe { keep_stickers, requested_at: now };
    let json = serde_json::to_string_pretty(&pending)
        .map_err(|error| format!("序列化清理标记失败: {error}"))?;
    crate::util::atomic_write(pending_path(data), json)
        .map_err(|error| format!("写入清理标记失败: {error}"))?;
    Ok(pending)
}

/// 读取待执行标记；没有或损坏时返回 `None`（损坏的标记由 [`apply_pending`] 报错）
pub(crate) fn pending(data: &Path) -> Option<PendingWipe> {
    let content = fs::read_to_string(pending_path(data)).ok()?;
    serde_json::from_str(&content).ok()
}

/// 取消尚未执行的清理安排
pub(crate) fn cancel_pending(data: &Path) -> Result<bool, String> {
    match fs::remove_file(pending_path(data)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("取消清理安排失败: {error}")),
    }
}

/// 启动时执行待清理标记：返回归档记录；没有标记返回 `Ok(None)`
pub(crate) fn apply_pending(data: &Path, now: u64) -> Result<Option<ArchiveRecord>, String> {
    let marker = pending_path(data);
    let content = match fs::read_to_string(&marker) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取清理标记失败: {error}")),
    };
    let pending: PendingWipe = serde_json::from_str(&content)
        .map_err(|error| format!("清理标记解析失败: {error}"))?;
    let record = wipe_data_dir(data, &pending, now)?;
    if !record.failed.is_empty() {
        return Err(format!(
            "旧数据未全部移入归档，已保留标记待下次启动重试：{}",
            record.failed.join("；")
        ));
    }
    if let Err(error) = fs::remove_file(&marker)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("旧数据已归档，但删除清理标记失败: {error}"));
    }
    Ok(Some(record))
}

/// 把数据目录下的旧数据移到新的 `old/` 归档目录
fn wipe_data_dir(data: &Path, pending: &PendingWipe, now: u64) -> Result<ArchiveRecord, String> {
    let old_root = data.join(OLD_DIR);
    fs::create_dir_all(&old_root).map_err(|error| format!("创建 old 目录失败: {error}"))?;
    let (name, dest) = unique_destination(&old_root, &archive_label(now))?;
    fs::create_dir(&dest).map_err(|error| format!("创建归档目录失败: {error}"))?;
    let mut entries: Vec<_> = fs::read_dir(data)
        .map_err(|error| format!("读取数据目录失败: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取数据目录条目失败: {error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut kept = vec![CONFIG_FILE.to_string(), format!("{PROMPTS_DIR}/")];
    if pending.keep_stickers {
        kept.extend(STICKER_ENTRIES.iter().map(|name| (*name).to_string()));
    }
    let mut moved = Vec::new();
    let mut failed = Vec::new();
    for entry in entries {
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str() else {
            failed.push(format!("{}: 文件名不是合法 UTF-8", os_name.to_string_lossy()));
            continue;
        };
        if is_kept(name, pending.keep_stickers) {
            continue;
        }
        match fs::rename(entry.path(), dest.join(name)) {
            Ok(()) => moved.push(name.to_string()),
            Err(error) => failed.push(format!("{name}: {error}")),
        }
    }
    let record = ArchiveRecord {
        name,
        operation: OPERATION.to_string(),
        created_at: now,
        keep_stickers: pending.keep_stickers,
        kept,
        moved,
        failed,
    };
    let manifest = serde_json::to_string_pretty(&record)
        .map_err(|error| format!("序列化操作记录失败: {error}"))?;
    crate::util::atomic_write(dest.join(MANIFEST_FILE), manifest)
        .map_err(|error| format!("写入操作记录失败: {error}"))?;
    Ok(record)
}

fn is_kept(name: &str, keep_stickers: bool) -> bool {
    name == CONFIG_FILE
        || name == PROMPTS_DIR
        || name == OLD_DIR
        || name == PENDING_FILE
        || (keep_stickers && STICKER_ENTRIES.contains(&name))
}

/// 归档目录名：`YYYY-MM-DD_HHMMSS_全量清理`（东八区时间）
fn archive_label(now: u64) -> String {
    let (year, month, day) = crate::util::ts_to_ymd_cst(now);
    let secs = crate::util::secs_of_day_cst(now);
    format!(
        "{year:04}-{month:02}-{day:02}_{:02}{:02}{:02}_{OPERATION}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

fn unique_destination(old_root: &Path, base: &str) -> Result<(String, PathBuf), String> {
    for index in 0..1000 {
        let name = if index == 0 { base.to_string() } else { format!("{base}_{}", index + 1) };
        let candidate = old_root.join(&name);
        if !candidate.exists() {
            return Ok((name, candidate));
        }
    }
    Err("同一秒内归档目录过多，无法生成唯一目录名".to_string())
}

/// 管理页总览：待执行状态与保留项
pub(crate) fn overview(data: &Path) -> serde_json::Value {
    let pending = pending(data).map(|pending| {
        serde_json::json!({"keep_stickers": pending.keep_stickers, "requested_at": pending.requested_at})
    });
    serde_json::json!({
        "data_dir": data.display().to_string(),
        "pending": pending,
        "preserved": [CONFIG_FILE, format!("{PROMPTS_DIR}/")],
        "sticker_entries": STICKER_ENTRIES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ai_chat_data_wipe_{tag}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, relative: &str, content: &str) {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn seed(dir: &Path) {
        for (path, content) in [
            ("config.yaml", "model: x"),
            ("prompts/default.txt", "人设"),
            ("stickers.json", "{}"),
            ("sticker/a.png", "a"),
            ("ne_sticker/b.png", "b"),
            ("state.db", "db"),
            ("state.db-wal", "wal"),
            ("memory/store.json", "{}"),
            ("mind/stream/x.json", "{}"),
            ("logs/ai_chat.log.2026-12-27", "log"),
            ("old/old_entry.txt", "old"),
        ] {
            write(dir, path, content);
        }
    }

    #[test]
    fn keeps_config_prompts_and_stickers_by_default() {
        let dir = temp_dir("default");
        seed(&dir);
        let now = 1_700_000_000;
        request_pending(&dir, true, now).unwrap();
        let record = apply_pending(&dir, now).unwrap().unwrap();
        assert!(record.moved.contains(&"state.db".to_string()));
        assert!(record.moved.contains(&"logs".to_string()));
        assert!(record.failed.is_empty());
        assert!(dir.join("config.yaml").is_file());
        assert!(dir.join("prompts/default.txt").is_file());
        assert!(dir.join("stickers.json").is_file());
        assert!(dir.join("ne_sticker/b.png").is_file());
        assert!(!dir.join("state.db").exists());
        assert!(dir.join("old/old_entry.txt").is_file());
        let archive = dir.join(OLD_DIR).join(&record.name);
        assert!(archive.join("state.db").is_file());
        assert!(archive.join("logs/ai_chat.log.2026-12-27").is_file());
        assert!(archive.join(MANIFEST_FILE).is_file());
        assert!(!pending_path(&dir).exists());
        assert!(record.name.ends_with("_全量清理"));
    }

    #[test]
    fn moving_stickers_and_same_second_archives_are_unique() {
        let dir = temp_dir("nostickers");
        seed(&dir);
        let now = 1_700_000_000;
        request_pending(&dir, false, now).unwrap();
        let first = apply_pending(&dir, now).unwrap().unwrap();
        assert!(dir.join("config.yaml").is_file());
        assert!(!dir.join("stickers.json").exists());
        let archive = dir.join(OLD_DIR).join(&first.name);
        assert!(archive.join("stickers.json").is_file());
        assert!(archive.join("sticker/a.png").is_file());
        write(&dir, "learner.json", "{}");
        request_pending(&dir, true, now).unwrap();
        let second = apply_pending(&dir, now).unwrap().unwrap();
        assert_ne!(first.name, second.name);
        assert!(second.name.ends_with("_2"));
        assert!(second.moved.contains(&"learner.json".to_string()));
        assert!(dir.join("old/old_entry.txt").is_file());
    }

    #[test]
    fn missing_marker_is_noop_and_bad_marker_is_reported() {
        let dir = temp_dir("marker");
        write(&dir, "config.yaml", "model: x");
        assert!(apply_pending(&dir, 100).unwrap().is_none());
        assert!(!dir.join(OLD_DIR).exists());
        request_pending(&dir, true, 100).unwrap();
        assert!(cancel_pending(&dir).unwrap());
        assert!(!cancel_pending(&dir).unwrap());
        write(&dir, PENDING_FILE, "{bad");
        assert!(apply_pending(&dir, 100).is_err());
        assert!(dir.join(PENDING_FILE).exists());
        assert!(dir.join("config.yaml").is_file());
    }
}
