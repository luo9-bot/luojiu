//! 管理台"她答应过的事"：把 `personal_tasks.json` 读成台账
//!
//! 从 `handlers.rs` 独立成模块（2026-12-05）：这里只做"读盘 → 组装 JSON"，
//! 不写盘、不调模型、不向 1ms 主循环借线程，全部在 admin 线程内完成。
//!
//! 只读的理由：答应什么、做没做完是**她自己的事**，运营能看但不替她决定；
//! 需要推进时她在对话里自己用工具改，管理台不提供第二套写入口。

use super::http::{Method, Response};

use super::{err, ok};

/// `GET /api/commitments`：全部承诺事项 + 按状态计数
///
/// 未了结的排在前面，`overdue` 表示"等对方回应且已到该跟进的时间"。
pub(crate) fn handle_commitments(method: &Method) -> Response<std::io::Cursor<Vec<u8>>> {
    if *method != Method::Get {
        return err(405, "method not allowed");
    }
    ok(crate::personal_tasks::snapshot())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只接受 GET：写动词在碰配置与磁盘之前就返回 405，而不是悄悄当成查询
    #[test]
    fn rejects_write_methods() {
        for method in [Method::Post, Method::Put, Method::Delete] {
            let response = handle_commitments(&method);
            assert_eq!(response.status_code().0, 405);
        }
    }
}
