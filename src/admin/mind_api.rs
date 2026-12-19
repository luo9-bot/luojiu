//! 心灵路由：意识流 / 日记 / 人物档案 / 社会世界 / 自我内核
//!
//! 从 `handlers.rs` 拆出：那一份文件曾经塞着 12 个领域，而这里是唯一一块
//! 以 `crate::mind` 为唯一后端的路由。

use super::http::{Method, Response};

use super::{err, ok, parse_json};

fn stream_event_json(event: &crate::mind::StreamEvent) -> serde_json::Value {
    let mut value = serde_json::json!({
        "kind": event.kind,
        "content": event.content,
        "time": event.time,
        "about": event.about,
    });
    if let Some(recall) = &event.recall {
        value["recall"] = serde_json::json!({
            "id": recall.id,
            "source": recall.source,
            "completed": crate::mind::recall::is_completed(&recall.id),
            "completed_at": crate::mind::recall::completed_at(&recall.id),
        });
    }
    value
}

fn mind_now() -> serde_json::Value {
    let signals: Vec<serde_json::Value> = crate::mind::body_signals()
        .iter()
        .map(|s| serde_json::json!({"name": s.name, "level": s.level}))
        .collect();
    let loops: Vec<serde_json::Value> = crate::mind::wake::all()
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id, "kind": p.kind, "due_at": p.due_at,
                "reason": p.reason, "about_user": p.about_user,
                "target_group": p.target_group, "target_user": p.target_user,
            })
        })
        .collect();
    let recent_stream: Vec<serde_json::Value> = crate::mind::recent(2 * 3600, 20)
        .iter()
        .map(stream_event_json)
        .collect();
    let today = crate::util::ts_to_date_str(crate::util::now_secs());
    let diary_today = crate::mind::diary::recent(100)
        .iter()
        .filter(|e| e.date == today)
        .count();
    serde_json::json!({
        "night": crate::mind::is_night(),
        "body": signals,
        "loops": loops,
        "recent_stream": recent_stream,
        "diary_today": diary_today,
        "time": crate::util::now_formatted_cst(),
    })
}

/// 人工纠正她对某个人的称呼（WebUI「人物档案」）
///
/// 只接受 display_name / address：前者决定她认不认得，后者决定她怎么叫。
/// 字段缺失表示"这次不改"，两个都没给才是错误——避免一次空请求把名字抹掉。
fn update_person_identity(rest: &[&str], body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let Some(raw_uid) = rest.first() else {
        return err(400, "user id required");
    };
    let Ok(uid) = raw_uid.parse::<u64>() else {
        return err(400, "invalid user id");
    };
    if uid == 0 {
        return err(400, "invalid user id");
    }
    let value: serde_json::Value = match parse_json(body) {
        Ok(value) => value,
        Err(error) => return err(400, &error),
    };
    let display_name = value.get("display_name").and_then(|v| v.as_str());
    let address = value.get("address").and_then(|v| v.as_str());
    if display_name.is_none() && address.is_none() {
        return err(400, "display_name or address required");
    }
    let file = crate::mind::persons::update_identity(uid, display_name, address);
    ok(serde_json::json!({"user_id": uid, "file": file}))
}

/// 当前仍被自动限制的用户，附带平台侧称呼，后台可以直接认出是谁
fn restricted_users_json() -> Vec<serde_json::Value> {
    crate::anti_injection::get_restricted_user_statuses()
        .into_iter()
        .map(|mut user| {
            if let Some(user_id) = user.get("user_id").and_then(|value| value.as_u64())
                && let Some(name) = crate::person_info::get_display_name(user_id, 0)
            {
                user["display_name"] = serde_json::json!(name);
            }
            user
        })
        .collect()
}

pub(crate) fn handle_mind(
    method: &Method,
    segs: &[&str],
    body: &[u8],
) -> Response<std::io::Cursor<Vec<u8>>> {
    let section = segs.first().copied().unwrap_or("");
    let rest = &segs[1.min(segs.len())..];
    match (method, section) {
        (Method::Get, "now") => ok(mind_now()),
        (Method::Get, "stream") => match rest.first() {
            Some(date) => {
                let events: Vec<serde_json::Value> = crate::mind::stream::events_on_date(date)
                    .iter()
                    .map(stream_event_json)
                    .collect();
                ok(serde_json::json!({"date": date, "events": events}))
            }
            None => ok(serde_json::json!({"dates": crate::mind::stream::known_dates()})),
        },
        (Method::Get, "diary") => {
            let entries: Vec<serde_json::Value> = crate::mind::diary::recent(200)
                .iter()
                .map(|e| {
                    serde_json::json!({
                        "id": e.id, "date": e.date, "content": e.content,
                        "feeling": e.feeling, "about": e.about,
                    })
                })
                .collect();
            ok(serde_json::json!({"entries": entries}))
        }
        (Method::Get, "persons") => {
            let persons: Vec<serde_json::Value> = crate::mind::persons::all()
                .into_iter()
                .map(|(uid, file)| {
                    serde_json::json!({
                        "user_id": uid,
                        "file": file,
                        // 平台侧身份：运营用它核对"她认得的这个名字在平台上是谁"
                        "platform": crate::person_info::load_profile(uid),
                    })
                })
                .collect();
            ok(serde_json::json!({"persons": persons}))
        }
        (Method::Put, "persons") => update_person_identity(rest, body),
        (Method::Get, "security") => ok(serde_json::json!({
            "events": crate::mind::security::tail(300),
            "restricted_users": restricted_users_json(),
        })),
        (Method::Get, "social") => match rest.first() {
            Some(gid) => match gid.parse::<u64>() {
                Ok(group_id) => ok(serde_json::json!({
                    "group_id": group_id,
                    "state": crate::mind::social::state_for_admin(group_id),
                })),
                Err(_) => err(400, "invalid group_id"),
            },
            None => ok(serde_json::json!({
                "groups": crate::mind::social::known_group_ids(),
            })),
        },
        (Method::Get, "kernel") => match crate::mind::self_model::kernel() {
            Some(k) => ok(serde_json::json!({"kernel": k})),
            None => err(404, "kernel.json 不存在——先在 data/self/kernel.json 创建"),
        },
        _ => err(404, "not found"),
    }
}
