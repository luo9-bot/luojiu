//! 群聊配额：跨天重置 + 按段扣减
//!
//! 两张表：`quota_meta`（今天是哪天）与 `quota_segment`（每个群每段的已用次数）。
//! 结算纪律只有一条："读计数 → 比较 → 加一"必须在**一个事务**里，否则两个线程
//! 同时看到"还剩一个名额"就会都放行。

use rusqlite::OptionalExtension;

use super::{Db, DbError};

impl Db {
    /// 跨天重置：日期不同则清空计数，返回是否发生了重置
    pub(crate) fn quota_roll_day(&self, day: &str) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let stored: Option<String> = conn
                .query_row("SELECT day FROM quota_meta WHERE id = 1", [], |row| {
                    row.get(0)
                })
                .optional()?;
            if stored.as_deref() == Some(day) {
                return Ok(false);
            }
            let transaction = conn.unchecked_transaction()?;
            transaction.execute("DELETE FROM quota_segment", [])?;
            transaction.execute(
                "INSERT INTO quota_meta (id, day) VALUES (1, ?1)
                 ON CONFLICT(id) DO UPDATE SET day = excluded.day",
                rusqlite::params![day],
            )?;
            transaction.commit()?;
            Ok(true)
        })
    }

    pub(crate) fn quota_segment_count(
        &self,
        group_id: u64,
        segment_start: u64,
    ) -> Result<u32, DbError> {
        self.with_conn(|conn| {
            let count: Option<i64> = conn
                .query_row(
                    "SELECT count FROM quota_segment WHERE group_id = ?1 AND segment_start = ?2",
                    rusqlite::params![group_id, segment_start],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(count.unwrap_or(0).max(0) as u32)
        })
    }

    /// 检查并扣减一个配额名额；返回是否允许（`false` = 本段已用尽）
    pub(crate) fn quota_consume(
        &self,
        group_id: u64,
        segment_start: u64,
        max: u32,
    ) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let transaction = conn.unchecked_transaction()?;
            let current: Option<i64> = transaction
                .query_row(
                    "SELECT count FROM quota_segment WHERE group_id = ?1 AND segment_start = ?2",
                    rusqlite::params![group_id, segment_start],
                    |row| row.get(0),
                )
                .optional()?;
            if current.unwrap_or(0) >= max as i64 {
                // 未提交即返回：事务被丢弃（回滚），而这里本来也没有写入
                return Ok(false);
            }
            transaction.execute(
                "INSERT INTO quota_segment (group_id, segment_start, count) VALUES (?1, ?2, 1)
                 ON CONFLICT(group_id, segment_start) DO UPDATE SET count = count + 1",
                rusqlite::params![group_id, segment_start],
            )?;
            transaction.commit()?;
            Ok(true)
        })
    }

    /// 迁移用：直接写入一个段的计数（不做 +1）
    pub(crate) fn quota_set_segment_count(
        &self,
        group_id: u64,
        segment_start: u64,
        count: u32,
    ) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO quota_segment (group_id, segment_start, count) VALUES (?1, ?2, ?3)
                 ON CONFLICT(group_id, segment_start) DO UPDATE SET count = excluded.count",
                rusqlite::params![group_id, segment_start, count],
            )?;
            Ok(())
        })
    }
}
