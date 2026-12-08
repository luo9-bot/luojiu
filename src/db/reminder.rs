//! 提醒：用户委托的一次性到点投递（表级实现）
//!
//! 从 `db/mod.rs` 拆出（2026-12-08）：只碰 `reminder` 表，与激活状态/工作记忆/
//! 配额没有共享 SQL。子模块直接使用父模块的 `Db::with_conn`。
//!
//! 读侧只有两种问法：**这个会话还没到点的**（`我的提醒`、上限判定）和
//! **全库已经到点的**（维护线程投递）。到点后用 `finish_reminder` 打时间戳，
//! 不立即删除——保留一小段历史才能回答"昨天那条到底发了没有"。
//!
//! 行尾：LF。

use super::{Db, DbError, Scope};

/// 一条提醒
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReminderRow {
    pub id: i64,
    pub scope: String,
    pub target: u64,
    pub created_by: u64,
    pub content: String,
    pub due_at: u64,
    pub created_at: u64,
    pub fired_at: u64,
    /// 重复规则（七段 cron）；空 = 一次性，到 due_at 发一次就结束
    pub repeat_cron: String,
}

/// 各查询共用的列顺序；`read_row` 必须与它一致
const COLUMNS: &str =
    "id, scope, target, created_by, content, due_at, created_at, fired_at, repeat_cron";

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReminderRow> {
    Ok(ReminderRow {
        id: row.get(0)?,
        scope: row.get(1)?,
        target: row.get(2)?,
        created_by: row.get(3)?,
        content: row.get(4)?,
        due_at: row.get(5)?,
        created_at: row.get(6)?,
        fired_at: row.get(7)?,
        repeat_cron: row.get(8)?,
    })
}

/// 模糊匹配的查询参数：空查询用空串（SQL 里 `?1 = ''` 短路），否则包成 `%q%`
fn like_pattern(query: &str) -> String {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("%{trimmed}%")
    }
}

impl Db {
    /// 记下一条提醒，返回新 id
    pub(crate) fn add_reminder(
        &self,
        scope: Scope,
        target: u64,
        created_by: u64,
        content: &str,
        due_at: u64,
        repeat_cron: &str,
    ) -> Result<i64, DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO reminder
                 (scope, target, created_by, content, due_at, created_at, repeat_cron)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    scope.as_str(),
                    target,
                    created_by,
                    content,
                    due_at,
                    crate::util::now_secs(),
                    repeat_cron
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
    }

    /// 某个会话还没到点的提醒（按到点时间升序）
    pub(crate) fn pending_reminders(
        &self,
        scope: Scope,
        target: u64,
    ) -> Result<Vec<ReminderRow>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM reminder
                 WHERE scope = ?1 AND target = ?2 AND fired_at = 0
                 ORDER BY due_at, id"
            ))?;
            let rows = statement.query_map(rusqlite::params![scope.as_str(), target], read_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 全库还没到点的提醒（管理台台账，最早到点的在前）
    pub(crate) fn all_pending_reminders(&self, limit: usize) -> Result<Vec<ReminderRow>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM reminder
                 WHERE fired_at = 0
                 ORDER BY due_at, id
                 LIMIT ?1"
            ))?;
            let rows = statement.query_map(rusqlite::params![limit as i64], read_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 分页读待发提醒；`query` 非空时按内容或号码过滤
    ///
    /// 管理台一页一页看，不能把整表拉进内存：提醒会随重复规则长期累积。
    pub(crate) fn pending_reminders_page(
        &self,
        offset: usize,
        limit: usize,
        query: &str,
    ) -> Result<Vec<ReminderRow>, DbError> {
        let pattern = like_pattern(query);
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM reminder
                 WHERE fired_at = 0
                   AND (?1 = '' OR content LIKE ?1 OR CAST(target AS TEXT) LIKE ?1)
                 ORDER BY due_at, id
                 LIMIT ?2 OFFSET ?3"
            ))?;
            let rows = statement.query_map(
                rusqlite::params![pattern, limit as i64, offset as i64],
                read_row,
            )?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 待发提醒总数（分页用）
    pub(crate) fn pending_reminders_count(&self, query: &str) -> Result<usize, DbError> {
        let pattern = like_pattern(query);
        self.with_conn(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM reminder
                 WHERE fired_at = 0
                   AND (?1 = '' OR content LIKE ?1 OR CAST(target AS TEXT) LIKE ?1)",
                rusqlite::params![pattern],
                |row| row.get(0),
            )?;
            Ok(count as usize)
        })
    }

    /// 分页读已投递的提醒（最新在前）
    pub(crate) fn fired_reminders_page(
        &self,
        offset: usize,
        limit: usize,
        query: &str,
    ) -> Result<Vec<ReminderRow>, DbError> {
        let pattern = like_pattern(query);
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM reminder
                 WHERE fired_at > 0
                   AND (?1 = '' OR content LIKE ?1 OR CAST(target AS TEXT) LIKE ?1)
                 ORDER BY fired_at DESC, id DESC
                 LIMIT ?2 OFFSET ?3"
            ))?;
            let rows = statement.query_map(
                rusqlite::params![pattern, limit as i64, offset as i64],
                read_row,
            )?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 已投递总数（分页用）
    pub(crate) fn fired_reminders_count(&self, query: &str) -> Result<usize, DbError> {
        let pattern = like_pattern(query);
        self.with_conn(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM reminder
                 WHERE fired_at > 0
                   AND (?1 = '' OR content LIKE ?1 OR CAST(target AS TEXT) LIKE ?1)",
                rusqlite::params![pattern],
                |row| row.get(0),
            )?;
            Ok(count as usize)
        })
    }

    /// 已经到点、还没投递的提醒（维护线程的唯一入口）
    pub(crate) fn due_reminders(&self, now: u64) -> Result<Vec<ReminderRow>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM reminder
                 WHERE fired_at = 0 AND due_at <= ?1
                 ORDER BY due_at, id"
            ))?;
            let rows = statement.query_map(rusqlite::params![now], read_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 标记一条提醒已处理（发送或跳过都算处理完）
    pub(crate) fn finish_reminder(&self, id: i64, now: u64) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE reminder SET fired_at = ?1 WHERE id = ?2 AND fired_at = 0",
                rusqlite::params![now, id],
            )?;
            Ok(changed > 0)
        })
    }

    /// 重复提醒触发后推进到下一次（不结束这一条）
    pub(crate) fn reschedule_reminder(&self, id: i64, due_at: u64) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE reminder SET due_at = ?1 WHERE id = ?2 AND fired_at = 0",
                rusqlite::params![due_at, id],
            )?;
            Ok(changed > 0)
        })
    }

    /// 按 id 取消一条未到点的提醒（管理面按 id 精确操作）
    pub(crate) fn cancel_reminder(&self, id: i64) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "DELETE FROM reminder WHERE id = ?1 AND fired_at = 0",
                rusqlite::params![id],
            )?;
            Ok(changed > 0)
        })
    }

    /// 取消全部未到点的提醒（管理台"清空"）；返回条数
    pub(crate) fn cancel_all_pending(&self) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute("DELETE FROM reminder WHERE fired_at = 0", [])?;
            Ok(changed)
        })
    }

    /// 某个会话在 `since` 之后新建了几条（日上限用；按东八区零点算）
    pub(crate) fn reminders_created_since(
        &self,
        scope: Scope,
        target: u64,
        since: u64,
    ) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM reminder
                 WHERE scope = ?1 AND target = ?2 AND created_at >= ?3",
                rusqlite::params![scope.as_str(), target, since],
                |row| row.get(0),
            )?;
            Ok(count as usize)
        })
    }

    /// 取消某个会话所有未到点的提醒；返回条数
    pub(crate) fn clear_reminders(&self, scope: Scope, target: u64) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "DELETE FROM reminder WHERE scope = ?1 AND target = ?2 AND fired_at = 0",
                rusqlite::params![scope.as_str(), target],
            )?;
            Ok(changed)
        })
    }

}

/// 老库补列：`CREATE TABLE IF NOT EXISTS` 不会给已存在的表加列
///
/// 忽略错误是有意的（列已存在时 ALTER 会失败），与 `mind/archive` 同一做法：
/// 这里只需要"尽力补齐"，失败不会让状态库不可用。
pub(super) fn migrate(conn: &rusqlite::Connection) {
    let _ = conn.execute_batch("ALTER TABLE reminder ADD COLUMN repeat_cron TEXT NOT NULL DEFAULT ''");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Db {
        Db::open_in_memory().expect("内存状态库必须能打开")
    }

    #[test]
    fn add_list_and_clear_are_scoped() {
        let db = memory_db();
        let now = 1_000_000;
        db.add_reminder(Scope::Private, 7, 7, "喝水", now + 60, "")
            .expect("写入");
        db.add_reminder(Scope::Group, 7, 9, "开会", now + 120, "")
            .expect("写入");

        // 同一个数字在私聊与群聊里是两个会话：互相不可见
        assert_eq!(db.pending_reminders(Scope::Private, 7).expect("读").len(), 1);
        assert_eq!(db.pending_reminders(Scope::Group, 7).expect("读").len(), 1);
        assert_eq!(db.pending_reminders(Scope::Private, 8).expect("读").len(), 0);

        assert_eq!(db.clear_reminders(Scope::Private, 7).expect("清空"), 1);
        assert_eq!(db.pending_reminders(Scope::Private, 7).expect("读").len(), 0);
        // 另一侧不受影响
        assert_eq!(db.pending_reminders(Scope::Group, 7).expect("读").len(), 1);
    }

    #[test]
    fn due_only_returns_reached_and_finish_is_idempotent() {
        let db = memory_db();
        let now = 1_000_000;
        let early = db
            .add_reminder(Scope::Private, 1, 1, "早", now - 10, "")
            .expect("写入");
        db.add_reminder(Scope::Private, 1, 1, "晚", now + 600, "")
            .expect("写入");

        let due = db.due_reminders(now).expect("读");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, early);
        assert_eq!(due[0].content, "早");

        assert!(db.finish_reminder(early, now).expect("标记"));
        // 第二次标记不算"有变化"，避免重复投递时把它当成新事件
        assert!(!db.finish_reminder(early, now).expect("重复标记"));
        assert_eq!(db.due_reminders(now).expect("读").len(), 0);
        assert_eq!(db.fired_reminders_page(0, 10, "").expect("读").len(), 1);
    }

    #[test]
    fn pagination_splits_and_filters() {
        let db = memory_db();
        let now = 1_000_000;
        for i in 0..5 {
            db.add_reminder(
                Scope::Private,
                9,
                9,
                &format!("事项{i}"),
                now + 100 + i * 60,
                "",
            )
            .expect("写入");
        }
        // 第 2 页（每页 2 条）：按到点时间升序，拿到第 3、4 条
        let page = db.pending_reminders_page(2, 2, "").expect("分页");
        let texts: Vec<&str> = page.iter().map(|row| row.content.as_str()).collect();
        assert_eq!(texts, vec!["事项2", "事项3"]);
        assert_eq!(db.pending_reminders_count("").expect("计数"), 5);

        // 过滤：内容命中 1 条，计数与分页共用同一条件
        assert_eq!(db.pending_reminders_count("事项3").expect("计数"), 1);
        assert_eq!(db.pending_reminders_page(0, 10, "事项3").expect("分页").len(), 1);
        assert_eq!(db.pending_reminders_page(0, 10, "不存在").expect("分页").len(), 0);
    }

    /// 重启后提醒仍然在：状态库是唯一权威，扫描按 due_at 捡回来
    #[test]
    fn reminders_survive_a_reopen() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "plugin_ai_chat_reminder_{}_{nanos}.db",
            std::process::id()
        ));
        let due = crate::util::now_secs() + 3_600;
        {
            let db = Db::open(&path).expect("打开");
            db.add_reminder(Scope::Private, 42, 42, "吃药", due, "")
                .expect("写入");
        }
        // 模拟重启：换一个连接重新打开同一个文件
        let db = Db::open(&path).expect("重开");
        let rows = db.pending_reminders(Scope::Private, 42).expect("读");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "吃药");
        // 重启后的第一次到点扫描能捡到它（这正是补发停运期间提醒的路径）
        assert_eq!(db.due_reminders(due + 1).expect("扫描").len(), 1);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn pending_list_is_ordered_by_due_time() {
        let db = memory_db();
        let now = 1_000_000;
        db.add_reminder(Scope::Private, 3, 3, "第二", now + 200, "")
            .expect("写入");
        db.add_reminder(Scope::Private, 3, 3, "第一", now + 100, "")
            .expect("写入");

        let rows = db.pending_reminders(Scope::Private, 3).expect("读");
        let titles: Vec<&str> = rows.iter().map(|row| row.content.as_str()).collect();
        assert_eq!(titles, vec!["第一", "第二"]);
    }
}
