use tracing::{debug, info, warn};

use super::operations::{add, memory_content_passes, same_memory_content};
use super::store::{Importance, MemoryEntry};

/// 取最近 `limit` 条，但保持原来的旧 → 新顺序
fn recent_tail<T>(items: &[T], limit: usize) -> &[T] {
    let start = items.len().saturating_sub(limit);
    &items[start..]
}

pub(crate) fn auto_summarize(user_id: u64, group_id: u64, history: &[(String, String)]) {
    let threshold = crate::config::get().memory.auto_summarize_threshold;
    if history.len() < threshold {
        return;
    }
    // 来源归属：至少要有两轮用户自己的话，不能只拿她自己的回复凑摘要
    if history.iter().filter(|(role, _)| role == "user").count() < 2 {
        return;
    }

    // 构建对话文本：取最近 10 条，但保持旧 → 新的时间顺序
    let conversation: Vec<String> = recent_tail(history, 10)
        .iter()
        .map(|(role, content)| {
            let who = if role == "user" { "用户" } else { "bot" };
            format!("[{}] {}", who, content)
        })
        .collect();
    if conversation.is_empty() {
        return;
    }
    let conversation_text = conversation.join("\n");

    // 尝试 AI 摘要
    let result = crate::ai::analyze(
        crate::ai::ModelTier::Fast,
        &crate::prompt::PromptManager::get().raw("memory_summarize"),
        &conversation_text,
    );
    match result {
        Ok(summary) => {
            let summary = summary.trim();
            let chars = summary.chars().count();
            if !(10..=240).contains(&chars) {
                debug!(user_id, chars, "memory: 摘要长度不合适，丢弃");
                return;
            }
            if !memory_content_passes(summary) {
                crate::mind::security::log_event(user_id, "memory_summary", "rejected", summary);
                warn!(user_id, "memory: 摘要未通过记忆滤壳，拒绝写入");
                return;
            }
            let content = format!("曾谈论: {}", summary);
            super::ops_log::record(
                "auto_summarize",
                user_id,
                group_id,
                &content,
                "normal",
                "AI summarized conversation",
            );
            add(user_id, group_id, &content, Importance::Normal);
        }
        Err(_) => {
            let recent: Vec<&str> = history
                .iter()
                .rev()
                .take(6)
                .filter(|(role, _)| role == "user")
                .map(|(_, content)| content.as_str())
                .collect();
            if recent.len() >= 3 {
                let summary = recent.join("; ");
                if summary.len() > 20 {
                    add(
                        user_id,
                        group_id,
                        &format!("曾谈论: {}", summary),
                        Importance::Normal,
                    );
                }
            }
        }
    }
}

/// AI 驱动的记忆审查 (定期调用，整合和修正所有用户的记忆)
pub(crate) fn ai_review_all() {
    info!("memory_review: 开始审查所有用户记忆");
    let user_ids = super::store::all_user_ids();

    for user_id in user_ids {
        let user_memory = super::store::load_user_memory(user_id);
        if user_memory.entries.is_empty() {
            continue;
        }

        // 跳过没有对话历史的用户（避免浪费 API）
        let has_recent_history = crate::read_shared_state(|s| {
            let history = s.get_history_clone(0, user_id);
            !history.is_empty()
        });
        if !has_recent_history {
            debug!(user_id, "memory: review skipped (no recent conversation)");
            continue;
        }

        // 构建审查上下文: 现有记忆（限制数量避免 token 超限）
        const MAX_REVIEW_MEMORIES: usize = 50;
        let total_count = user_memory.entries.len();
        let memories_subset: Vec<&MemoryEntry> = if total_count > MAX_REVIEW_MEMORIES {
            // 取最新的 N 条记忆进行审查
            user_memory
                .entries
                .iter()
                .rev()
                .take(MAX_REVIEW_MEMORIES)
                .collect()
        } else {
            user_memory.entries.iter().collect()
        };
        let memories_text: Vec<String> = memories_subset
            .iter()
            .map(|e| {
                let imp = match e.importance {
                    Importance::Permanent => "永久",
                    Importance::Important => "重要",
                    Importance::Normal => "普通",
                };
                format!("- [{}] {}", imp, e.content)
            })
            .collect();

        // 获取最近对话历史 (取私聊上下文作为代表)，保持旧 → 新顺序
        let recent_history = crate::read_shared_state(|s| {
            let history = s.get_history_clone(0, user_id);
            recent_tail(&history, 8)
                .iter()
                .map(|(role, content)| format!("[{}]: {}", role, content))
                .collect::<Vec<_>>()
        });

        let mut context_parts = Vec::new();
        let header = if total_count > MAX_REVIEW_MEMORIES {
            format!(
                "# 现有记忆 (共{}条，显示最新{}条)\n{}",
                total_count,
                MAX_REVIEW_MEMORIES,
                memories_text.join("\n")
            )
        } else {
            format!("# 现有记忆\n{}", memories_text.join("\n"))
        };
        context_parts.push(header);
        if !recent_history.is_empty() {
            context_parts.push(format!("# 最近对话\n{}", recent_history.join("\n")));
        }
        let context = context_parts.join("\n\n");

        let result = crate::ai::analyze_with_tools(
            crate::ai::ModelTier::Main,
            &crate::prompt::PromptManager::get().raw("memory_review"),
            &context,
            &[crate::ai::memory_review_tool()],
        );
        match result {
            Ok(parsed) => {
                let action = parsed
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("keep");
                if action == "keep" {
                    debug!(user_id, "memory: review skipped (keep)");
                    continue;
                }

                let persisted = super::store::update_user_memory(user_id, |memory| {

                // 删除虚假/过时的记忆
                if let Some(removes) = parsed.get("removes").and_then(|v| v.as_array()) {
                    for remove in removes {
                        if let Some(content) = remove.as_str() {
                            super::ops_log::record(
                                "review_remove",
                                user_id,
                                0,
                                content,
                                "normal",
                                "AI review: removed outdated memory",
                            );
                            memory.entries.retain(|e| matches!(e.lifecycle, super::store::MemoryLifecycle::Protected | super::store::MemoryLifecycle::Frozen | super::store::MemoryLifecycle::Trashed) || !e.content.contains(content));
                        }
                    }
                }

                // 更新记忆
                if let Some(updates) = parsed.get("updates").and_then(|v| v.as_array()) {
                    for update in updates {
                        let old = update
                            .get("old_content")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let new = update
                            .get("new_content")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let imp_str = update
                            .get("importance")
                            .and_then(|v| v.as_str())
                            .unwrap_or("normal");
                        if old.is_empty() || new.is_empty() {
                            continue;
                        }
                        if !memory_content_passes(new) {
                            crate::mind::security::log_event(user_id, "memory_review", "rejected", new);
                            warn!(user_id, "memory: 审查更新的内容未通过记忆滤壳，跳过");
                            continue;
                        }
                        let importance = match imp_str {
                            "permanent" => Importance::Permanent,
                            "important" => Importance::Important,
                            _ => Importance::Normal,
                        };
                        if let Some(entry) =
                            memory.entries.iter_mut().find(|e| !matches!(e.lifecycle, super::store::MemoryLifecycle::Protected | super::store::MemoryLifecycle::Frozen | super::store::MemoryLifecycle::Trashed) && e.content.contains(old))
                        {
                            super::ops_log::record(
                                "review_update",
                                user_id,
                                0,
                                old,
                                imp_str,
                                &format!("updated: {} -> {}", old, new),
                            );
                            entry.content = new.to_string();
                            entry.importance = importance;
                        }
                    }
                }

                // 添加新记忆
                if let Some(adds) = parsed.get("adds").and_then(|v| v.as_array()) {
                    for item in adds {
                        let content = item.get("content").and_then(|v| v.as_str()).unwrap_or("");
                        let imp_str = item
                            .get("importance")
                            .and_then(|v| v.as_str())
                            .unwrap_or("normal");
                        if content.is_empty() {
                            continue;
                        }
                        if !memory_content_passes(content) {
                            crate::mind::security::log_event(user_id, "memory_review", "rejected", content);
                            warn!(user_id, "memory: 审查新增的记忆未通过记忆滤壳，跳过");
                            continue;
                        }
                        let importance = match imp_str {
                            "permanent" => Importance::Permanent,
                            "important" => Importance::Important,
                            _ => Importance::Normal,
                        };
                        if !memory.entries.iter().any(|e| same_memory_content(&e.content, content)) {
                            super::ops_log::record(
                                "review_add",
                                user_id,
                                0,
                                content,
                                imp_str,
                                "AI review: added new memory",
                            );
                            let now = crate::util::now_secs();
                            memory.entries.push(MemoryEntry::new(content, importance, now, None));
                        }
                    }
                }

                });
                if let Err(error) = persisted {
                    warn!(user_id, %error, "memory: review changes were not persisted");
                }

                debug!(user_id, action, "memory: review completed");
            }
            Err(e) => {
                debug!(user_id, error = %e, "memory: review AI error");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_tail_keeps_chronological_order() {
        let history = vec![
            ("user".to_string(), "一".to_string()),
            ("assistant".to_string(), "二".to_string()),
            ("user".to_string(), "三".to_string()),
        ];
        let tail: Vec<&str> = recent_tail(&history, 2)
            .iter()
            .map(|(_, content)| content.as_str())
            .collect();
        assert_eq!(tail, vec!["二", "三"]);
        assert_eq!(recent_tail(&history, 10).len(), 3);
        assert!(recent_tail(&history, 0).is_empty());
    }
}
