//! 工作记忆（状态库 `working_memory` 表）的读写
//!
//! 与 `conversation` / `reminder` / `usage` 同一层级：`mod.rs` 只留连接、schema 与
//! 迁移入口，领域读写在自己的子模块里以 `impl Db` 继续实现——调用点因此不用改路径。

use rusqlite::Connection;

use super::{Db, DbError};

/// 一条工作记忆
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkingMemoryRow {
    /// 稳定身份：取代了以前"用写入时间戳认条目"的做法
    pub id: i64,
    pub user_id: u64,
    pub content: String,
    pub created_at: i64,
    pub bot_replied: bool,
}

/// 每群保留的最大工作记忆条数
///
/// 唯一来源：`working_memory` 模块与迁移都从这里取，避免两处各写一个 200。
pub(crate) const WORKING_MEMORY_KEEP: usize = 200;

/// 插入一条工作记忆并把该群裁剪到上限；返回新 id
///
/// 抽出来是为了让**迁移**也走同一条插入路径：迁移必须保留原始时间戳，
/// 不能走 `working_memory_push` 那种"用当前时间"的入口。
pub(super) fn insert_working_memory(
    conn: &Connection,
    group_id: u64,
    user_id: u64,
    content: &str,
    created_at: i64,
    bot_replied: bool,
    keep: usize,
) -> Result<i64, DbError> {
    conn.execute(
        "INSERT INTO working_memory (group_id, user_id, content, created_at, bot_replied)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![group_id, user_id, content, created_at, bot_replied as i64],
    )?;
    let id = conn.last_insert_rowid();
    conn.execute(
        "DELETE FROM working_memory
         WHERE group_id = ?1 AND id NOT IN (
             SELECT id FROM working_memory WHERE group_id = ?1 ORDER BY id DESC LIMIT ?2
         )",
        rusqlite::params![group_id, keep as i64],
    )?;
    Ok(id)
}
/// 读一行的列顺序必须与各查询的 SELECT 一致
fn read_working_memory_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkingMemoryRow> {
    Ok(WorkingMemoryRow {
        id: row.get(0)?,
        user_id: row.get(1)?,
        content: row.get(2)?,
        created_at: row.get(3)?,
        bot_replied: row.get::<_, i64>(4)? != 0,
    })
}

    impl Db {

    // ── 工作记忆 ────────────────────────────────────────────────

    /// 追加一条工作记忆，并把该群裁剪到最多 `keep` 条；返回新条目的 id
    ///
    /// 插入与裁剪在同一个事务里：并发写入不会让某个群短暂超过上限。
    pub(crate) fn working_memory_push(
        &self,
        group_id: u64,
        user_id: u64,
        content: &str,
        bot_replied: bool,
        keep: usize,
    ) -> Result<i64, DbError> {
        self.with_conn(|conn| {
            let transaction = conn.unchecked_transaction()?;
            let id = insert_working_memory(
                &transaction,
                group_id,
                user_id,
                content,
                crate::util::now_secs() as i64,
                bot_replied,
                keep,
            )?;
            transaction.commit()?;
            Ok(id)
        })
    }

    /// 把某用户最近一条未回复的条目标记为已回复；返回是否有条目被标记
    pub(crate) fn working_memory_mark_replied(
        &self,
        group_id: u64,
        user_id: u64,
    ) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE working_memory SET bot_replied = 1
                 WHERE id = (
                     SELECT id FROM working_memory
                     WHERE group_id = ?1 AND user_id = ?2 AND bot_replied = 0
                     ORDER BY id DESC LIMIT 1
                 )",
                rusqlite::params![group_id, user_id],
            )?;
            Ok(changed > 0)
        })
    }

    /// 取 `after` 时间戳之后的条目（按 id 升序，最多 `limit` 条）
    pub(crate) fn working_memory_since(
        &self,
        group_id: u64,
        after: i64,
        limit: usize,
    ) -> Result<Vec<WorkingMemoryRow>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT id, user_id, content, created_at, bot_replied FROM working_memory
                 WHERE group_id = ?1 AND created_at > ?2 ORDER BY id LIMIT ?3",
            )?;
            let rows = statement.query_map(
                rusqlite::params![group_id, after, limit as i64],
                read_working_memory_row,
            )?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 取某个群的全部条目（按 id 升序）
    pub(crate) fn working_memory_of_group(
        &self,
        group_id: u64,
    ) -> Result<Vec<WorkingMemoryRow>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT id, user_id, content, created_at, bot_replied FROM working_memory
                 WHERE group_id = ?1 ORDER BY id",
            )?;
            let rows = statement.query_map(rusqlite::params![group_id], read_working_memory_row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 取陈旧条目（`created_at <= cutoff`），连同其群号，供归档
    pub(crate) fn working_memory_expired(
        &self,
        cutoff: i64,
    ) -> Result<Vec<(u64, WorkingMemoryRow)>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT id, user_id, content, created_at, bot_replied, group_id FROM working_memory
                 WHERE created_at <= ?1 ORDER BY group_id, id",
            )?;
            let rows = statement.query_map(rusqlite::params![cutoff], |row| {
                let group_id: u64 = row.get(5)?;
                Ok((group_id, read_working_memory_row(row)?))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 按 id 删除条目；返回删除的行数
    pub(crate) fn working_memory_delete_ids(&self, ids: &[i64]) -> Result<usize, DbError> {
        if ids.is_empty() {
            return Ok(0);
        }
        self.with_conn(|conn| {
            let transaction = conn.unchecked_transaction()?;
            let mut removed = 0usize;
            {
                let mut statement =
                    transaction.prepare("DELETE FROM working_memory WHERE id = ?1")?;
                for id in ids {
                    removed += statement.execute(rusqlite::params![id])?;
                }
            }
            transaction.commit()?;
            Ok(removed)
        })
    }

    /// 覆盖某条目的正文
    pub(crate) fn working_memory_set_content(&self, id: i64, content: &str) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE working_memory SET content = ?2 WHERE id = ?1",
                rusqlite::params![id, content],
            )?;
            Ok(())
        })
    }

    /// 按群分组返回全部工作记忆（供后台列表视图）
    pub(crate) fn working_memory_groups(
        &self,
    ) -> Result<Vec<(u64, Vec<WorkingMemoryRow>)>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT id, user_id, content, created_at, bot_replied, group_id FROM working_memory
                 ORDER BY group_id, id",
            )?;
            let rows = statement.query_map([], |row| {
                let group_id: u64 = row.get(5)?;
                Ok((group_id, read_working_memory_row(row)?))
            })?;

            let mut groups: Vec<(u64, Vec<WorkingMemoryRow>)> = Vec::new();
            for entry in rows {
                let (group_id, row) = entry?;
                match groups.last_mut() {
                    Some((current, rows)) if *current == group_id => rows.push(row),
                    _ => groups.push((group_id, vec![row])),
                }
            }
            Ok(groups)
        })
    }

    /// 有工作记忆的群数量（用于启动日志）
    pub(crate) fn working_memory_group_count(&self) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let count: i64 = conn.query_row(
                "SELECT COUNT(DISTINCT group_id) FROM working_memory",
                [],
                |row| row.get(0),
            )?;
            Ok(count as usize)
        })
    }
}
