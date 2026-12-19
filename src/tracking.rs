//! Token 用量 + Prompt 统计追踪
//!
//! 用量是**追加流**，不是"读 10000 条 + 改 + 写回"的文档：旧实现每次模型
//! 调用后都重写整份 `api_usage.json`（上限 10,000 条），而模型调用本身
//! 是这条管线上最频繁的事情之一。现在明细进 `api_usage` 表（一条 INSERT），
//! 终身累计进 `api_usage_total` 表（一条 UPSERT）——两者都是 O(1)。
//!
//! 累计与明细刻意分表：明细会被裁剪到 10,000 条，而"一共花了多少 token"
//! 不该因此缩水。

use std::collections::HashMap;

use crate::db::ApiUsage;

/// 一次调用的用量明细
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CallUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    pub cache_hit: u32,
    pub cache_miss: u32,
    pub has_image: bool,
}

/// 记录一次调用
pub(crate) fn record_call(prompt_name: &str, model: &str, usage: CallUsage) {
    let usage = ApiUsage {
        ts: crate::util::now_secs() as i64,
        model: model.to_string(),
        prompt_name: prompt_name.to_string(),
        prompt_tokens: usage.prompt_tokens,
        completion_tokens: usage.completion_tokens,
        total_tokens: usage.total_tokens,
        cache_hit: usage.cache_hit,
        cache_miss: usage.cache_miss,
        has_image: usage.has_image,
    };
    if let Err(error) = crate::db::db().record_api_usage(&usage, crate::db::API_USAGE_KEEP) {
        tracing::warn!(%error, "tracking: 用量写入失败");
    }
}

/// 统计摘要（供 `/api/analytics`）
///
/// 返回的 JSON 形状与前端既有约定一致，因此这里的改动对界面是透明的。
pub(crate) fn summary() -> serde_json::Value {
    let db = crate::db::db();

    let totals = match db.api_usage_totals() {
        Ok(totals) => totals,
        Err(error) => {
            tracing::warn!(%error, "tracking: 读取累计用量失败");
            Default::default()
        }
    };
    let by_prompt = db.api_usage_by_prompt().unwrap_or_default();
    let recent = db.api_usage_recent(50).unwrap_or_default();
    let image_totals = db.api_usage_image_totals().unwrap_or_default();
    let by_model_rows = db.api_usage_by_model().unwrap_or_default();
    let now = crate::util::now_secs();
    let today = crate::util::day_index_cst(now);
    let start_day = crate::util::ts_to_date_str(crate::util::cst_time_on_day(
        today.saturating_sub(29),
        0,
        0,
    ));
    let mut daily_map: HashMap<String, crate::db::ApiUsageDay> = db
        .api_usage_daily_since(&start_day)
        .unwrap_or_default()
        .into_iter()
        .map(|row| (row.day.clone(), row))
        .collect();
    let mut daily: Vec<serde_json::Value> = Vec::with_capacity(30);
    for offset in (0..30).rev() {
        let date = crate::util::ts_to_date_str(crate::util::cst_time_on_day(
            today.saturating_sub(offset),
            0,
            0,
        ));
        let row = daily_map.remove(&date);
        daily.push(serde_json::json!({
            "date": date,
            "calls": row.as_ref().map(|row| row.calls).unwrap_or(0),
            "prompt_tokens": row.as_ref().map(|row| row.prompt_tokens).unwrap_or(0),
            "completion_tokens": row.as_ref().map(|row| row.completion_tokens).unwrap_or(0),
            "total_tokens": row.as_ref().map(|row| row.total_tokens).unwrap_or(0),
            "image_tokens": row.as_ref().map(|row| row.image_tokens).unwrap_or(0),
        }));
    }

    let prompts: Vec<serde_json::Value> = by_prompt
        .iter()
        .map(|entry| {
            serde_json::json!({
                "name": entry.prompt_name,
                "calls": entry.calls,
                "prompt_tokens": entry.prompt_tokens,
                "completion_tokens": entry.completion_tokens,
                "total_tokens": entry.total_tokens,
                "cache_hit": entry.cache_hit,
                "cache_miss": entry.cache_miss,
                "avg_total": entry.total_tokens.checked_div(entry.calls).unwrap_or(0),
            })
        })
        .collect();

    let recent: Vec<serde_json::Value> = recent
        .iter()
        .map(|row| {
            serde_json::json!({
                "time": row.ts,
                "model": row.model,
                "prompt": row.prompt_name,
                "prompt_tokens": row.prompt_tokens,
                "completion_tokens": row.completion_tokens,
                "total_tokens": row.total_tokens,
                "cache_hit": row.cache_hit,
                "cache_miss": row.cache_miss,
                "has_image": row.has_image,
            })
        })
        .collect();

    let by_model: Vec<serde_json::Value> = by_model_rows
        .iter()
        .map(|entry| {
            serde_json::json!({
                "model": entry.model,
                "calls": entry.calls,
                "prompt_tokens": entry.prompt_tokens,
                "completion_tokens": entry.completion_tokens,
                "total_tokens": entry.total_tokens,
                "cache_hit": entry.cache_hit,
                "cache_miss": entry.cache_miss,
                "avg_total": entry.total_tokens.checked_div(entry.calls).unwrap_or(0),
            })
        })
        .collect();

    let total_tokens = totals.prompt_tokens + totals.completion_tokens;
    let image_prompt = image_totals.prompt_tokens.min(totals.prompt_tokens);
    let image_completion = image_totals.completion_tokens.min(totals.completion_tokens);
    let image_calls = image_totals.calls.min(totals.calls);
    let image_total = (image_prompt + image_completion).min(total_tokens);
    let processing = serde_json::json!({
        "image": {
            "calls": image_calls,
            "prompt_tokens": image_prompt,
            "completion_tokens": image_completion,
            "total_tokens": image_total,
        },
        "text": {
            "calls": totals.calls.saturating_sub(image_calls),
            "prompt_tokens": totals.prompt_tokens.saturating_sub(image_prompt),
            "completion_tokens": totals.completion_tokens.saturating_sub(image_completion),
            "total_tokens": total_tokens.saturating_sub(image_total),
        },
    });

    let cache_total = totals.cache_hit + totals.cache_miss;
    serde_json::json!({
        "total_calls": totals.calls,
        "total_prompt_tokens": totals.prompt_tokens,
        "total_completion_tokens": totals.completion_tokens,
        "total_tokens": total_tokens,
        "total_cache_hit": totals.cache_hit,
        "total_cache_miss": totals.cache_miss,
        "cache_hit_ratio": if cache_total > 0 {
            format!("{:.1}%", totals.cache_hit as f64 / cache_total as f64 * 100.0)
        } else {
            "0%".to_string()
        },
        "by_prompt": prompts,
        "by_model": by_model,
        "daily": daily,
        "processing": processing,
        "recent": recent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 追加流：写进去就能读出来，且累计与明细一致
    ///
    /// 断言全部基于**增量**：状态库落在真实 data 目录，
    /// `api_usage_total` 是终身累计，会跨测试运行累积。
    #[test]
    fn recorded_calls_show_up_in_both_detail_and_totals() {
        let db = crate::db::db();
        let marker = "tracking_test_prompt";

        let entry_calls = |db: &crate::db::Db| -> u64 {
            db.api_usage_by_prompt()
                .unwrap_or_default()
                .iter()
                .find(|entry| entry.prompt_name == marker)
                .map(|entry| entry.calls)
                .unwrap_or(0)
        };
        let entry_tokens = |db: &crate::db::Db| -> u64 {
            db.api_usage_by_prompt()
                .unwrap_or_default()
                .iter()
                .find(|entry| entry.prompt_name == marker)
                .map(|entry| entry.total_tokens)
                .unwrap_or(0)
        };

        let before = db.api_usage_totals().expect("累计");
        let before_entry_calls = entry_calls(db);
        let before_entry_tokens = entry_tokens(db);

        record_call(
            marker,
            "test-model",
            CallUsage {
                prompt_tokens: 10,
                completion_tokens: 5,
                total_tokens: 15,
                cache_hit: 3,
                cache_miss: 7,
                has_image: true,
            },
        );
        record_call(
            marker,
            "test-model",
            CallUsage {
                prompt_tokens: 20,
                completion_tokens: 10,
                total_tokens: 30,
                cache_hit: 1,
                cache_miss: 9,
                has_image: false,
            },
        );

        let after = db.api_usage_totals().expect("累计");
        assert_eq!(after.calls, before.calls + 2, "累计调用数应 +2");
        assert_eq!(after.prompt_tokens, before.prompt_tokens + 30);
        assert_eq!(after.completion_tokens, before.completion_tokens + 15);
        assert_eq!(after.cache_hit, before.cache_hit + 4);
        assert_eq!(after.cache_miss, before.cache_miss + 16);

        assert_eq!(
            entry_calls(db) - before_entry_calls,
            2,
            "按 prompt 分组的调用数应 +2"
        );
        assert_eq!(
            entry_tokens(db) - before_entry_tokens,
            45,
            "按 prompt 分组的 token 数应 +45"
        );

        let recent = db.api_usage_recent(10).expect("明细");
        assert!(
            recent.iter().any(|row| row.prompt_name == marker),
            "明细里应能看到刚写入的调用"
        );
    }

    /// 摘要的形状是前端契约：字段名与类型都不能变
    #[test]
    fn summary_keeps_the_frontend_contract() {
        let summary = summary();
        for key in [
            "total_calls",
            "total_prompt_tokens",
            "total_completion_tokens",
            "total_tokens",
            "total_cache_hit",
            "total_cache_miss",
            "cache_hit_ratio",
            "by_prompt",
            "by_model",
            "daily",
            "processing",
            "recent",
        ] {
            assert!(summary.get(key).is_some(), "摘要缺少字段 {key}");
        }
        assert!(summary["by_prompt"].is_array());
        assert!(summary["by_model"].is_array());
        assert_eq!(summary["daily"].as_array().map(Vec::len), Some(30));
        assert!(summary["processing"]["image"].is_object());
        assert!(summary["processing"]["text"].is_object());
        assert!(summary["recent"].is_array());
    }
}
