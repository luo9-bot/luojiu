//! 后台操作审计
//!
//! 审计是"后台没有独立写路径"这句话的凭据：任何一次状态改动都能回答
//! "谁在什么时候改了什么"。写入方在命令路径与 Web 后台，读取方是审计页。

use super::{Actor, Db, DbError};

/// 一条后台操作审计
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditEntry {
    pub actor: String,
    pub command: String,
    pub detail: String,
    pub created_at: i64,
}

impl Db {
    /// 记录一次后台/命令改动
    pub(crate) fn record_audit(
        &self,
        actor: Actor,
        command: &str,
        detail: &str,
    ) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO admin_audit (actor, command, detail, created_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![actor.as_str(), command, detail, crate::util::now_secs()],
            )?;
            Ok(())
        })
    }

    pub(crate) fn recent_audit(&self, limit: usize) -> Result<Vec<AuditEntry>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT actor, command, detail, created_at FROM admin_audit
                 ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = statement.query_map(rusqlite::params![limit as i64], |row| {
                Ok(AuditEntry {
                    actor: row.get(0)?,
                    command: row.get(1)?,
                    detail: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
}
