//! 整库快照与恢复
//!
//! 两条纪律：
//! - 快照用 SQLite 自己的 `VACUUM INTO`，**不要**直接复制 `.db` 文件：WAL 里可能
//!   还有尚未合并的已提交数据，复制出来的快照会缺东西；
//! - 恢复不替换文件：连接还开着，文件级替换会同时丢掉两边的 WAL。这里 `ATTACH`
//!   快照、逐表 `DELETE`+`INSERT`，全程在同一把写锁内完成——读方要么看到恢复前，
//!   要么看到恢复后。

use std::path::Path;

use super::{Db, DbError};

impl Db {
    /// 把当前库一致地快照到指定路径
    ///
    /// 目标路径必须不存在（这是 `VACUUM INTO` 的约束），已存在时先清掉。
    pub(crate) fn snapshot_into(&self, path: &Path) -> Result<(), DbError> {
        if path.exists() {
            std::fs::remove_file(path)
                .map_err(|e| DbError::Open(format!("清理旧快照 {}: {e}", path.display())))?;
        }
        let target = path
            .to_str()
            .ok_or_else(|| DbError::Open("快照路径不是合法 UTF-8".to_string()))?;
        self.with_conn(|conn| {
            conn.execute("VACUUM INTO ?1", rusqlite::params![target])?;
            Ok(())
        })
    }

    /// 用整库快照覆盖当前状态库
    pub(crate) fn restore_from_snapshot(&self, snapshot: &Path) -> Result<(), DbError> {
        let target = snapshot
            .to_str()
            .ok_or_else(|| DbError::Open("快照路径不是合法 UTF-8".to_string()))?;
        self.with_conn(|conn| {
            // 逐表 DELETE/INSERT 期间外键会互相打架；恢复的是一致快照，关掉再打开
            conn.execute_batch("PRAGMA foreign_keys = OFF")?;
            conn.execute("ATTACH DATABASE ?1 AS snapshot", rusqlite::params![target])?;
            let outcome = (|| -> Result<(), DbError> {
                let tables: Vec<String> = {
                    let mut statement = conn.prepare(
                        "SELECT name FROM snapshot.sqlite_master \
                         WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                    )?;
                    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                conn.execute_batch("BEGIN IMMEDIATE")?;
                for table in &tables {
                    conn.execute(&format!("DELETE FROM main.\"{table}\""), [])?;
                    conn.execute(
                        &format!("INSERT INTO main.\"{table}\" SELECT * FROM snapshot.\"{table}\""),
                        [],
                    )?;
                }
                conn.execute_batch("COMMIT")?;
                Ok(())
            })();
            if outcome.is_err() {
                conn.execute_batch("ROLLBACK").ok();
            }
            conn.execute_batch("DETACH DATABASE snapshot").ok();
            conn.execute_batch("PRAGMA foreign_keys = ON").ok();
            outcome
        })
    }
}
