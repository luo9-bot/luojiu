mod backup;
mod commitments_api;
mod http;
mod config_api;
mod data_wipe_api;
mod emotion_api;
mod handlers;
mod humanity_api;
mod knowledge_api;
mod memory_api;
mod mind_api;
mod prompts_api;
mod query;
mod sticker_api;
mod log_api;
mod reminder_api;
mod requests_api;
mod ui;

use self::http::{Header, Method, Request, Response};
use tracing::{info, warn};

use crate::config;

// ── 工具函数 ────────────────────────────────────────────────────

/// 逐个附加响应头；非法头被跳过而不是 panic
///
/// 这里的名字与值都是编译期字面量、实际不可能非法，但 `Header::from_bytes`
/// 的签名是 `Result`，而 admin server 是**单线程**的：一次 panic 会让整个
/// 后台失效。跳过该头（并留痕）是更便宜的失败方式。
fn attach_headers(
    mut response: Response<std::io::Cursor<Vec<u8>>>,
    headers: &[(&'static str, &'static str)],
) -> Response<std::io::Cursor<Vec<u8>>> {
    for (name, value) in headers {
        match Header::from_bytes(name, value) {
            Ok(header) => response = response.with_header(header),
            Err(_) => warn!(name, value, "admin: 跳过非法响应头"),
        }
    }
    response
}

fn json_response(status: u16, body: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let body_str = body.to_string();
    attach_headers(
        Response::from_string(body_str).with_status_code(status),
        &[
            ("Content-Type", "application/json; charset=utf-8"),
            ("Access-Control-Allow-Origin", "*"),
            (
                "Access-Control-Allow-Headers",
                "Authorization, Content-Type",
            ),
            (
                "Access-Control-Allow-Methods",
                "GET, POST, PUT, DELETE, OPTIONS",
            ),
        ],
    )
}

fn ok(body: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    json_response(200, body)
}

fn err(status: u16, msg: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    json_response(status, serde_json::json!({"error": msg}))
}

fn read_body(request: &mut Request) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    request
        .as_reader()
        .read_to_end(&mut buf)
        .map_err(|e| format!("read body: {}", e))?;
    Ok(buf)
}

fn parse_json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|e| format!("parse json: {}", e))
}

fn check_auth(request: &Request) -> bool {
    let token = &config::get().admin.token;
    if token.is_empty() {
        return true;
    }
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().to_string().to_lowercase() == "authorization")
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
        .map(|t| t == token)
        .unwrap_or(false)
}

fn path_segments(path: &str) -> Vec<&str> {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect()
}

// 备份文件名的时间戳由 `admin::backup::stamp` 生成：它是唯一的调用方，
// 放在这里只会多一份"日期怎么算"的实现。

// ── 主路由 ─────────────────────────────────────────────────────

fn route(request: &mut Request) -> Response<std::io::Cursor<Vec<u8>>> {
    let method = *request.method();
    let url = request.url().to_string();

    // CORS 预检
    if method == Method::Options {
        return ok(serde_json::json!({"ok": true}));
    }

    // 静态页面
    if method == Method::Get && (url == "/" || url == "/index.html") {
        return attach_headers(
            Response::from_string(ui::HTML),
            &[("Content-Type", "text/html; charset=utf-8")],
        );
    }

    // 登录端点（不需要 auth）
    if method == Method::Post && url == "/api/login" {
        let body = match read_body(request) {
            Ok(b) => b,
            Err(e) => return err(400, &e),
        };
        let val: serde_json::Value = match parse_json(&body) {
            Ok(v) => v,
            Err(e) => return err(400, &e),
        };
        let token = val.get("token").and_then(|v| v.as_str()).unwrap_or("");
        if token == config::get().admin.token {
            return ok(serde_json::json!({"ok": true}));
        }
        return err(403, "invalid token");
    }

    // 静态图片不需要 auth（img 标签无法带 Authorization header）
    if method == Method::Get && url.starts_with("/api/sticker/image/") {
        let segs_local = path_segments(url.split('?').next().unwrap_or(&url));
        if let Some(hash) = segs_local.get(3).copied() {
            return sticker_api::handle_sticker_image(hash);
        }
        return err(400, "hash required");
    }

    // 认证检查
    if !check_auth(request) {
        return err(401, "unauthorized");
    }

    // 读取 body（如果有）
    let body = if matches!(method, Method::Post | Method::Put) {
        match read_body(request) {
            Ok(b) => b,
            Err(e) => return err(400, &e),
        }
    } else {
        Vec::new()
    };

    // 解析路径
    let path = url.split('?').next().unwrap_or(&url);
    let segs = path_segments(path);

    if segs.is_empty() || segs[0] != "api" {
        return err(404, "not found");
    }

    let api_segs = &segs[1..]; // 去掉 "api"

    match api_segs.first() {
        Some(&"memory") => memory_api::handle_memory(&method, &api_segs[1..], &body),
        Some(&"knowledge-packs") => knowledge_api::handle_knowledge_packs(&method, &api_segs[1..], &body),
        Some(&"mind") => mind_api::handle_mind(&method, &api_segs[1..], &body),
        Some(&"working-memory") => memory_api::handle_working_memory(&method, &api_segs[1..], &body),
        Some(&"backups") => handlers::handle_backups(&method, &api_segs[1..], &body),
        Some(&"data-wipe") => data_wipe_api::handle_data_wipe(&method, &body),
        Some(&"emotion") => emotion_api::handle_emotion(&method, &api_segs[1..]),
        Some(&"blocklist") => handlers::handle_blocklist(&method, &api_segs[1..], &body),
        Some(&"archive") => {
            if method == Method::Get {
                handlers::handle_archive()
            } else {
                err(405, "method not allowed")
            }
        }
        Some(&"schedule") => handlers::handle_schedule(&method),
        Some(&"analytics") => handlers::handle_analytics(),
        Some(&"growth-lab") => handlers::handle_growth_lab(&method),
        Some(&"turn-shadow") => handlers::handle_turn_shadow(),
        Some(&"audit") => handlers::handle_audit(),
        Some(&"anti-injection") => handlers::handle_anti_injection(&method, &api_segs[1..]),
        Some(&"conversations") => handlers::handle_conversations(&method, &api_segs[1..]),
        Some(&"prompts") => prompts_api::handle_prompts(&method, &api_segs[1..], &body),
        Some(&"config") => config_api::handle_config(&method, &api_segs[1..], &body),
        Some(&"quota") => handlers::handle_quota(&method, &api_segs[1..]),
        Some(&"sticker") => match api_segs.get(1).copied() {
            Some(hash) if method == Method::Post => sticker_api::handle_sticker_toggle(hash),
            _ if method == Method::Get => sticker_api::handle_sticker(),
            _ => err(405, "method not allowed"),
        },
        Some(&"dashboard") => handlers::handle_dashboard(),
        Some(&"humanity") => humanity_api::handle_humanity(),
        Some(&"memory-ops-log") => handlers::handle_memory_ops_log(&method, &api_segs[1..]),
        Some(&"relationships") => humanity_api::handle_relationships(&method, &api_segs[1..]),
        Some(&"logs") => log_api::handle_logs(&method, &url),
        Some(&"commitments") => commitments_api::handle_commitments(&method),
        Some(&"reminders") => reminder_api::handle_reminders(&method, &api_segs[1..], &url),
        Some(&"requests") => requests_api::handle_requests(&method, &api_segs[1..]),
        Some(&"version") => ok(serde_json::json!({"version": env!("CARGO_PKG_VERSION")})),
        Some(&"extensions") => handlers::handle_extensions(&method, &api_segs[1..], &body),
        _ => err(404, "not found"),
    }
}

// ── 启动服务器 ──────────────────────────────────────────────────

pub(crate) fn start_server() {
    config_api::initialize_config_baseline();
    let cfg = &config::get().admin;
    let base_port = cfg.port;
    let mut port = base_port;
    // 地址来自配置：管理后台能改配置、删数据，绑在哪由运维决定
    let bind = cfg.bind.clone();
    let listener = loop {
        let addr = format!("{}:{}", bind, port);
        match std::net::TcpListener::bind(&addr) {
            Ok(listener) => break listener,
            Err(error) => {
                if port < base_port.saturating_add(5) {
                    warn!(port, %error, "admin: port busy, trying next");
                    port += 1;
                } else {
                    warn!(%error, "admin: failed to bind any port, giving up");
                    return;
                }
            }
        }
    };
    if let Err(error) = listener.set_nonblocking(true) {
        warn!(%error, "admin: 无法设置非阻塞监听，管理后台停止");
        return;
    }
    info!(port, "admin: server started at http://0.0.0.0:{}", port);

    while crate::shutdown::is_running() {
        match listener.accept() {
            Ok((stream, _)) => {
                crate::logging::spawn(move || match http::read_request(stream) {
                    Ok(Some(mut request)) => {
                        let response = route(&mut request);
                        if let Err(error) = request.respond(response) {
                            warn!(%error, "admin: 写回响应失败");
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if crate::shutdown::is_running() {
                            warn!(%error, "admin: 读取请求失败");
                        }
                    }
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                crate::shutdown::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) => {
                if crate::shutdown::is_running() {
                    warn!(%error, "admin: 接收连接失败");
                }
                break;
            }
        }
    }
}
