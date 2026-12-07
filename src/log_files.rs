//! 滚动日志的保留策略：按天滚动的文件也要有「遗忘」
//!
//! `tracing_appender` 每天新建一个 `ai_chat.log.YYYY-MM-DD`，此前从不删除：
//! 记忆有遗忘曲线、工作记忆有过期、意识流有 72 小时、影子观测有 7 天清理，
//! 只有日志目录只增不减。这一层补上那个缺口。
//!
//! 三条边界：
//! - **只碰日志目录里通过白名单的普通文件**：与 `admin::log_api` 共用
//!   `is_log_file_name`——读得到和删得掉必须是同一套语法，否则会出现
//!   「页面里看得见但永远清不掉」或「页面里看不见却被删掉」；
//! - **按最后写入时间判定过期**：文件名里的日期由 tracing 的滚动器写，
//!   那份日历不归本进程管；mtime 表达「这个文件最后一次真的有内容」，
//!   今天正在写的文件永远新鲜；
//! - **每天最多扫描一次**：`run` 在周期维护线程里被调用（默认每 60 秒），
//!   日门闩把真正的目录遍历压到一天一次，失败也不重试风暴。

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing::{debug, info};

/// 滚动文件前缀（`rolling::daily(&dir, "ai_chat.log")`）
pub(crate) const PREFIX: &str = "ai_chat.log";
/// 一天的秒数
const SECS_PER_DAY: u64 = 86_400;
/// 上次扫描的东八区日序号；同一天内重复调用直接返回
static LAST_PRUNE_DAY: AtomicU64 = AtomicU64::new(0);

/// 日志文件名白名单：只允许本插件滚动文件可能出现的字符
///
/// 拒绝的正是路径穿越：`../config.yaml` 不以前缀开头，`ai_chat.log/../x` 含 `/`。
pub(crate) fn is_log_file_name(name: &str) -> bool {
    name.starts_with(PREFIX)
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 这个文件的最后写入时间是否已经超出保留期
///
/// `retention_days == 0` 表示不自动清理：按字面把 0 天理解成保留期，
/// 会删掉所有文件——包括正在写的那个。把它定义成「关闭」，
/// 配置项才不会变成删库按钮。
pub(crate) fn is_expired(modified_secs: u64, now: u64, retention_days: u32) -> bool {
    retention_days > 0 && now.saturating_sub(modified_secs) > retention_days as u64 * SECS_PER_DAY
}

/// 一次扫描的结果（日志与测试共用）
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PruneReport {
    /// 目录里通过白名单的普通文件数
    pub(crate) scanned: usize,
    /// 实际删除的文件数
    pub(crate) removed: usize,
}

/// 删除日志目录里超过保留期的滚动文件
///
/// `now` 由调用方传入而不是在这里取时钟：这样「过期」是一条纯判定，
/// 测试可以让时间前进 30 天，而不必伪造文件的修改时间。
pub(crate) fn prune(dir: &Path, retention_days: u32, now: u64) -> PruneReport {
    let mut report = PruneReport::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return report;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_log_file_name(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        report.scanned += 1;
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        if !is_expired(modified, now, retention_days) {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => report.removed += 1,
            Err(error) => debug!(file = %name, %error, "log_prune: 删除失败"),
        }
    }
    report
}

/// 周期维护入口：每个自然日扫描一次
///
/// 调用点在 `maintenance::run_periodic_maintenance`（后台线程），
/// 不在 1ms 主循环上；这里唯一的时间成本是每天一次目录遍历。
pub(crate) fn run() {
    let retention_days = crate::config::get().log.retention_days;
    let now = crate::util::now_secs();
    let today = crate::util::day_index_cst(now);
    if LAST_PRUNE_DAY.load(Ordering::Relaxed) == today {
        return;
    }
    LAST_PRUNE_DAY.store(today, Ordering::Relaxed);

    let report = prune(&crate::config::logs_dir(), retention_days, now);
    if retention_days == 0 {
        debug!(
            scanned = report.scanned,
            "log_prune: retention_days = 0，保留全部日志"
        );
    } else if report.removed > 0 {
        info!(
            scanned = report.scanned,
            removed = report.removed,
            retention_days,
            "log_prune: 已删除过期滚动日志"
        );
    } else {
        debug!(
            scanned = report.scanned,
            retention_days,
            "log_prune: 无需清理"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_accepts_rolling_files_only() {
        assert!(is_log_file_name("ai_chat.log.2026-12-07"));
        assert!(is_log_file_name("ai_chat.log"));
        assert!(!is_log_file_name("../config.yaml"));
        assert!(!is_log_file_name("ai_chat.log/../config.yaml"));
        assert!(!is_log_file_name("notes.txt"));
    }

    #[test]
    fn expiry_is_measured_from_last_write() {
        let now = 1_800_000_000;
        let day = SECS_PER_DAY;
        assert!(!is_expired(now - 13 * day, now, 14));
        // 恰好落在保留期边界上不算过期：保留期是「至少留这么久」
        assert!(!is_expired(now - 14 * day, now, 14));
        assert!(is_expired(now - 15 * day, now, 14));
    }

    #[test]
    fn zero_retention_keeps_everything() {
        let now = 1_800_000_000;
        assert!(!is_expired(0, now, 0));
        assert!(!is_expired(now - 365 * SECS_PER_DAY, now, 0));
    }

    #[test]
    fn prune_only_removes_expired_rolling_logs() {
        let dir = std::env::temp_dir().join(format!("ai_chat_log_prune_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ai_chat.log.2026-11-01"), "old\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "keep\n").unwrap();

        // 文件刚写出来，mtime 是「现在」；把 now 推到 30 天后，它才成为过期文件
        let now = crate::util::now_secs() + 30 * SECS_PER_DAY;
        let report = prune(&dir, 14, now);
        assert_eq!(report.removed, 1);
        assert_eq!(report.scanned, 1);
        assert!(!dir.join("ai_chat.log.2026-11-01").exists());
        assert!(dir.join("notes.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_with_retention_disabled_touches_nothing() {
        let dir = std::env::temp_dir().join(format!("ai_chat_log_keep_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ai_chat.log.2026-11-01"), "old\n").unwrap();

        let report = prune(&dir, 0, crate::util::now_secs() + 365 * SECS_PER_DAY);
        assert_eq!(report.removed, 0);
        assert!(dir.join("ai_chat.log.2026-11-01").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
