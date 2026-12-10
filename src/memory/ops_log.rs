use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use tracing::debug;

use crate::util::{self, CachedJson};

const MAX_ENTRIES: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OpsLogEntry {
    pub timestamp: u64,
    pub operation: String,
    pub user_id: u64,
    pub group_id: u64,
    pub content_preview: String,
    pub importance: String,
    pub detail: String,
}

/// 进程内缓存 + 落盘（首次访问惰性读盘，不需要显式 init）
static OPS_LOG: CachedJson<VecDeque<OpsLogEntry>> = CachedJson::new(log_path, "memory_ops_log");

fn log_path() -> PathBuf {
    crate::config::data_dir().join("memory_ops_log.json")
}

/// 记录一条内存操作日志
pub(crate) fn record(
    operation: &str,
    user_id: u64,
    group_id: u64,
    content: &str,
    importance: &str,
    detail: &str,
) {
    let preview: String = content.chars().take(80).collect();
    let entry = OpsLogEntry {
        timestamp: crate::util::now_secs(),
        operation: operation.to_string(),
        user_id,
        group_id,
        content_preview: preview,
        importance: importance.to_string(),
        detail: detail.to_string(),
    };

    // 只改内存；超出上限时移除最旧的
    let snapshot = OPS_LOG.with_mut(|log| {
        log.push_back(entry);
        while log.len() > MAX_ENTRIES {
            log.pop_front();
        }
        log.clone()
    });
    // 异步持久化（不阻塞调用方）
    crate::logging::spawn(move || {
        util::save_at(&log_path(), "memory_ops_log", &snapshot);
    });
    debug!(operation, user_id, group_id, "ops_log: recorded");
}

/// 获取最近 N 条日志
///
/// 从尾部取。早先这里读的是 `as_slices().0`——环形缓冲一旦绕回，
/// 那是**前半段**而不是全部内容，取"最近 500 条"会静默返回更旧的条目。
pub(crate) fn get_logs(limit: Option<usize>) -> Vec<OpsLogEntry> {
    let log = OPS_LOG.load();
    let n = limit.unwrap_or(500).min(log.len());
    log.iter().skip(log.len() - n).cloned().collect()
}

/// 清空日志（内存与磁盘一起）
pub(crate) fn clear() {
    OPS_LOG.store(&VecDeque::new());
}
