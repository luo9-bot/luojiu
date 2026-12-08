//! 管理台"提醒"：用户委托的到点提醒台账（只读）
//!
//! 与 `commitments_api` 同一形状：只做"读库 → 组装 JSON"，不写库、
//! 不向 1ms 主循环借线程，全部在 admin 线程内完成。
//!
//! 只读的理由：提醒是用户写下的委托，运营能看见"有哪些、什么时候到点"，
//! 但取消与否由用户自己在会话里决定（`取消提醒`），管理台不提供第二套写入口。
//!
//! 行尾：LF。

use tiny_http::{Method, Response};

use super::{err, ok};

/// `GET /api/reminders`：未到点的提醒 + 最近投递过的 + 计数
pub(crate) fn handle_reminders(method: &Method) -> Response<std::io::Cursor<Vec<u8>>> {
    if *method != Method::Get {
        return err(405, "method not allowed");
    }
    ok(crate::reminder::snapshot())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只接受 GET：写动词在碰状态库之前就返回 405，而不是悄悄当成查询
    #[test]
    fn rejects_write_methods() {
        for method in [Method::Post, Method::Put, Method::Delete] {
            assert_eq!(handle_reminders(&method).status_code().0, 405);
        }
    }
}
