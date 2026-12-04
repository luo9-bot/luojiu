//! API 用量：一次调用一行，外加一张终身累计单例
//!
//! 从 `db/mod.rs` 拆出（2026-12-04）：只碰 `api_usage` 表与 `api_usage_total`
//! 单例行，与工作记忆/配额/审计表没有共享 SQL。子模块可以直接使用父模块的
//! `Db::with_conn`。
//!
//! 行尾：LF。

use super::{ApiUsage, ApiUsageByPrompt, ApiUsageTotals, Db, DbError};

impl Db {
    // ── API 用量 ────────────────────────────────────────────────

    /// 追加一次调用用量，并更新终身累计
    ///
    /// 两条语句都是 O(1)：一条 INSERT，一条 UPSERT。旧实现是"读整份
    /// 10,000 条记录 + 改 + 写回整份文件"，而它在**每次模型调用后**执行。
    pub(crate) fn record_api_usage(&self, usage: &ApiUsage, keep: i64) -> Result<(), DbError> {
        self.with_conn(|conn| {
            let transaction = conn.unchecked_transaction()?;
            transaction.execute(
                "INSERT INTO api_usage
                 (ts, model, prompt_name, prompt_tokens, completion_tokens, total_tokens, cache_hit, cache_miss)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    usage.ts,
                    usage.model,
                    usage.prompt_name,
                    usage.prompt_tokens,
                    usage.completion_tokens,
                    usage.total_tokens,
                    usage.cache_hit,
                    usage.cache_miss,
                ],
            )?;
            transaction.execute(
                "INSERT INTO api_usage_total
                 (prompt_name, calls, prompt_tokens, completion_tokens, total_tokens, cache_hit, cache_miss)
                 VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(prompt_name) DO UPDATE SET
                     calls = calls + 1,
                     prompt_tokens = prompt_tokens + excluded.prompt_tokens,
                     completion_tokens = completion_tokens + excluded.completion_tokens,
                     total_tokens = total_tokens + excluded.total_tokens,
                     cache_hit = cache_hit + excluded.cache_hit,
                     cache_miss = cache_miss + excluded.cache_miss",
                rusqlite::params![
                    usage.prompt_name,
                    usage.prompt_tokens,
                    usage.completion_tokens,
                    usage.total_tokens,
                    usage.cache_hit,
                    usage.cache_miss,
                ],
            )?;
            // 明细裁剪：按主键范围删除，不扫描表
            transaction.execute(
                "DELETE FROM api_usage
                 WHERE id <= (SELECT MAX(id) FROM api_usage) - ?1",
                rusqlite::params![keep],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// 终身累计（各 prompt 求和）
    pub(crate) fn api_usage_totals(&self) -> Result<ApiUsageTotals, DbError> {
        self.with_conn(|conn| {
            let totals = conn.query_row(
                "SELECT COALESCE(SUM(calls), 0), COALESCE(SUM(prompt_tokens), 0),
                        COALESCE(SUM(completion_tokens), 0), COALESCE(SUM(cache_hit), 0),
                        COALESCE(SUM(cache_miss), 0)
                 FROM api_usage_total",
                [],
                |row| {
                    Ok(ApiUsageTotals {
                        calls: row.get::<_, i64>(0)? as u64,
                        prompt_tokens: row.get::<_, i64>(1)? as u64,
                        completion_tokens: row.get::<_, i64>(2)? as u64,
                        cache_hit: row.get::<_, i64>(3)? as u64,
                        cache_miss: row.get::<_, i64>(4)? as u64,
                    })
                },
            )?;
            Ok(totals)
        })
    }

    /// 按 prompt 分组的终身累计（按 total_tokens 降序）
    pub(crate) fn api_usage_by_prompt(&self) -> Result<Vec<ApiUsageByPrompt>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT prompt_name, calls, prompt_tokens, completion_tokens, total_tokens,
                        cache_hit, cache_miss
                 FROM api_usage_total ORDER BY total_tokens DESC, prompt_name",
            )?;
            let rows = statement.query_map([], |row| {
                Ok(ApiUsageByPrompt {
                    prompt_name: row.get(0)?,
                    calls: row.get::<_, i64>(1)? as u64,
                    prompt_tokens: row.get::<_, i64>(2)? as u64,
                    completion_tokens: row.get::<_, i64>(3)? as u64,
                    total_tokens: row.get::<_, i64>(4)? as u64,
                    cache_hit: row.get::<_, i64>(5)? as u64,
                    cache_miss: row.get::<_, i64>(6)? as u64,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 最近的用量明细（最新在前）
    pub(crate) fn api_usage_recent(&self, limit: usize) -> Result<Vec<ApiUsage>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT ts, model, prompt_name, prompt_tokens, completion_tokens, total_tokens,
                        cache_hit, cache_miss
                 FROM api_usage ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = statement.query_map(rusqlite::params![limit as i64], |row| {
                Ok(ApiUsage {
                    ts: row.get(0)?,
                    model: row.get(1)?,
                    prompt_name: row.get(2)?,
                    prompt_tokens: row.get(3)?,
                    completion_tokens: row.get(4)?,
                    total_tokens: row.get(5)?,
                    cache_hit: row.get(6)?,
                    cache_miss: row.get(7)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 迁移用：直接写入一条终身累计（不做 +1 累加）
    pub(super) fn set_api_usage_total(&self, entry: &ApiUsageByPrompt) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO api_usage_total
                 (prompt_name, calls, prompt_tokens, completion_tokens, total_tokens, cache_hit, cache_miss)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(prompt_name) DO UPDATE SET
                     calls = excluded.calls,
                     prompt_tokens = excluded.prompt_tokens,
                     completion_tokens = excluded.completion_tokens,
                     total_tokens = excluded.total_tokens,
                     cache_hit = excluded.cache_hit,
                     cache_miss = excluded.cache_miss",
                rusqlite::params![
                    entry.prompt_name,
                    entry.calls as i64,
                    entry.prompt_tokens as i64,
                    entry.completion_tokens as i64,
                    entry.total_tokens as i64,
                    entry.cache_hit as i64,
                    entry.cache_miss as i64,
                ],
            )?;
            Ok(())
        })
    }
}
