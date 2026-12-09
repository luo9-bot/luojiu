//! 一次性迁移：把旧 JSON 持久化并入状态库
//!
//! 这一层不是"兼容旧格式"的常驻负担，而是**保住真实数据**：跳过它会让
//! 黑名单、情绪、工作记忆、配额、人物档案在升级后静默归零。
//! 每个迁移成功后都把旧文件改名为 `.migrated`，因此可重复执行。
//!
//! 全部逻辑只读旧文件、只写状态库；没有回头写旧格式的路径。

use super::{
    API_USAGE_KEEP, ApiUsage, ApiUsageByPrompt, DbError, PerUserState, SingletonState,
    WORKING_MEMORY_KEEP, db, working_memory::insert_working_memory,
};

/// 一次性迁移：把旧的 `blocklist.json` 并入状态库
///
/// 这不是为了"兼容旧格式"而背负担，而是**保住真实数据**：跳过它会让
/// 先前被拉黑的人静默恢复发言，而用户不会收到任何提示。
/// 导入成功后把文件改名为 `.migrated`，因此不会重复执行。
pub(crate) fn migrate_legacy_blocklist() -> Result<usize, DbError> {
    let Some(dir) = crate::config::try_data_dir() else {
        return Ok(0);
    };
    let legacy = dir.join("blocklist.json");
    if !legacy.exists() {
        return Ok(0);
    }

    let raw = std::fs::read_to_string(&legacy)
        .map_err(|e| DbError::Open(format!("读取 {}: {e}", legacy.display())))?;
    let ids: Vec<u64> = serde_json::from_str(&raw).unwrap_or_default();

    let db = db();
    let mut imported = 0usize;
    for user_id in ids {
        if db.add_blocked(user_id, "migrated from blocklist.json")? {
            imported += 1;
        }
    }

    let archived = legacy.with_extension("json.migrated");
    if let Err(error) = std::fs::rename(&legacy, &archived) {
        tracing::warn!(
            %error,
            "db: 黑名单已导入，但旧文件改名失败（下次启动会再导入一次，结果幂等）"
        );
    }
    if imported > 0 {
        tracing::info!(imported, "db: 已把旧 blocklist.json 导入状态库");
    }
    Ok(imported)
}

/// 一次性迁移：把旧的 `emotion.json` 并入状态库
///
/// 与黑名单迁移同理：不导入会让所有用户的情绪状态在升级后**一起归零**，
/// 而情绪是她"此刻的心情"，不是可以随手丢的缓存。
/// 导入后把文件改名为 `.migrated`，因此不会重复执行。
pub(crate) fn migrate_legacy_emotion() -> Result<usize, DbError> {
    let Some(dir) = crate::config::try_data_dir() else {
        return Ok(0);
    };
    let legacy = dir.join("emotion.json");
    if !legacy.exists() {
        return Ok(0);
    }

    let raw = std::fs::read_to_string(&legacy)
        .map_err(|e| DbError::Open(format!("读取 {}: {e}", legacy.display())))?;
    // 旧格式是"用户 id 字符串 → EmotionState"的一张扁平表
    let states: std::collections::HashMap<String, serde_json::Value> =
        serde_json::from_str(&raw).unwrap_or_default();

    let db = db();
    let mut imported = 0usize;
    for (key, value) in states {
        let Ok(user_id) = key.parse::<u64>() else {
            continue;
        };
        // 库里已有记录时不覆盖：迁移只负责补空缺
        if db.emotion_state(user_id)?.is_some() {
            continue;
        }
        db.set_emotion_state(user_id, &value.to_string())?;
        imported += 1;
    }

    let archived = legacy.with_extension("json.migrated");
    if let Err(error) = std::fs::rename(&legacy, &archived) {
        tracing::warn!(
            %error,
            "db: 情绪状态已导入，但旧文件改名失败（下次启动会再导入一次，结果幂等）"
        );
    }
    if imported > 0 {
        tracing::info!(imported, "db: 已把旧 emotion.json 导入状态库");
    }
    Ok(imported)
}

/// 一次性迁移：把旧的 `working_memory.json` 并入状态库
///
/// 与黑名单/情绪迁移同理：不导入会让"刚才聊了什么"归零——工作记忆正是
/// 她此刻的短期上下文，也是 `catch_up` 深读的来源。
/// 迁移**保留原始时间戳**：否则旧条目会看起来像刚写的，
/// 而过期清理与深读游标都依赖时间。
pub(crate) fn migrate_legacy_working_memory() -> Result<usize, DbError> {
    #[derive(serde::Deserialize)]
    struct LegacyEntry {
        user_id: u64,
        content: String,
        timestamp: u64,
        #[serde(default)]
        bot_replied: bool,
    }
    #[derive(serde::Deserialize, Default)]
    struct LegacyGroup {
        #[serde(default)]
        entries: Vec<LegacyEntry>,
    }
    #[derive(serde::Deserialize, Default)]
    struct LegacyStore {
        #[serde(default)]
        groups: std::collections::HashMap<String, LegacyGroup>,
    }

    let Some(dir) = crate::config::try_data_dir() else {
        return Ok(0);
    };
    let legacy = dir.join("working_memory.json");
    if !legacy.exists() {
        return Ok(0);
    }

    let raw = std::fs::read_to_string(&legacy)
        .map_err(|e| DbError::Open(format!("读取 {}: {e}", legacy.display())))?;
    let parsed: LegacyStore = serde_json::from_str(&raw).unwrap_or_default();

    let db = db();
    let mut imported = 0usize;
    db.with_conn(|conn| {
        let transaction = conn.unchecked_transaction()?;
        for (group_key, group) in parsed.groups {
            let Ok(group_id) = group_key.parse::<u64>() else {
                continue;
            };
            for entry in group.entries {
                insert_working_memory(
                    &transaction,
                    group_id,
                    entry.user_id,
                    &entry.content,
                    entry.timestamp as i64,
                    entry.bot_replied,
                    WORKING_MEMORY_KEEP,
                )?;
                imported += 1;
            }
        }
        transaction.commit()?;
        Ok(())
    })?;

    let archived = legacy.with_extension("json.migrated");
    if let Err(error) = std::fs::rename(&legacy, &archived) {
        tracing::warn!(
            %error,
            "db: 工作记忆已导入，但旧文件改名失败（下次启动会再导入一次，结果幂等）"
        );
    }
    if imported > 0 {
        tracing::info!(imported, "db: 已把旧 working_memory.json 导入状态库");
    }
    Ok(imported)
}

/// 一次性迁移：把旧的 `api_usage.json` 并入状态库
///
/// 分两部分导入，缺一不可：
/// - `aggregated.by_prompt` → `api_usage_total`（**终身累计**。旧文件里
///   明细早已被裁到 10,000 条，只导明细会让历史总量缩水）；
/// - `records` → `api_usage`（保留原始时间戳的明细）。
pub(crate) fn migrate_legacy_api_usage() -> Result<usize, DbError> {
    #[derive(serde::Deserialize)]
    struct LegacyRecord {
        #[serde(default)]
        timestamp: u64,
        #[serde(default)]
        model: String,
        #[serde(default)]
        prompt_name: String,
        #[serde(default)]
        prompt_tokens: u32,
        #[serde(default)]
        completion_tokens: u32,
        #[serde(default)]
        total_tokens: u32,
        #[serde(default)]
        prompt_cache_hit: u32,
        #[serde(default)]
        prompt_cache_miss: u32,
    }
    #[derive(serde::Deserialize, Default)]
    struct LegacyPromptStat {
        calls: u64,
        prompt_tokens: u64,
        completion_tokens: u64,
        total_tokens: u64,
        cache_hit: u64,
        cache_miss: u64,
    }
    #[derive(serde::Deserialize, Default)]
    struct LegacyAggregated {
        #[serde(default)]
        by_prompt: std::collections::HashMap<String, LegacyPromptStat>,
    }
    #[derive(serde::Deserialize, Default)]
    struct LegacyStore {
        #[serde(default)]
        records: Vec<LegacyRecord>,
        #[serde(default)]
        aggregated: LegacyAggregated,
    }

    let Some(dir) = crate::config::try_data_dir() else {
        return Ok(0);
    };
    let legacy = dir.join("api_usage.json");
    if !legacy.exists() {
        return Ok(0);
    }

    let raw = std::fs::read_to_string(&legacy)
        .map_err(|e| DbError::Open(format!("读取 {}: {e}", legacy.display())))?;
    let parsed: LegacyStore = serde_json::from_str(&raw).unwrap_or_default();

    let db = db();
    // 累计先写：即使明细导入中途失败，总量也已经保住
    for (prompt_name, stat) in parsed.aggregated.by_prompt {
        db.set_api_usage_total(&ApiUsageByPrompt {
            prompt_name,
            calls: stat.calls,
            prompt_tokens: stat.prompt_tokens,
            completion_tokens: stat.completion_tokens,
            total_tokens: stat.total_tokens,
            cache_hit: stat.cache_hit,
            cache_miss: stat.cache_miss,
        })?;
    }

    let mut imported = 0usize;
    for record in parsed.records {
        db.record_api_usage(
            &ApiUsage {
                ts: record.timestamp as i64,
                model: record.model,
                prompt_name: record.prompt_name,
                prompt_tokens: record.prompt_tokens,
                completion_tokens: record.completion_tokens,
                total_tokens: record.total_tokens,
                cache_hit: record.prompt_cache_hit,
                cache_miss: record.prompt_cache_miss,
            },
            API_USAGE_KEEP,
        )?;
        imported += 1;
    }

    let archived = legacy.with_extension("json.migrated");
    if let Err(error) = std::fs::rename(&legacy, &archived) {
        tracing::warn!(
            %error,
            "db: 用量记录已导入，但旧文件改名失败（下次启动会再导入一次，结果幂等）"
        );
    }
    if imported > 0 {
        tracing::info!(imported, "db: 已把旧 api_usage.json 导入状态库");
    }
    Ok(imported)
}

/// 一次性迁移：把旧的 `cognitive_state.json` 拆进各自的行
///
/// 旧文件把两个子系统塞在一起（`biases` + `attention_json`）。导入时
/// **两部分都要导**：只导一边等于静默丢掉另一边。
pub(crate) fn migrate_legacy_cognitive_state() -> Result<(), DbError> {
    let Some(dir) = crate::config::try_data_dir() else {
        return Ok(());
    };
    let legacy = dir.join("cognitive_state.json");
    if !legacy.exists() {
        return Ok(());
    }

    let raw = std::fs::read_to_string(&legacy)
        .map_err(|e| DbError::Open(format!("读取 {}: {e}", legacy.display())))?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();

    let db = db();
    if let Some(biases) = parsed.get("biases").filter(|value| !value.is_null())
        && db
            .singleton_state(SingletonState::CognitiveBiases)?
            .is_none()
    {
        // 已有记录时不覆盖：迁移只补空缺
        db.set_singleton_state(SingletonState::CognitiveBiases, &biases.to_string())?;
    }
    if let Some(attention) = parsed
        .get("attention_json")
        .filter(|value| !value.is_null())
        && db.singleton_state(SingletonState::Attention)?.is_none()
    {
        db.set_singleton_state(SingletonState::Attention, &attention.to_string())?;
    }

    let archived = legacy.with_extension("json.migrated");
    if let Err(error) = std::fs::rename(&legacy, &archived) {
        tracing::warn!(
            %error,
            "db: 认知状态已导入，但旧文件改名失败（下次启动会再导入一次，结果幂等）"
        );
    }
    Ok(())
}

/// 一次性迁移：把旧的 `quota.json` 并入状态库
///
/// 段计数本身会在下一个 5 分钟段自愈，但段日志是后台可查看的 48 小时
/// 历史；不导会让那个页面直接空掉。计数与日志都保留原始时间。
pub(crate) fn migrate_legacy_quota() -> Result<usize, DbError> {
    #[derive(serde::Deserialize)]
    struct LegacyCount {
        segment_start: u64,
        count: u32,
    }
    #[derive(serde::Deserialize, Default)]
    struct LegacyStore {
        #[serde(default)]
        date: String,
        #[serde(default)]
        counts: std::collections::HashMap<String, Vec<LegacyCount>>,
    }

    let Some(dir) = crate::config::try_data_dir() else {
        return Ok(0);
    };
    let legacy = dir.join("quota.json");
    if !legacy.exists() {
        return Ok(0);
    }

    let raw = std::fs::read_to_string(&legacy)
        .map_err(|e| DbError::Open(format!("读取 {}: {e}", legacy.display())))?;
    let parsed: LegacyStore = serde_json::from_str(&raw).unwrap_or_default();

    let db = db();
    let mut imported = 0usize;
    for (group_key, counts) in parsed.counts {
        let Ok(group_id) = group_key.parse::<u64>() else {
            continue;
        };
        for count in counts {
            db.quota_set_segment_count(group_id, count.segment_start, count.count)?;
            imported += 1;
        }
    }
    // 记录旧文件里的日期，避免同一天被当成"跨天"而清空刚导入的数据
    if !parsed.date.is_empty() {
        let _ = db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO quota_meta (id, day) VALUES (1, ?1)
                 ON CONFLICT(id) DO UPDATE SET day = excluded.day",
                rusqlite::params![parsed.date],
            )?;
            Ok(())
        });
    }

    let archived = legacy.with_extension("json.migrated");
    if let Err(error) = std::fs::rename(&legacy, &archived) {
        tracing::warn!(
            %error,
            "db: 配额记录已导入，但旧文件改名失败（下次启动会再导入一次，结果幂等）"
        );
    }
    if imported > 0 {
        tracing::info!(imported, "db: 已把旧 quota.json 导入状态库");
    }
    Ok(imported)
}

/// 一次性迁移：把旧的 `person_info.json` / `relationships.json` 并入状态库
///
/// 两者形状相同（`{"<集合名>": {"<uid>": {...}}}`），因此共用一条迁移路径。
/// 不导会让「她认识谁、和谁多熟」整体归零——那是她认人与人设的基础。
pub(crate) fn migrate_legacy_per_user_files() -> Result<usize, DbError> {
    let Some(dir) = crate::config::try_data_dir() else {
        return Ok(0);
    };

    let mut imported = 0usize;
    for (file, collection, which) in [
        ("person_info.json", "profiles", PerUserState::Person),
        (
            "relationships.json",
            "relationships",
            PerUserState::Relationship,
        ),
    ] {
        let legacy = dir.join(file);
        if !legacy.exists() {
            continue;
        }
        let raw = std::fs::read_to_string(&legacy)
            .map_err(|e| DbError::Open(format!("读取 {}: {e}", legacy.display())))?;
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
        let Some(entries) = parsed.get(collection).and_then(|value| value.as_object()) else {
            continue;
        };

        let db = db();
        for (key, value) in entries {
            let Ok(user_id) = key.parse::<u64>() else {
                continue;
            };
            // 已有记录时不覆盖：迁移只补空缺
            if db.per_user_state(which, user_id)?.is_some() {
                continue;
            }
            db.set_per_user_state(which, user_id, &value.to_string())?;
            imported += 1;
        }

        let archived = legacy.with_extension("json.migrated");
        if let Err(error) = std::fs::rename(&legacy, &archived) {
            tracing::warn!(
                %error,
                file,
                "db: 已导入，但旧文件改名失败（下次启动会再导入一次，结果幂等）"
            );
        }
    }

    if imported > 0 {
        tracing::info!(imported, "db: 已把旧人物/关系档案导入状态库");
    }
    Ok(imported)
}
