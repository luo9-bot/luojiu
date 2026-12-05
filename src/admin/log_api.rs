//! 管理台运行日志：把按天滚动的 `ai_chat.log*` 读成结构化行
//!
//! 从 `handlers.rs` 独立成模块（2026-12-05）：这里只做"读文件 → 解析 → 截断"，
//! 不依赖任何运行时状态，也不向主循环借线程。
//!
//! 三条边界：
//! - **只读日志目录里的 `ai_chat.log*`**：文件名白名单，拒绝路径分隔符；
//! - **只读文件尾部**（`MAX_TAIL_BYTES`）：整天日志可能有几十 MB，不整读；
//! - **admin 线程内完成**：`plugin_main` 的 1ms 循环只跑消息与批次，不碰这里。
//!
//! 行尾：LF（与本仓库 `src/` 一致）。

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use tiny_http::{Method, Response};

use super::{err, ok};

/// 滚动文件前缀（`rolling::daily(&dir, "ai_chat.log")`）
const LOG_PREFIX: &str = "ai_chat.log";
/// 单次最多读入的文件尾部字节数
const MAX_TAIL_BYTES: u64 = 512 * 1024;
/// 默认返回条目数
const DEFAULT_LINES: usize = 400;
/// 单次返回条目数上限
const MAX_LINES: usize = 2000;
/// 最多列出多少个历史文件
const MAX_FILES: usize = 14;
/// 日志级别（由低到高）；解析与前端筛选共用这一份顺序
const LEVELS: [&str; 5] = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];
/// crate 根 target（tracing 对 lib 根的 target 就是包名）
const CRATE_ROOT: &str = "plugin_ai_chat";

/// 一条解析后的日志
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    ts: String,
    level: String,
    target: Option<String>,
    message: String,
}

/// 日志目录里的一个滚动文件
#[derive(Debug, Clone)]
struct LogFile {
    name: String,
    size: u64,
    modified: u64,
}

// ── 入口 ───────────────────────────────────────────────────────

/// `GET /api/logs`：列表 + 最新（或指定）文件的尾部条目
pub(crate) fn handle_logs(method: &Method, url: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    if *method != Method::Get {
        return err(405, "method not allowed");
    }

    let params = parse_query(url);
    let dir = crate::config::logs_dir();
    let files = list_files(&dir);
    let requested = params.get("file").map(String::as_str);
    let path = match resolve_file(&dir, requested, &files) {
        Ok(path) => path,
        Err(message) => return err(400, &message),
    };
    let file_name = path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());

    let (entries, truncated) = match path {
        Some(path) => {
            let lines = params
                .get("lines")
                .and_then(|raw| raw.parse::<usize>().ok())
                .unwrap_or(DEFAULT_LINES)
                .clamp(1, MAX_LINES);
            match read_tail(&path, MAX_TAIL_BYTES) {
                Ok((text, truncated)) => {
                    let mut entries = parse_entries(&text);
                    if entries.len() > lines {
                        entries.drain(0..entries.len() - lines);
                    }
                    entries.reverse();
                    (entries, truncated)
                }
                Err(error) => return err(500, &format!("读取日志失败: {error}")),
            }
        }
        None => (Vec::new(), false),
    };

    let cfg = &crate::config::get().log;
    ok(serde_json::json!({
        "enabled": cfg.enabled,
        "level": cfg.level,
        "dir": dir.to_string_lossy(),
        "files": files.iter().map(|f| serde_json::json!({
            "name": f.name,
            "size": f.size,
            "modified": f.modified,
        })).collect::<Vec<_>>(),
        "file": file_name,
        "truncated": truncated,
        "entries": entries.iter().map(|e| serde_json::json!({
            "ts": e.ts,
            "level": e.level,
            "target": e.target,
            "message": e.message,
        })).collect::<Vec<_>>(),
    }))
}

// ── 文件选择 ───────────────────────────────────────────────────

/// 日志文件名白名单：只允许本插件滚动文件可能出现的字符
///
/// 拒绝的正是路径穿越：`../config.yaml`NaN`config.yaml` 不以前缀开头。
fn is_log_file_name(name: &str) -> bool {
    name.starts_with(LOG_PREFIX)
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 列出日志文件（修改时间倒序，最多 `MAX_FILES` 个）
fn list_files(dir: &Path) -> Vec<LogFile> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<LogFile> = read_dir
        .flatten()
        .filter_map(|item| {
            let name = item.file_name().to_string_lossy().into_owned();
            if !is_log_file_name(&name) {
                return None;
            }
            let meta = item.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            Some(LogFile {
                name,
                size: meta.len(),
                modified,
            })
        })
        .collect();
    files.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.name.cmp(&a.name))
    });
    files.truncate(MAX_FILES);
    files
}

/// 选定要读的文件：显式指定必须过白名单且真实存在，否则取最新
fn resolve_file(
    dir: &Path,
    requested: Option<&str>,
    files: &[LogFile],
) -> Result<Option<PathBuf>, String> {
    if let Some(name) = requested.filter(|name| !name.is_empty()) {
        if !is_log_file_name(name) {
            return Err("非法日志文件名".into());
        }
        let path = dir.join(name);
        if !path.is_file() {
            return Err("日志文件不存在".into());
        }
        return Ok(Some(path));
    }
    Ok(files.first().map(|f| dir.join(&f.name)))
}

/// 读文件尾部；从中间开始读时丢掉第一条不完整的行
fn read_tail(path: &Path, max_bytes: u64) -> std::io::Result<(String, bool)> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if start == 0 {
        return Ok((text, false));
    }
    // 起点落在某一行中间：这一行的前半截不可见，整行丢弃
    let text = match text.find('\n') {
        Some(index) => text[index + 1..].to_string(),
        None => String::new(),
    };
    Ok((text, true))
}

// ── 行解析 ─────────────────────────────────────────────────────

/// 解析 raw 文本为条目；不匹配头部的行按"上一条的续行"处理
fn parse_entries(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for line in text.lines() {
        match parse_header(line) {
            Some((ts, level, rest)) => {
                let (target, message) = split_target(&rest);
                entries.push(Entry {
                    ts,
                    level,
                    target,
                    message,
                });
            }
            None => {
                if let Some(last) = entries.last_mut() {
                    last.message.push('\n');
                    last.message.push_str(line);
                }
            }
        }
    }
    entries
}

/// `[2026-12-05 14:30:45]  WARN 余下内容` → (时间, 级别, 余下内容)
fn parse_header(line: &str) -> Option<(String, String, String)> {
    let rest = line.strip_prefix('[')?;
    let (ts, rest) = rest.split_once(']')?;
    // 固定宽度：YYYY-MM-DD HH:MM:SS
    if ts.len() != 19 {
        return None;
    }
    let rest = rest.trim_start();
    let (level, rest) = rest.split_once(char::is_whitespace)?;
    if !LEVELS.contains(&level) {
        return None;
    }
    Some((
        ts.to_string(),
        level.to_string(),
        rest.trim_start().to_string(),
    ))
}

/// 拆出 tracing target
///
/// 新格式 `WARN plugin_ai_chat::admin::mod: 消息`；历史格式没有 target，
/// 消息里自己也常写 `admin: ...`。判据是"像模块路径"：`::` 连接的小写
/// 标识符，或恰好是 crate 根——中文消息里的 `admin:` 不会被误判。
fn split_target(rest: &str) -> (Option<String>, String) {
    let Some((head, tail)) = rest.split_once(": ") else {
        return (None, rest.to_string());
    };
    if is_module_path(head) {
        (Some(head.to_string()), tail.to_string())
    } else {
        (None, rest.to_string())
    }
}

fn is_module_path(candidate: &str) -> bool {
    if candidate.is_empty() || candidate.len() > 96 {
        return false;
    }
    let mut segments = 0usize;
    for segment in candidate.split("::") {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !(first.is_ascii_lowercase() || first == '_') {
            return false;
        }
        if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
            return false;
        }
        segments += 1;
    }
    segments > 1 || candidate == CRATE_ROOT
}

// ── 查询串 ─────────────────────────────────────────────────────

/// `/api/logs?file=...&lines=...` → 参数表（值不在这里再做解码：
/// 文件名是白名单字符集，行数是数字）
fn parse_query(url: &str) -> HashMap<String, String> {
    let Some((_, query)) = url.split_once('?') else {
        return HashMap::new();
    };
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

// ── 测试 ───────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_line_with_target() {
        let entries = parse_entries(
            "[2026-12-05 14:30:45]  WARN plugin_ai_chat::admin::mod: admin: 跳过非法响应头",
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, "WARN");
        assert_eq!(
            entries[0].target.as_deref(),
            Some("plugin_ai_chat::admin::mod")
        );
        assert_eq!(entries[0].message, "admin: 跳过非法响应头");
    }

    #[test]
    fn parses_legacy_line_without_target() {
        let entries = parse_entries("[2026-12-05 14:30:45]  INFO plugin: 启动完成");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].target, None);
        assert_eq!(entries[0].message, "plugin: 启动完成");
    }

    #[test]
    fn split_target_keeps_chinese_colon_free_prefix() {
        let (target, message) = split_target("memory: 向量写入失败");
        assert_eq!(target, None);
        assert_eq!(message, "memory: 向量写入失败");
    }

    #[test]
    fn joins_continuation_lines() {
        let entries = parse_entries(
            "[2026-12-05 14:30:45] ERROR plugin_ai_chat: 写盘失败\n  caused by: 磁盘只读",
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].target.as_deref(), Some("plugin_ai_chat"));
        assert_eq!(entries[0].message, "写盘失败\n  caused by: 磁盘只读");
    }

    #[test]
    fn ignores_text_that_is_not_a_log_line() {
        assert!(parse_entries("luo9 plugin stdout\nmore output").is_empty());
        assert!(parse_entries("[short] INFO x").is_empty());
        assert!(parse_entries("[2026-12-05 14:30:45]  VERBOSE x").is_empty());
    }

    #[test]
    fn file_name_whitelist_blocks_traversal() {
        assert!(!is_log_file_name("../config.yaml"));
        assert!(!is_log_file_name("ai_chat.log/../config.yaml"));
        assert!(!is_log_file_name("config.yaml"));
        assert!(is_log_file_name("ai_chat.log.2026-12-05"));
        assert!(is_log_file_name("ai_chat.log"));
    }

    #[test]
    fn tail_read_drops_partial_first_line() {
        let path = std::env::temp_dir().join(format!(
            "plugin_ai_chat_log_tail_{}_{}.log",
            std::process::id(),
            crate::util::now_millis()
        ));
        let first = "x".repeat(200);
        let second = "[2026-12-05 14:30:45]  INFO plugin_ai_chat: hello";
        fs::write(&path, format!("{first}\n{second}\n")).unwrap();
        let (text, truncated) = read_tail(&path, 100).unwrap();
        fs::remove_file(&path).ok();
        assert!(truncated);
        assert_eq!(text, format!("{second}\n"));
    }

    #[test]
    fn query_parsing_takes_named_params() {
        let params = parse_query("/api/logs?file=ai_chat.log.2026-12-05&lines=50");
        assert_eq!(
            params.get("file").map(String::as_str),
            Some("ai_chat.log.2026-12-05")
        );
        assert_eq!(params.get("lines").map(String::as_str), Some("50"));
        assert!(parse_query("/api/logs").is_empty());
    }
}
