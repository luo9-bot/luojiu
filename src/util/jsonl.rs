//! append-only 行文件：一份追加、一份逐行读
//!
//! 本仓有四处"往同一份文件末尾追加一行"：意识流（`mind/stream.rs`）、
//! 滤壳审计（`mind/security.rs`）、日记的按月 md（`mind/diary.rs`）、
//! 成长实验数据集（`mind/growth_lab.rs`）。四处各自 `create_dir_all` +
//! `OpenOptions::create(true).append(true)` + `write_all(行 + "\n")`，
//! 读侧又是同一种 `lines().filter(非空).filter_map(from_str)`——与 `util::json`
//! 收掉的"七份手写 JSON"是同一类重复：I/O 机制各写一遍，失败语义就各偏一点。
//!
//! 三条边界：
//! - **只追加，不覆盖**：覆盖是 [`crate::util::atomic_write`] 的事，两者不能混用；
//! - **一次 `write_all` 写完"一行 + 换行"**：进程中断最多丢最后一行，不会留下半行；
//! - **读侧坏行跳过但留痕**：append-only 文件唯一的损坏形态是写到一半断电，
//!   跳过它是为了后面的行还能读出来，而不是把整份历史丢掉。

use std::io::Write as _;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::Serialize;

/// 追加一行文本；`line` 不要自带换行，父目录不存在时自动创建
pub(crate) fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut buffer = String::with_capacity(line.len() + 1);
    buffer.push_str(line);
    buffer.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(buffer.as_bytes())
}

/// 追加一个 JSON 值（紧凑单行）；序列化失败同样返回错误，不静默丢弃
pub(crate) fn append_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let line = serde_json::to_string(value).map_err(|error| format!("序列化失败: {error}"))?;
    append_line(path, &line).map_err(|error| format!("追加失败: {error}"))
}

/// 确认目标可追加（启动时 fail fast）：建父目录并试开一次写句柄
///
/// 给需要"启动时就报错、而不是每条数据失败一次"的常驻写线程用。
pub(crate) fn ensure_appendable(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map(|_| ())
}

/// 逐行读 JSON：文件缺失按空，坏行留痕后跳过
pub(crate) fn read_json_lines<T: DeserializeOwned>(path: &Path, label: &str) -> Vec<T> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), label, "行文件读取失败，按空处理");
            return Vec::new();
        }
    };
    content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| match serde_json::from_str(line) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), label, "行文件里有损坏的行，已跳过");
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct Line {
        id: u32,
    }

    fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai_chat_jsonl_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("nested").join("lines.jsonl")
    }

    /// 追加两行再读回：父目录自动创建，行序保持
    #[test]
    fn append_creates_parent_directories_and_round_trips() {
        let path = temp_path("round_trip");
        append_json(&path, &Line { id: 1 }).expect("第一条");
        append_json(&path, &Line { id: 2 }).expect("第二条");
        assert_eq!(
            read_json_lines::<Line>(&path, "test"),
            vec![Line { id: 1 }, Line { id: 2 }]
        );
    }

    /// 坏行被跳过，前后好行仍读得出来
    #[test]
    fn corrupt_line_is_skipped_without_losing_the_rest() {
        let path = temp_path("corrupt");
        append_json(&path, &Line { id: 7 }).expect("好行");
        append_line(&path, "{ 写坏了一半").expect("坏行");
        append_json(&path, &Line { id: 8 }).expect("好行");
        assert_eq!(
            read_json_lines::<Line>(&path, "test"),
            vec![Line { id: 7 }, Line { id: 8 }]
        );
    }

    /// 文件不存在按空处理，不 panic
    #[test]
    fn missing_file_reads_as_empty() {
        assert!(read_json_lines::<Line>(&temp_path("missing"), "test").is_empty());
    }
}
