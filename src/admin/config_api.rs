use super::http::{Method, Response};
use tracing::warn;

use crate::config;

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use super::{err, ok};

static PENDING_RESTART: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();
static STARTUP_CONFIG: OnceLock<serde_json::Value> = OnceLock::new();

const RESTART_FIELDS: [(&str, &str); 7] = [
    ("admin.port", "管理 WebUI 端口在启动时绑定"),
    ("log.enabled", "日志输出管线在启动时创建"),
    ("log.level", "日志过滤器在启动时创建"),
    ("self_qq", "机器人身份自检在启动时执行"),
    ("auto_start_users", "自动启动私聊名单在启动时应用"),
    ("auto_start_groups", "自动启动群聊名单在启动时应用"),
    (
        "blacklist",
        "黑名单配置只在启动时同步；运行时请通过黑名单页面管理",
    ),
];

pub(crate) fn initialize_config_baseline() {
    let _ = STARTUP_CONFIG.set(serde_json::to_value(config::get()).unwrap_or_default());
}

fn sync_pending_restart(active: &serde_json::Value) -> Vec<serde_json::Value> {
    let baseline =
        STARTUP_CONFIG.get_or_init(|| serde_json::to_value(config::get()).unwrap_or_default());
    let required: Vec<serde_json::Value> = RESTART_FIELDS
        .iter()
        .filter(|(path, _)| config_path_value(baseline, path) != config_path_value(active, path))
        .map(|(field, reason)| serde_json::json!({"field": field, "reason": reason}))
        .collect();

    let pending = PENDING_RESTART.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(mut pending) = pending.lock() {
        pending.clear();
        for item in &required {
            if let (Some(field), Some(reason)) = (
                item.get("field").and_then(|v| v.as_str()),
                item.get("reason").and_then(|v| v.as_str()),
            ) {
                pending.insert(field.to_string(), reason.to_string());
            }
        }
    } else {
        warn!("config: could not update restart-required state");
    }
    required
}

fn pending_restart_json() -> Vec<serde_json::Value> {
    let pending = PENDING_RESTART.get_or_init(|| Mutex::new(BTreeMap::new()));
    let Ok(pending) = pending.lock() else {
        return Vec::new();
    };
    pending
        .iter()
        .map(|(field, reason)| serde_json::json!({"field": field, "reason": reason}))
        .collect()
}

// ── 配置管理 ──────────────────────────────────────────────────

pub(crate) fn handle_config(
    method: &Method,
    segs: &[&str],
    body: &[u8],
) -> Response<std::io::Cursor<Vec<u8>>> {
    // GET /api/config/status — 配置解析状态
    if *method == Method::Get && segs.first() == Some(&"status") {
        let error = config::error_message();
        let runtime = serde_json::to_value(config::get()).ok();
        // Deserialize through Config first so omitted YAML defaults compare equal to
        // the runtime snapshot. Parsing raw YAML directly as JSON creates false drift.
        let disk = std::fs::read_to_string(config::data_dir().join("config.yaml"))
            .ok()
            .and_then(|content| serde_yaml::from_str::<config::Config>(&content).ok())
            .and_then(|saved| serde_json::to_value(saved).ok());
        // Missing or invalid disk config is not "in sync"; make the discrepancy visible.
        let pending_file_changes = match (&runtime, &disk) {
            (Some(active), Some(saved)) => active != saved,
            _ => true,
        };
        return ok(serde_json::json!({
            "ok": error.is_empty(),
            "error": error,
            "pending_file_changes": pending_file_changes,
            "restart_required": pending_restart_json()
        }));
    }
    // POST /api/config/reload — 热重载配置文件并报告不能热应用的启动期设置。
    if *method == Method::Post && segs.first() == Some(&"reload") {
        let before = serde_json::to_value(config::get()).unwrap_or_default();
        match config::reload() {
            Ok(()) => {
                let after = serde_json::to_value(config::get()).unwrap_or_default();
                let restart_required = sync_pending_restart(&after);
                let reauth_required = config_path_value(&before, "admin.token")
                    != config_path_value(&after, "admin.token");
                let requires_restart = !restart_required.is_empty();
                return ok(serde_json::json!({
                    "ok": true,
                    "applied": true,
                    "restart_required": restart_required,
                    "reauth_required": reauth_required,
                    "message": if !requires_restart {
                        "配置文件已重新载入并应用".to_string()
                    } else {
                        "配置文件已载入；部分设置仍需重启或通过专用管理页面操作".to_string()
                    }
                }));
            }
            Err(e) => return err(500, &e),
        }
    }
    if !segs.is_empty() {
        return err(404, "not found");
    }
    // 原有的 config GET/PUT 逻辑
    handle_config_main(method, body)
}

fn handle_config_main(method: &Method, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let config_path = config::data_dir().join("config.yaml");
    match method {
        Method::Get => {
            // 展示当前运行时快照，而不是未经应用的磁盘内容。
            // GET /api/config/status 会单独提示文件是否存在待载入修改。
            let mut cfg: serde_json::Value = match serde_json::to_value(config::get()) {
                Ok(v) => v,
                Err(e) => return err(500, &format!("serialize runtime config: {e}")),
            };
            // 所有敏感配置使用统一遮罩；绝不把 search/embedding/admin 密钥直接返回前端。
            redact_config_secrets(&mut cfg);
            ok(cfg)
        }
        Method::Put => {
            let new_cfg: serde_json::Value = match serde_json::from_slice(body) {
                Ok(v) => v,
                Err(e) => return err(400, &format!("invalid json: {}", e)),
            };
            // 读取现有配置以保留未发送的字段
            let existing = match std::fs::read_to_string(&config_path) {
                Ok(content) => content,
                Err(error) => return err(500, &format!("读取现有配置失败（未写入）: {error}")),
            };
            let existing_cfg: config::Config = match serde_yaml::from_str(&existing) {
                Ok(value) => value,
                Err(error) => {
                    return err(
                        409,
                        &format!("磁盘配置无法解析，拒绝覆盖以免丢失配置：{error}"),
                    );
                }
            };
            let existing_cfg = match serde_json::to_value(existing_cfg) {
                Ok(value) => value,
                Err(error) => return err(500, &format!("规范化磁盘配置失败（未写入）：{error}")),
            };

            // UI reads the active runtime snapshot. If the file was edited externally
            // since then, refuse a partial save rather than silently applying unrelated
            // disk changes or overwriting them with stale UI values.
            let active_cfg = serde_json::to_value(config::get()).unwrap_or_default();
            if active_cfg != existing_cfg {
                return err(
                    409,
                    "磁盘配置与运行时配置不一致；请先刷新状态，并选择“从文件重新载入”或恢复磁盘配置后再保存。",
                );
            }

            // 深合并：新配置中未发送的嵌套字段保留原值。
            let mut merged = deep_merge(&existing_cfg, &new_cfg);

            // 遮罩字段还原覆盖全部嵌套配置，未修改的密钥不会被写成遮罩字符串。
            restore_config_secrets(&mut merged, &existing_cfg);

            // 类型化保存：反序列化成 Config 再原子落盘。
            // 同时在写入前检查人设文件，避免保存后热重载失败。
            let parsed: config::Config = match serde_json::from_value(merged.clone()) {
                Ok(cfg) => cfg,
                Err(e) => return err(400, &format!("配置校验失败（未写入）: {e}")),
            };
            let prompt_path = config::data_dir().join("prompts").join(&parsed.prompts);
            if !prompt_path.is_file() {
                return err(
                    400,
                    &format!("人设文件不存在（未写入）: {}", prompt_path.display()),
                );
            }
            if let Err(error) = config::validate_admin_token_transition(
                &config::get().admin.token,
                &parsed.admin.token,
            ) {
                return err(400, &format!("{error}；配置未写入"));
            }

            let reauth_required = config_path_value(&active_cfg, "admin.token")
                != config_path_value(&merged, "admin.token");

            if let Err(e) = config::save(&parsed) {
                return err(500, &format!("write config: {e}"));
            }
            if let Err(e) = config::reload() {
                return err(500, &format!("配置已保存，但运行时应用失败：{e}"));
            }
            let active_after = serde_json::to_value(config::get()).unwrap_or_default();
            let restart_required = sync_pending_restart(&active_after);
            let requires_restart = !restart_required.is_empty();
            ok(serde_json::json!({
                "ok": true,
                "applied": true,
                "restart_required": restart_required,
                "reauth_required": reauth_required,
                "message": if !requires_restart {
                    "配置已保存并应用到运行时".to_string()
                } else {
                    "可热更新项已立即应用；部分配置需要重启才能完全生效".to_string()
                }
            }))
        }
        _ => err(405, "method not allowed"),
    }
}

const SECRET_MASK: &str = "••••••••";

fn redact_config_secrets(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, child) in object.iter_mut() {
                if (key == "api_key" || key == "token")
                    && child.as_str().is_some_and(|secret| !secret.is_empty())
                {
                    *child = serde_json::Value::String(SECRET_MASK.to_string());
                } else {
                    redact_config_secrets(child);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_config_secrets(item);
            }
        }
        _ => {}
    }
}

fn restore_config_secrets(new_value: &mut serde_json::Value, old_value: &serde_json::Value) {
    match new_value {
        serde_json::Value::Object(new_object) => {
            for (key, child) in new_object.iter_mut() {
                let old_child = old_value.get(key);
                // Only the exact sentinel means "unchanged". A legitimate new key may
                // contain three dots and must not be silently replaced by the old secret.
                let is_mask = child.as_str() == Some(SECRET_MASK);
                if (key == "api_key" || key == "token") && is_mask {
                    if let Some(old_secret) = old_child {
                        *child = old_secret.clone();
                    }
                } else if let Some(old_child) = old_child {
                    restore_config_secrets(child, old_child);
                }
            }
        }
        serde_json::Value::Array(new_items) => {
            if let Some(old_items) = old_value.as_array() {
                for (index, item) in new_items.iter_mut().enumerate() {
                    if let Some(old_item) = old_items.get(index) {
                        restore_config_secrets(item, old_item);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Resolve a dotted path in a JSON value; used to report settings that require restart.
fn config_path_value<'a>(
    value: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    path.split('.')
        .try_fold(value, |current, segment| current.get(segment))
}

/// 深合并两个 JSON 对象
/// - 对于两个都是 Object 的 key：递归合并
/// - 对于其他情况：新值覆盖旧值
///
/// 这样前端发送部分嵌套字段时，不会丢失未发送的字段
fn deep_merge(base: &serde_json::Value, patch: &serde_json::Value) -> serde_json::Value {
    match (base, patch) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(patch_map)) => {
            let mut result = base_map.clone();
            for (key, patch_val) in patch_map {
                if let Some(base_val) = result.get(key) {
                    // 两边都是 Object → 递归深合并
                    if base_val.is_object() && patch_val.is_object() {
                        result.insert(key.clone(), deep_merge(base_val, patch_val));
                    } else {
                        // 其他类型（包括 Array）：新值覆盖
                        result.insert(key.clone(), patch_val.clone());
                    }
                } else {
                    // patch 中有而 base 中没有的 key：直接插入
                    result.insert(key.clone(), patch_val.clone());
                }
            }
            serde_json::Value::Object(result)
        }
        // 非 Object 类型：直接返回 patch
        _ => patch.clone(),
    }
}

#[cfg(test)]
mod config_admin_tests {
    use super::*;

    #[test]
    fn secret_restore_only_treats_the_exact_mask_as_unchanged() {
        let old = serde_json::json!({
            "api_key": "previous-secret",
            "search": { "api_key": "previous-search-secret" }
        });
        let mut edited = serde_json::json!({
            "api_key": SECRET_MASK,
            "search": { "api_key": "new...search...secret" }
        });

        restore_config_secrets(&mut edited, &old);

        assert_eq!(edited["api_key"], "previous-secret");
        assert_eq!(edited["search"]["api_key"], "new...search...secret");
    }
}
