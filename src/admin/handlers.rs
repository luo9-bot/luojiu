use super::http::{Method, Response};
use tracing::warn;

use crate::config;

pub(crate) fn handle_extensions(
    method: &Method,
    segs: &[&str],
    body: &[u8],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match (method, segs.first().copied()) {
        (Method::Get, None) => {
            ok(serde_json::to_value(crate::extension::snapshot()).unwrap_or_default())
        }
        (Method::Get, Some(id)) => crate::extension::snapshot()
            .extensions
            .into_iter()
            .find(|item| item.manifest.id == id)
            .map(|item| ok(serde_json::to_value(item).unwrap_or_default()))
            .unwrap_or_else(|| err(404, "extension not found")),
        (Method::Post, Some("market")) if segs.get(1) == Some(&"refresh") => {
            ok(serde_json::to_value(crate::extension::refresh_market()).unwrap_or_default())
        }
        (Method::Put, Some(id)) if segs.get(1) == Some(&"config") => {
            let value: serde_json::Value = match parse_json(body) {
                Ok(value) => value,
                Err(error) => return err(400, &error),
            };
            match crate::extension::set_config(id, value) {
                Ok(snapshot) => ok(serde_json::to_value(snapshot).unwrap_or_default()),
                Err(error) => err(404, &error),
            }
        }
        (Method::Post, Some(id)) if segs.get(1) == Some(&"toggle") => {
            let value: serde_json::Value = match parse_json(body) {
                Ok(value) => value,
                Err(error) => return err(400, &error),
            };
            let Some(enabled) = value.get("enabled").and_then(|value| value.as_bool()) else {
                return err(400, "enabled must be boolean");
            };
            match crate::extension::set_enabled(id, enabled) {
                Ok(snapshot) => ok(serde_json::to_value(snapshot).unwrap_or_default()),
                Err(error) => err(404, &error),
            }
        }
        _ => err(405, "method not allowed"),
    }
}


use super::backup;
use super::{err, ok, parse_json};

// ── 仪表盘统计 ────────────────────────────────────────────────

pub(crate) fn handle_dashboard() -> Response<std::io::Cursor<Vec<u8>>> {
    let user_ids = crate::memory::store::all_user_ids();
    let user_count = user_ids.len();
    let mut mem_count: usize = 0;
    for uid in &user_ids {
        mem_count += crate::memory::store::load_user_memory(*uid).entries.len();
    }

    let (_, sticker_registered) = crate::sticker::get_stats();
    let emotion_count = crate::emotion::user_count();

    ok(serde_json::json!({
        "memory_users": user_count,
        "memory_entries": mem_count,
        "sticker_count": sticker_registered,
        "emotion_users": emotion_count,
        "active_groups": crate::get_active_groups().len(),
        "active_users": crate::get_active_users().len(),
    }))
}

// ── Growth Lab: Phase A observation dashboard ───────────────────

/// Read the bounded tail of the observation log and return aggregate counters.
/// No conversation text or identity fields are present in this dataset.
pub(crate) fn handle_growth_lab(method: &Method) -> Response<std::io::Cursor<Vec<u8>>> {
    if *method != Method::Get {
        return err(405, "method not allowed");
    }
    ok(crate::mind::growth_lab::report())
}

// ── Handler: 黑名单 ──────────────────────────────────────────

pub(crate) fn handle_blocklist(
    method: &Method,
    segs: &[&str],
    body: &[u8],
) -> Response<std::io::Cursor<Vec<u8>>> {
    // 运行时黑名单由进程级门禁状态持有（`crate::get_blacklist`），
    // 落盘是它的快照。这里不再自己读写 blocklist.json——第二条写路径
    // 会让主循环看到的内存集合与文件不一致。
    match method {
        Method::Get => {
            let runtime = crate::get_blacklist();
            let from_config = config::get().blacklist.clone();
            ok(serde_json::json!({
                // 只返回当前真正生效的运行时名单。把配置名单再次拼回这里会
                // 让 DELETE 成功后前端刷新仍看见同一个账号。
                "blocked": runtime.clone(),
                "from_runtime": runtime,
                "from_config": from_config,
            }))
        }
        Method::Post => {
            if segs.first() == Some(&"apply-config") {
                let configured = config::get().blacklist;
                let current = crate::get_blacklist();
                backup::before_modify("blocklist");
                for uid in current {
                    if !configured.contains(&uid) {
                        crate::set_blacklisted(crate::db::Actor::Admin, uid, false);
                    }
                }
                for uid in &configured {
                    crate::set_blacklisted(crate::db::Actor::Admin, *uid, true);
                }
                return ok(serde_json::json!({"ok": true, "blocked": configured}));
            }
            let body_val: serde_json::Value = match parse_json(body) {
                Ok(v) => v,
                Err(e) => return err(400, &e),
            };
            let uid = match body_val.get("user_id").and_then(|v| v.as_u64()) {
                Some(u) => u,
                None => return err(400, "user_id required"),
            };
            backup::before_modify("blocklist");
            crate::set_blacklisted(crate::db::Actor::Admin, uid, true);
            if let Err(error) = config::update_blacklist_user(uid, true) {
                warn!(%error, user_id = uid, "admin: 黑名单配置同步失败");
                return err(500, &format!("黑名单已生效，但配置保存失败: {error}"));
            }
            ok(serde_json::json!({"ok": true}))
        }
        Method::Delete => {
            let uid: u64 = match segs.first().and_then(|s| s.parse().ok()) {
                Some(u) => u,
                None => return err(400, "user_id required"),
            };
            backup::before_modify("blocklist");
            crate::set_blacklisted(crate::db::Actor::Admin, uid, false);
            if let Err(error) = config::update_blacklist_user(uid, false) {
                warn!(%error, user_id = uid, "admin: 黑名单配置同步失败");
                return err(500, &format!("黑名单已移除，但配置保存失败: {error}"));
            }
            ok(serde_json::json!({"ok": true}))
        }
        _ => err(405, "method not allowed"),
    }
}

// ── Handler: 归档 ──────────────────────────────────────────────

pub(crate) fn handle_archive() -> Response<std::io::Cursor<Vec<u8>>> {
    let path = config::data_dir().join("archive.json");
    let data = std::fs::read_to_string(&path).unwrap_or_else(|_| "{}".into());
    let store: serde_json::Value = serde_json::from_str(&data)
        .unwrap_or(serde_json::json!({"working_memory": [], "long_term": []}));
    ok(store)
}

// ── Handler: 备份 ──────────────────────────────────────────────

pub(crate) fn handle_backups(
    method: &Method,
    segs: &[&str],
    body: &[u8],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match method {
        Method::Get => match segs.first() {
            Some(data_type) => match backup::list(data_type) {
                Ok(value) => ok(value),
                Err(error) => err(400, &error),
            },
            None => ok(backup::list_all_types()),
        },
        Method::Post => {
            let body_val: serde_json::Value = match parse_json(body) {
                Ok(v) => v,
                Err(e) => return err(400, &e),
            };
            let action = body_val
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let data_type = body_val
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            // create 之外的动作用文件名定位具体一份备份
            let filename = body_val.get("filename").and_then(|v| v.as_str());
            let outcome = match (action, filename) {
                ("create", _) => backup::create_for(data_type),
                ("restore", Some(filename)) => backup::restore(data_type, filename),
                ("delete", Some(filename)) => backup::remove(data_type, filename),
                ("restore" | "delete", None) => return err(400, "filename required"),
                _ => return err(400, "unknown action: use create, restore, or delete"),
            };
            match outcome {
                Ok(()) => ok(serde_json::json!({"ok": true})),
                Err(error) => err(400, &error),
            }
        }
        _ => err(405, "method not allowed"),
    }
}

// ── 配额追踪 ────────────────────────────────────────────────────

pub(crate) fn handle_quota(method: &Method, segs: &[&str]) -> Response<std::io::Cursor<Vec<u8>>> {
    if *method != Method::Get {
        return err(405, "method not allowed");
    }
    if !segs.is_empty() {
        return err(404, "not found");
    }
    // API quota 配置
    let cfg = &config::get().quota;
    ok(serde_json::json!({
        "enabled": cfg.enabled,
        "segment_minutes": cfg.segment_minutes,
        "segments": cfg.segments,
    }))
}

// ── 防注入状态管理 ────────────────────────────────────────────────

pub(crate) fn handle_anti_injection(
    method: &Method,
    segs: &[&str],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match method {
        Method::Get => {
            // GET /api/anti-injection/users - 获取所有用户风险状态
            if segs.first() == Some(&"users") {
                let users = crate::anti_injection::get_all_user_statuses();
                return ok(serde_json::json!({"users": users}));
            }
            // GET /api/anti-injection/:user_id - 获取特定用户状态
            if let Some(&user_id_str) = segs.first()
                && let Ok(user_id) = user_id_str.parse::<u64>()
            {
                let status = crate::anti_injection::get_user_status(user_id);
                let reputation = crate::anti_injection::get_reputation(user_id);
                let violation_count = crate::anti_injection::get_violation_count(user_id);
                let vision_disabled = crate::anti_injection::is_vision_disabled(user_id);
                let banned = crate::anti_injection::is_banned(user_id);
                let silent_banned = crate::anti_injection::is_silent_banned(user_id);
                let exempt = crate::anti_injection::is_restriction_exempt(user_id);
                let penalty = crate::anti_injection::get_penalty_multiplier(user_id);

                return ok(serde_json::json!({
                    "user_id": user_id,
                    "status": status,
                    "reputation": reputation,
                    "violation_count": violation_count,
                    "vision_disabled": vision_disabled,
                    "banned": banned,
                    "silent_banned": silent_banned,
                    "exempt": exempt,
                    "penalty_multiplier": penalty,
                }));
            }

            // 返回配置信息
            let cfg = &config::get().anti_injection;
            ok(serde_json::json!({
                "config": {
                    "input": {
                        "sensitive_action": cfg.input.sensitive_action,
                    },
                    "output": {
                        "action": cfg.output.action,
                    },
                    "behavior": {
                        "rate_limit": cfg.behavior.rate_limit,
                        "max_messages_per_minute": cfg.behavior.max_messages_per_minute,
                        "max_messages_per_hour": cfg.behavior.max_messages_per_hour,
                        "reputation_threshold": cfg.behavior.reputation_threshold,
                        "auto_ban": cfg.behavior.auto_ban,
                        "auto_ban_threshold": cfg.behavior.auto_ban_threshold,
                    }
                },
                "note": "关键词过滤、注入模式检测、编码绕过检测、色情/暴力/违法内容检测、输出检测始终强制开启"
            }))
        }
        Method::Post => {
            // POST /api/anti-injection/{user_id}/{action}
            if segs.len() < 2 {
                return err(400, "path required: /api/anti-injection/{user_id}/{action}");
            }
            let user_id = match segs[0].parse::<u64>() {
                Ok(u) => u,
                Err(_) => return err(400, "invalid user_id"),
            };
            let action = segs[1];

            match action {
                "unban" => {
                    crate::anti_injection::unban_user(user_id);
                    crate::mind::security::log_event(user_id, "admin", "released", "解除自动限制");
                    if let Err(error) = crate::db::db().record_audit(
                        crate::db::Actor::Admin,
                        "anti_injection_unban",
                        &format!("user={user_id}"),
                    ) {
                        warn!(%error, user_id, "admin: 解封审计写入失败");
                    }
                    ok(
                        serde_json::json!({"success": true, "message": format!("用户{}已解除自动限制", user_id)}),
                    )
                }
                "enable-vision" => {
                    crate::anti_injection::enable_vision(user_id);
                    ok(
                        serde_json::json!({"success": true, "message": format!("用户{}识图已启用", user_id)}),
                    )
                }
                "reset-reputation" => {
                    crate::anti_injection::reset_reputation(user_id);
                    ok(
                        serde_json::json!({"success": true, "message": format!("用户{}信誉已重置", user_id)}),
                    )
                }
                _ => err(404, "unknown action"),
            }
        }
        _ => err(405, "method not allowed"),
    }
}

// ── 分析 / 审计数据 ──────────────────────────────────────────

pub(crate) fn handle_analytics() -> Response<std::io::Cursor<Vec<u8>>> {
    ok(crate::tracking::summary())
}

/// Turn 契约影子观测：最近 24 小时的分布
///
/// 这是"要不要把「文本即发言」换成严格 `Turn` tagged union"的决策依据——
/// 看 `failure_rate`：它就是在当前流量下，严格契约会失败的比例。
pub(crate) fn handle_turn_shadow() -> Response<std::io::Cursor<Vec<u8>>> {
    ok(crate::ai::shadow::report(24 * 3600).to_json())
}

/// 后台操作审计：最近 100 条"谁在什么时候改了什么"
///
/// 审计表此前**只写不读**——写入方（[`crate::db::Db::record_audit`]）在，
/// 读方没有出口，只有它自己的单元测试读过。没有读方的审计回答不了它本来
/// 要回答的问题，所以补上这个出口而不是删掉读方。
pub(crate) fn handle_audit() -> Response<std::io::Cursor<Vec<u8>>> {
    const PAGE_SIZE: usize = 100;

    match crate::db::db().recent_audit(PAGE_SIZE) {
        Ok(entries) => {
            let items: Vec<serde_json::Value> = entries
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "actor": entry.actor,
                        "command": entry.command,
                        "detail": entry.detail,
                        "created_at": entry.created_at,
                    })
                })
                .collect();
            ok(serde_json::json!({ "entries": items }))
        }
        Err(error) => err(500, &format!("读取审计失败: {error}")),
    }
}

// ── 日程计划 ──────────────────────────────────────────────────

pub(crate) fn handle_schedule(method: &Method) -> Response<std::io::Cursor<Vec<u8>>> {
    if *method != Method::Get {
        return err(405, "method not allowed");
    }

    // GET: 返回计划数据
    //
    // 这里**绝不能**调用会写状态的推动逻辑：早先版本在 GET 里调了
    // `check_plan_push()`（它会把当天内容标记成"已推送"），于是每打开
    // 一次日程页面就替她消耗掉一次推动，bot 再也收不到。
    let mut timeframes = serde_json::Map::new();
    for timeframe in crate::schedule::Timeframe::ALL {
        let plan = crate::schedule::plan_of(timeframe);
        let total = plan.items.len();
        let done = plan.items.iter().filter(|i| i.completed).count();
        let key = match timeframe {
            crate::schedule::Timeframe::Day => "day",
            crate::schedule::Timeframe::Week => "week",
            crate::schedule::Timeframe::Month => "month",
        };
        timeframes.insert(
            key.to_string(),
            serde_json::json!({
                "label": timeframe.label(),
                "period": plan.period,
                "items": plan.items,
                "total": total,
                "done": done,
                "reflection": plan.reflection,
            }),
        );
    }

    ok(serde_json::json!({
        "timeframes": timeframes,
        "history": crate::schedule::push_history(),
    }))
}

// ── 对话管理 ──────────────────────────────────────────────────

pub(crate) fn handle_conversations(
    method: &Method,
    segs: &[&str],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match method {
        Method::Get => {
            // GET /api/conversations -- 列出所有活跃群聊和私聊
            let groups = crate::get_active_groups();
            let users = crate::get_active_users();
            let private_user_details: Vec<serde_json::Value> = users
                .iter()
                .map(|&user_id| {
                    serde_json::json!({
                        "user_id": user_id,
                        "display_name": crate::person_info::get_display_name(user_id, 0),
                    })
                })
                .collect();
            ok(serde_json::json!({
                "groups": groups,
                "private_users": users,
                "private_user_details": private_user_details,
            }))
        }
        Method::Post => {
            // POST /api/conversations/group/{id}/enable
            // POST /api/conversations/group/{id}/disable
            // POST /api/conversations/private/{id}/enable
            // POST /api/conversations/private/{id}/disable
            if segs.len() < 3 {
                return err(
                    400,
                    "path: /api/conversations/{group|private}/{id}/{enable|disable}",
                );
            }
            let kind = segs[0];
            let id: u64 = match segs[1].parse() {
                Ok(v) => v,
                Err(_) => return err(400, "invalid id"),
            };
            let enable = match segs[2] {
                "enable" => true,
                "disable" => false,
                _ => return err(400, "action must be enable or disable"),
            };

            let changed = match kind {
                "group" => crate::toggle_group_chat(crate::db::Actor::Admin, id, enable),
                "private" => crate::toggle_private_chat(crate::db::Actor::Admin, id, enable),
                _ => return err(400, "kind must be group or private"),
            };

            let action = if enable { "开启" } else { "关闭" };
            let target = if kind == "group" {
                format!("群{}", id)
            } else {
                format!("用户{}", id)
            };
            ok(serde_json::json!({
                "ok": true,
                "changed": changed,
                "message": if changed { format!("已{}{}", action, target) } else { format!("{}已处于{}状态", target, action) }
            }))
        }
        _ => err(405, "method not allowed"),
    }
}

// ── Handler: 内存操作日志 ──────────────────────────────────────────

pub(crate) fn handle_memory_ops_log(
    method: &Method,
    segs: &[&str],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match method {
        Method::Get => {
            let limit = segs
                .first()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(500);
            let logs = crate::memory::ops_log::get_logs(Some(limit));
            ok(serde_json::json!({ "entries": logs, "total": logs.len() }))
        }
        Method::Post => {
            if segs.first() == Some(&"clear") {
                crate::memory::ops_log::clear();
                return ok(serde_json::json!({"ok": true, "message": "日志已清空"}));
            }
            err(400, "use /api/memory-ops-log/clear to clear")
        }
        _ => err(405, "method not allowed"),
    }
}
