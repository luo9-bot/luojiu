//! Turn 契约影子观测
//!
//! 记录每次模型输出在**严格 Turn 契约**下会怎样，只观测、不干预：
//! 写入失败也不影响表达路径。汇总查询按形态聚合，`valid_under_turn = 0` 的那部分
//! 就是"如果现在就切换，会有多少条不合法"。

use super::{Db, DbError};

/// 影子观测的一个形态
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnShadowStat {
    pub shape: String,
    pub total: u64,
    /// 其中在严格 Turn 契约下会被判为不合法的次数
    pub invalid: u64,
}

impl Db {
    /// 记录一次模型输出在**严格 Turn 契约**下会怎样
    pub(crate) fn record_turn_shadow(
        &self,
        shape: &str,
        valid_under_turn: bool,
        detail: &str,
    ) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO turn_shadow (ts, shape, valid_under_turn, detail)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    crate::util::now_secs(),
                    shape,
                    valid_under_turn as i64,
                    detail
                ],
            )?;
            Ok(())
        })
    }

    /// 影子观测汇总：每个形态的次数与其中在严格契约下非法的次数
    pub(crate) fn turn_shadow_summary(
        &self,
        since_ts: i64,
    ) -> Result<Vec<TurnShadowStat>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT shape,
                        COUNT(*),
                        COALESCE(SUM(CASE WHEN valid_under_turn = 0 THEN 1 ELSE 0 END), 0)
                 FROM turn_shadow WHERE ts >= ?1
                 GROUP BY shape ORDER BY COUNT(*) DESC",
            )?;
            let rows = statement.query_map(rusqlite::params![since_ts], |row| {
                Ok(TurnShadowStat {
                    shape: row.get(0)?,
                    total: row.get::<_, i64>(1)? as u64,
                    invalid: row.get::<_, i64>(2)? as u64,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 裁剪过期的影子观测
    pub(crate) fn prune_turn_shadow(&self, before_ts: i64) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let removed = conn.execute(
                "DELETE FROM turn_shadow WHERE ts < ?1",
                rusqlite::params![before_ts],
            )?;
            Ok(removed)
        })
    }
}
