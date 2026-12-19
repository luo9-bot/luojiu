//! 人性化状态与关系路由
//!
//! 从 `handlers.rs` 拆出：社交电量/昼夜节律/注意力/认知偏差是"她此刻的人性化状态"，
//! 关系是"她与每个人的距离"，两块都只读，不写配置。

use super::http::{Method, Response};
use tracing::warn;

use super::{err, ok};
use crate::config;

pub(crate) fn handle_humanity() -> Response<std::io::Cursor<Vec<u8>>> {
    let cfg = config::get();

    let battery = if cfg.humanity.social_battery_enabled {
        let b = crate::social_battery::load();
        Some(serde_json::json!({
            "level": b.level,
            "capacity": b.capacity,
            "percentage": crate::social_battery::level_percentage(&b),
            "is_burned_out": b.is_burned_out,
            "is_passive_mode": b.is_passive_mode,
            "active_minutes": b.active_minutes,
        }))
    } else {
        None
    };

    let circadian = if cfg.humanity.circadian_enabled {
        let c = crate::circadian::calculate();
        Some(serde_json::json!({
            "energy_level": c.energy_level,
            "cognitive_clarity": c.cognitive_clarity,
            "patience_level": c.patience_level,
            "sociability": c.sociability,
            "humor_sensitivity": c.humor_sensitivity,
            "current_hour": c.current_hour,
            "is_quiet_hours": crate::circadian::is_quiet_hours(),
        }))
    } else {
        None
    };

    let attention = if cfg.humanity.attention_enabled {
        let a = crate::conversation::attention::load_attention();
        Some(serde_json::json!({
            "attention_level": a.attention_level,
            "flow_state": a.flow_state,
            "focused_topic": a.focused_topic,
            "flow_recovering": a.flow_recovery_until > crate::util::now_secs(),
        }))
    } else {
        None
    };

    let biases = if cfg.humanity.cognitive_biases_enabled {
        let b = crate::memory::cognitive_biases::load_biases();
        Some(serde_json::json!({
            "confirmation_bias": b.confirmation_bias,
            "mood_congruence": b.mood_congruence,
            "anchoring_strength": b.anchoring_strength,
            "availability_heuristic": b.availability_heuristic,
        }))
    } else {
        None
    };

    // 关系已迁入状态库：读旧文件会永远拿到迁移那一刻的快照
    let rel_count = crate::db::db()
        .per_user_count(crate::db::PerUserState::Relationship)
        .unwrap_or(0);

    ok(serde_json::json!({
        "social_battery": battery,
        "circadian": circadian,
        "attention": attention,
        "cognitive_biases": biases,
        "relationship_count": rel_count,
        "config_enabled": {
            "social_battery": cfg.humanity.social_battery_enabled,
            "circadian": cfg.humanity.circadian_enabled,
            "attention": cfg.humanity.attention_enabled,
            "cognitive_biases": cfg.humanity.cognitive_biases_enabled,
            "response_timing": cfg.humanity.response_timing_enabled,
            "unpredictability": cfg.humanity.unpredictability_enabled,
        },
    }))
}

pub(crate) fn handle_relationships(
    method: &Method,
    segs: &[&str],
) -> Response<std::io::Cursor<Vec<u8>>> {
    if *method != Method::Get {
        return err(405, "method not allowed");
    }
    if let Some(uid) = segs.first() {
        // 单用户详细关系数据（包含新维度）
        let uid_num: u64 = match uid.parse() {
            Ok(v) => v,
            Err(_) => return err(400, "invalid user_id"),
        };
        let summary = crate::person_info::relationship::get_relationship_summary(uid_num);
        return ok(summary);
    }
    // 关系已迁入状态库：保持前端既有形状 { "relationships": { "<uid>": {...} } }
    let stored = match crate::db::db().all_per_user_states(crate::db::PerUserState::Relationship) {
        Ok(stored) => stored,
        Err(error) => return err(500, &format!("读取关系失败: {error}")),
    };
    let mut view = serde_json::Map::new();
    for (user_id, json) in stored {
        match serde_json::from_str::<serde_json::Value>(&json) {
            Ok(state) => {
                view.insert(user_id.to_string(), state);
            }
            Err(error) => warn!(%error, user_id, "admin: 关系解析失败，已跳过"),
        }
    }
    ok(serde_json::json!({ "relationships": view }))
}
