//! 记忆与工作记忆 API：记忆条目的读 / 增 / 删、工作记忆按群视图

use super::http::{Method, Response};

use super::{attach_headers, err, ok, parse_json};

// ── Handler: 用户记忆（读写 memory/users/{uid}.json 存储）──────

/// 组装全部用户记忆（前端数据形状：{users: {uid: {entries: [...]}}}）
fn memory_store_json() -> serde_json::Value {
    let mut users = serde_json::Map::new();
    for uid in crate::memory::store::all_user_ids() {
        let mem = crate::memory::store::load_user_memory(uid);
        users.insert(
            uid.to_string(),
            serde_json::to_value(&mem).unwrap_or_default(),
        );
    }
    serde_json::json!({ "users": users })
}

fn parse_importance(
    value: Option<&serde_json::Value>,
) -> Result<crate::memory::store::Importance, ()> {
    match value {
        Some(v) if !v.is_null() => serde_json::from_value(v.clone()).map_err(|_| ()),
        _ => Ok(crate::memory::store::Importance::Normal),
    }
}

pub(crate) fn handle_memory(
    method: &Method,
    segs: &[&str],
    body: &[u8],
) -> Response<std::io::Cursor<Vec<u8>>> {
    use crate::memory::store::{self, MemoryEntry};

    // GET /api/memory/export -> 导出全部
    if *method == Method::Get && segs.first() == Some(&"export") {
        let data = serde_json::to_string(&memory_store_json()).unwrap_or_default();
        return attach_headers(
            Response::from_string(data),
            &[
                ("Content-Type", "application/json; charset=utf-8"),
                (
                    "Content-Disposition",
                    "attachment; filename=\"memory_export.json\"",
                ),
            ],
        );
    }

    match method {
        Method::Get => {
            if segs.get(1) == Some(&"trash") {
                let Some(uid) = segs.first().and_then(|s| s.parse::<u64>().ok()) else { return err(400, "invalid user_id"); };
                let mem = store::load_user_memory(uid);
                let entries: Vec<_> = mem.entries.iter().enumerate().filter(|(_, e)| e.lifecycle == store::MemoryLifecycle::Trashed).map(|(index, entry)| serde_json::json!({"index": index, "entry": entry})).collect();
                return ok(serde_json::json!({"user_id": uid.to_string(), "entries": entries}));
            }
            // /api/memory -> 完整 store
            // /api/memory/{user_id} -> 单用户
            match segs.first().and_then(|s| s.parse::<u64>().ok()) {
                Some(uid) => {
                    let mem = store::load_user_memory(uid);
                    ok(serde_json::json!({
                        "user_id": uid.to_string(),
                        "entries": serde_json::to_value(&mem).unwrap_or_default()
                    }))
                }
                None => ok(memory_store_json()),
            }
        }
        Method::Post => {
            let Some(uid) = segs.first().and_then(|s| s.parse::<u64>().ok()) else {
                return err(400, "invalid user_id");
            };
            if let Some(index) = segs.get(1).and_then(|s| s.parse::<usize>().ok()) {
                let action = match parse_json::<serde_json::Value>(body) { Ok(value) => value.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string(), Err(error) => return err(400, &error) };
                return match crate::memory::change_lifecycle(uid, index, &action) { Ok(message) => ok(serde_json::json!({"ok": true, "message": message})), Err(message) => err(400, message) };
            }
            let body_val: serde_json::Value = match parse_json(body) {
                Ok(v) => v,
                Err(e) => return err(400, &e),
            };
            let Some(content) = body_val
                .get("content")
                .and_then(|v| v.as_str())
                .filter(|c| !c.is_empty())
            else {
                return err(400, "content required");
            };
            let importance = match parse_importance(body_val.get("importance")) {
                Ok(i) => i,
                Err(_) => return err(400, "invalid importance"),
            };
            let now = crate::util::now_secs();
            match store::update_user_memory(uid, |mem| {
                mem.entries.push(MemoryEntry::new(content, importance, now, None));
            }) {
                Ok(()) => ok(serde_json::json!({"ok": true})),
                Err(error) => err(500, &error),
            }
        }
        Method::Delete => {
            let Some(uid) = segs.first().and_then(|s| s.parse::<u64>().ok()) else {
                return err(400, "invalid user_id");
            };
            let Some(idx) = segs.get(1).and_then(|s| s.parse::<usize>().ok()) else {
                return err(400, "index required");
            };
            match store::update_user_memory(uid, |mem| {
                if idx < mem.entries.len() {
                    mem.entries.remove(idx);
                    true
                } else {
                    false
                }
            }) {
                Ok(true) => ok(serde_json::json!({"ok": true})),
                Ok(false) => err(404, "index out of range"),
                Err(error) => err(500, &error),
            }
        }
        _ => err(405, "method not allowed"),
    }
}

// ── Handler: 工作记忆 ──────────────────────────────────────────

pub(crate) fn handle_working_memory(
    method: &Method,
    segs: &[&str],
    _body: &[u8],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match method {
        Method::Get => {
            // 工作记忆已迁入状态库：读旧文件只会拿到过期内容
            let db = crate::db::db();
            if let Some(gid) = segs.first() {
                let group_id: u64 = match gid.parse() {
                    Ok(id) => id,
                    Err(_) => return err(400, "invalid group_id"),
                };
                let entries = match db.working_memory_of_group(group_id) {
                    Ok(rows) => rows
                        .into_iter()
                        .map(|row| {
                            serde_json::json!({
                                "id": row.id,
                                "user_id": row.user_id,
                                "content": row.content,
                                "timestamp": row.created_at,
                                "bot_replied": row.bot_replied,
                            })
                        })
                        .collect::<Vec<_>>(),
                    Err(error) => return err(500, &format!("读取工作记忆失败: {error}")),
                };
                ok(serde_json::json!({"group_id": gid, "entries": entries}))
            } else {
                // 保持前端既有形状：{ "groups": { "<gid>": { "entries": [...] } } }
                let groups = match db.working_memory_groups() {
                    Ok(groups) => groups,
                    Err(error) => return err(500, &format!("读取工作记忆失败: {error}")),
                };
                let mut view = serde_json::Map::new();
                for (group_id, rows) in groups {
                    let entries: Vec<serde_json::Value> = rows
                        .into_iter()
                        .map(|row| {
                            serde_json::json!({
                                "id": row.id,
                                "user_id": row.user_id,
                                "content": row.content,
                                "timestamp": row.created_at,
                                "bot_replied": row.bot_replied,
                            })
                        })
                        .collect();
                    view.insert(
                        group_id.to_string(),
                        serde_json::json!({ "entries": entries }),
                    );
                }
                ok(serde_json::json!({ "groups": view }))
            }
        }
        _ => err(405, "method not allowed"),
    }
}

