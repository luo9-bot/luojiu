//! 管理台"提醒"：未到点的倒计时台账与精确删除
//!
//! 与 `commitments_api` 的只读不同，这里允许**删除**：提醒是用户委托的定时
//! 广播，运营需要在刷屏或误记时立刻停掉。删除只作用于"未到点"的行，
//! 已投递的历史保留（回答"昨天那条到底发了没有"）。
//!
//! 行尾：LF。

use tiny_http::{Method, Response};

use super::{err, ok};

/// `GET /api/reminders`：未到点 + 最近投递 + 计数
/// `DELETE /api/reminders/{id}`：按 id 取消一条
/// `DELETE /api/reminders`：清空全部未到点
pub(crate) fn handle_reminders(
    method: &Method,
    segs: &[&str],
) -> Response<std::io::Cursor<Vec<u8>>> {
    match (method, segs.first().copied()) {
        (Method::Get, None) => ok(crate::reminder::snapshot()),
        (Method::Delete, None) => {
            let cancelled = crate::reminder::admin_clear();
            ok(serde_json::json!({ "ok": true, "cancelled": cancelled }))
        }
        (Method::Delete, Some(id)) => {
            let Ok(id) = id.parse::<i64>() else {
                return err(400, "id must be an integer");
            };
            match crate::reminder::cancel_by_id(id) {
                Ok(true) => ok(serde_json::json!({ "ok": true, "cancelled": 1 })),
                Ok(false) => err(404, "reminder not found"),
                Err(reason) => err(500, &reason),
            }
        }
        _ => err(405, "method not allowed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_methods() {
        for method in [Method::Post, Method::Put] {
            assert_eq!(
                handle_reminders(&method, &[]).status_code().0,
                405
            );
        }
    }

    #[test]
    fn delete_without_id_clears_all_and_is_allowed() {
        // 清空是管理台的主操作：DELETE 集合本身合法（不是 405）
        let response = handle_reminders(&Method::Delete, &[]);
        assert_eq!(response.status_code().0, 200);
    }

    #[test]
    fn non_numeric_id_is_a_client_error() {
        let response = handle_reminders(&Method::Delete, &["abc"]);
        assert_eq!(response.status_code().0, 400);
    }
}
