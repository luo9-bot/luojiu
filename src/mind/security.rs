//! 安全审计日志：五道滤壳的全部命中、拉黑、拒收记录
//!
//! append-only jsonl（data/mind/security_log.jsonl），供 WebUI 审计（P5）。
//! 追加与逐行读取都走 [`crate::util::jsonl`]：写是"一行 + 换行"的一次 write_all，
//! 读是坏行留痕后跳过。

use std::path::PathBuf;

use crate::config;
use crate::util;
use tracing::warn;

/// 记录一次滤壳事件
///
/// `gate`：perception / translation / inner_dialog / consolidation / persona
/// `action`：zero_tolerance_blacklist / rejected / quarantined / warned …
pub(crate) fn log_event(user_id: u64, gate: &str, action: &str, detail: &str) {
    let entry = serde_json::json!({
        "time": util::now_secs(),
        "user_id": user_id,
        "gate": gate,
        "action": action,
        "detail": detail,
    });
    let path = log_path();
    if let Err(error) = util::append_json(&path, &entry) {
        warn!(%error, path = %path.display(), "security: 审计日志写入失败");
    }
}

/// 最近的审计事件（admin API 用，新在前）
pub(crate) fn tail(n: usize) -> Vec<serde_json::Value> {
    let events: Vec<serde_json::Value> = util::read_json_lines(&log_path(), "security");
    let start = events.len().saturating_sub(n);
    events[start..].iter().rev().cloned().collect()
}

fn log_path() -> PathBuf {
    config::data_dir().join("mind").join("security_log.jsonl")
}
