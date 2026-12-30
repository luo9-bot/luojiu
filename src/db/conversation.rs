//! 私聊对话历史：让模型看到的那份消息序列跨进程活下来。
//!
//! 从 `db/mod.rs` 拆出的表级实现（2026-12-08）：只碰 `conversation_turn`，
//! 与激活状态/工作记忆/配额没有共享 SQL。子模块直接使用父模块的
//! `Db::with_conn`。
//!
//! 为什么需要它：`SharedState.contexts` 里的历史是 `run_tool_loop` 真正拿到的
//! `(role, content)` 序列，但它只在内存里；进程一重启，用户会发现她"忘了刚才
//! 聊到哪"。工作记忆按群存、意识流是经历，都不能代替这份消息序列。
//!
//! 行尾：LF。

use super::{Db, DbError};

/// 一条落盘的私聊对话
///
/// 不存 `created_at`：读取侧按时间窗过滤完就只关心顺序，恢复时也不需要把
/// 时间带进提示词（时间信息在意识流与场景行里）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConversationTurn {
    pub user_id: u64,
    pub role: String,
    pub content: String,
}

impl Db {
    /// 追加一条私聊对话，并把该用户裁到最近 `keep` 条
    ///
    /// 插入与裁剪在同一次连接借用里完成：窗口是"最近 keep 条"，不是
    /// "进来多少留多少"，否则重启后会把很久以前的寒暄也读回来。
    pub(crate) fn append_private_turn(
        &self,
        user_id: u64,
        role: &str,
        content: &str,
        keep: usize,
    ) -> Result<(), DbError> {
        let keep = keep.max(2) as i64;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO conversation_turn (user_id, role, content, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![user_id, role, content, crate::util::now_secs()],
            )?;
            conn.execute(
                "DELETE FROM conversation_turn
                 WHERE user_id = ?1 AND id NOT IN (
                     SELECT id FROM conversation_turn WHERE user_id = ?1
                     ORDER BY id DESC LIMIT ?2
                 )",
                rusqlite::params![user_id, keep],
            )?;
            Ok(())
        })
    }

    /// 取 `since` 之后写入的私聊历史，按写入顺序（旧 → 新）
    ///
    /// 顺序就是恢复顺序：先推入的内存条目在前，后来的在后。
    pub(crate) fn private_turns_since(&self, since: i64) -> Result<Vec<ConversationTurn>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT user_id, role, content FROM conversation_turn
                 WHERE created_at >= ?1 ORDER BY id ASC",
            )?;
            let rows = statement.query_map(rusqlite::params![since], |row| {
                Ok(ConversationTurn {
                    user_id: row.get(0)?,
                    role: row.get(1)?,
                    content: row.get(2)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 某私聊用户最近一条对话的写入时间（unix 秒）；没有历史返回 `None`
    pub(crate) fn latest_private_turn_at(&self, user_id: u64) -> Result<Option<u64>, DbError> {
        self.with_conn(|conn| {
            let latest: Option<i64> = conn.query_row(
                "SELECT MAX(created_at) FROM conversation_turn WHERE user_id = ?1",
                rusqlite::params![user_id],
                |row| row.get(0),
            )?;
            Ok(latest.and_then(|ts| u64::try_from(ts).ok()))
        })
    }

    /// 清空一个用户的私聊历史，返回删除条数
    ///
    /// `遗忘对话` / `重启对话` / 拉黑都走这里：遗忘必须是真遗忘，
    /// 不能在下次启动时又被恢复回来。
    pub(crate) fn clear_private_turns(&self, user_id: u64) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            Ok(conn.execute(
                "DELETE FROM conversation_turn WHERE user_id = ?1",
                rusqlite::params![user_id],
            )?)
        })
    }
}
