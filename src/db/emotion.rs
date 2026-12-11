//! 情绪状态：每人一行
//!
//! 主键查询取代了"为了一个用户解析整份 `emotion.json`"；衰减批处理写在一个事务里——
//! 一批 N 个用户要么全落盘，要么一个都不落，不会留下"衰减了一半"的状态。

use rusqlite::OptionalExtension;

use super::{Db, DbError};

impl Db {
    /// 读一个用户的情绪状态原始 JSON；没有记录时返回 `None`
    pub(crate) fn emotion_state(&self, user_id: u64) -> Result<Option<String>, DbError> {
        self.with_conn(|conn| {
            let found = conn
                .query_row(
                    "SELECT state FROM emotion WHERE user_id = ?1",
                    rusqlite::params![user_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            Ok(found)
        })
    }

    /// 写入一个用户的情绪状态
    pub(crate) fn set_emotion_state(&self, user_id: u64, state: &str) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO emotion (user_id, state, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(user_id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
                rusqlite::params![user_id, state, crate::util::now_secs()],
            )?;
            Ok(())
        })
    }

    /// 一次写入多个用户的情绪状态（衰减批处理用）
    pub(crate) fn set_emotion_states(&self, states: &[(u64, String)]) -> Result<(), DbError> {
        if states.is_empty() {
            return Ok(());
        }
        self.with_conn(|conn| {
            let now = crate::util::now_secs();
            let transaction = conn.unchecked_transaction()?;
            {
                let mut statement = transaction.prepare(
                    "INSERT INTO emotion (user_id, state, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(user_id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
                )?;
                for (user_id, state) in states {
                    statement.execute(rusqlite::params![user_id, state, now])?;
                }
            }
            transaction.commit()?;
            Ok(())
        })
    }

    pub(crate) fn emotion_user_count(&self) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let count: i64 =
                conn.query_row("SELECT COUNT(*) FROM emotion", [], |row| row.get(0))?;
            Ok(count as usize)
        })
    }

    /// 所有用户的情绪状态（供后台列表视图）
    pub(crate) fn all_emotion_states(&self) -> Result<Vec<(u64, String)>, DbError> {
        self.with_conn(|conn| {
            let mut statement =
                conn.prepare("SELECT user_id, state FROM emotion ORDER BY user_id")?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
}
