//! 全量清理旧数据接口：登记、查看与取消（实际搬移在下次插件启动早期执行）

use super::http::{Method, Response};
use crate::data_wipe;

pub(crate) fn handle_data_wipe(method: &Method, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let dir = crate::config::data_dir();
    match method {
        Method::Get => super::ok(data_wipe::overview(dir)),
        Method::Post => {
            let value: serde_json::Value = if body.is_empty() {
                serde_json::json!({})
            } else {
                match super::parse_json(body) {
                    Ok(value) => value,
                    Err(error) => return super::err(400, &error),
                }
            };
            let keep_stickers = value
                .get("keep_stickers")
                .and_then(|value| value.as_bool())
                .unwrap_or(true);
            match data_wipe::request_pending(dir, keep_stickers, crate::util::now_secs()) {
                Ok(pending) => super::ok(serde_json::json!({"ok": true, "pending": pending})),
                Err(error) => super::err(500, &error),
            }
        }
        Method::Delete => match data_wipe::cancel_pending(dir) {
            Ok(canceled) => super::ok(serde_json::json!({"ok": true, "canceled": canceled})),
            Err(error) => super::err(500, &error),
        },
        _ => super::err(405, "method not allowed"),
    }
}
