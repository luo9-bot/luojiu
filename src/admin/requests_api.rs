//! 管理台「申请」：好友申请与群邀请的待处理台账
//!
//! 只读列表 + 两个决定动作。台账里不返回 `flag`——那是 NapCat 的一次性凭据，
//! 浏览器没有理由拿到它；决定由后端按 id 查回那条申请再调接口。

use super::http::{Method, Response};

use super::{err, ok};

/// `GET /api/requests`：台账（待处理与已处理，新在前）
/// `POST /api/requests/{id}/approve` / `POST /api/requests/{id}/reject`：做决定
pub(crate) fn handle_requests(
    method: &Method,
    segs: &[&str],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match (method, segs) {
        (Method::Get, []) => {
            let items = crate::request::list();
            ok(serde_json::json!({
                "pending": crate::request::pending_count(),
                "items": items.iter().map(row).collect::<Vec<_>>(),
            }))
        }
        (Method::Post, [id, action]) => {
            let Ok(id) = id.parse::<u64>() else {
                return err(400, "id 必须是整数");
            };
            let approve = match *action {
                "approve" => true,
                "reject" => false,
                _ => return err(400, "动作只能是 approve 或 reject"),
            };
            match crate::request::decide(id, approve) {
                Ok(()) => ok(serde_json::json!({"ok": true, "submitted": true})),
                Err(reason) => err(400, &reason),
            }
        }
        _ => err(405, "method not allowed"),
    }
}

/// 一条申请给页面的形态：不包含 `flag`
fn row(entry: &crate::request::Entry) -> serde_json::Value {
    serde_json::json!({
        "id": entry.id,
        "kind": entry.kind.key(),
        "user_id": entry.user_id,
        "group_id": entry.group_id,
        "comment": entry.comment,
        "at": entry.at,
        "state": entry.state.key(),
        "decided_at": entry.decided_at,
    })
}
