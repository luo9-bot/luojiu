//! 管理台"提醒"：分页台账与精确删除
//!
//! 与 `commitments_api` 的只读不同，这里允许**删除**：提醒是用户委托的定时
//! 广播，运营需要在刷屏或误记时立刻停掉。删除只作用于"未到点"的行，
//! 已投递的历史保留（回答"昨天那条到底发了没有"）。
//!
//! 列表一律**服务端分页**：提醒会随重复规则长期累积，不能把整表拉进浏览器。
//!
//! 行尾：LF。

use super::http::{Method, Response};
use tracing::warn;

use super::{err, ok};

/// 默认每页条数
const DEFAULT_PAGE: usize = 20;
/// 每页上限：再大就不再是"翻着看"，而是导出了
const MAX_PAGE: usize = 100;

/// `GET /api/reminders?kind=pending|fired&offset=&limit=&q=`：分页台账
///
/// `DELETE /api/reminders/{id}`：按 id 取消一条
/// `DELETE /api/reminders`：清空全部未到点
pub(crate) fn handle_reminders(
    method: &Method,
    segs: &[&str],
    url: &str,
) -> Response<std::io::Cursor<Vec<u8>>> {
    match (method, segs.first().copied()) {
        (Method::Get, None) => {
            let kind = if query_param(url, "kind") == Some("fired") {
                "fired"
            } else {
                "pending"
            };
            let offset = query_param(url, "offset")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            let limit = query_param(url, "limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(DEFAULT_PAGE)
                .clamp(1, MAX_PAGE);
            let query = percent_decode(query_param(url, "q").unwrap_or(""));
            let (items, total) = if kind == "fired" {
                (
                    crate::db::db().fired_reminders_page(offset, limit, &query),
                    crate::db::db().fired_reminders_count(&query),
                )
            } else {
                (
                    crate::db::db().pending_reminders_page(offset, limit, &query),
                    crate::db::db().pending_reminders_count(&query),
                )
            };
            // 两个总数（不受搜索影响）给页面顶部的计数卡用
            let counts = serde_json::json!({
                "pending": crate::db::db().pending_reminders_count("").unwrap_or(0),
                "fired": crate::db::db().fired_reminders_count("").unwrap_or(0),
            });
            match (items, total) {
                (Ok(items), Ok(total)) => ok(serde_json::json!({
                    "kind": kind,
                    "offset": offset,
                    "limit": limit,
                    "total": total,
                    "counts": counts,
                    "items": items
                        .iter()
                        .map(crate::reminder::row_json)
                        .collect::<Vec<_>>(),
                })),
                (Err(error), _) | (_, Err(error)) => {
                    warn!(%error, "reminder: 台账读取失败");
                    err(500, "提醒台账读取失败")
                }
            }
        }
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

/// 取查询参数（不处理 `+`，前端用 `encodeURIComponent` 编码）
fn query_param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key).then_some(value)
    })
}

/// 百分号解码：中文搜索词在 URL 里是 `%E5%90%83...`
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_methods() {
        for method in [Method::Post, Method::Put] {
            assert_eq!(
                handle_reminders(&method, &[], "/api/reminders").status_code().0,
                405
            );
        }
    }

    #[test]
    fn delete_without_id_clears_all_and_is_allowed() {
        let response = handle_reminders(&Method::Delete, &[], "/api/reminders");
        assert_eq!(response.status_code().0, 200);
    }

    #[test]
    fn non_numeric_id_is_a_client_error() {
        let response = handle_reminders(&Method::Delete, &["abc"], "/api/reminders/abc");
        assert_eq!(response.status_code().0, 400);
    }

    #[test]
    fn query_params_and_utf8_search_are_decoded() {
        let url = "/api/reminders?kind=fired&offset=40&limit=20&q=%E5%90%83%E8%8D%AF";
        assert_eq!(query_param(url, "kind"), Some("fired"));
        assert_eq!(query_param(url, "offset"), Some("40"));
        assert_eq!(query_param(url, "missing"), None);
        assert_eq!(percent_decode("%E5%90%83%E8%8D%AF"), "吃药");
        // 非法转义原样保留，不 panic
        assert_eq!(percent_decode("100%"), "100%");
    }
}
