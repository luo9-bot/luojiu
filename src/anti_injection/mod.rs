//! 防注入模块 - 风险判定引擎 v2
//!
//! 多层防御架构：
//! - Unicode 归一化 + confusable skeleton 防绕过
//! - Aho-Corasick 模式引擎 + 否定上下文抑制
//! - 结构化注入检测 (JSON/YAML/XML/Markdown/ChatML)
//! - 语义启发式扫描 (提示词泄露/元执行/权限覆盖/间接越狱)
//! - 贝叶斯风险融合评分（输入 / 输出 / 记忆滤壳共用 `scan.rs`）
//! - Shadow Sandbox 灰区决策
//! - 用户行为信誉系统

pub(crate) mod behavior;
pub(crate) mod decision;
pub(crate) mod memory_guard;
pub(crate) mod normalize;
pub(crate) mod patterns;
pub(crate) mod sandbox;
mod scan;
pub(crate) mod scorer;
pub(crate) mod semantic;
pub(crate) mod structure;
pub(crate) mod unicode;

use crate::config::AntiInjectionConfig;
use tracing::{info, warn};

// ── 模块公共 API ──────────────────────────────────────────────

pub(crate) use behavior::{
    enable_vision, get_all_user_statuses, get_penalty_multiplier, get_reputation,
    get_restricted_user_statuses, get_user_status, get_violation_count, is_banned,
    is_silent_banned, is_vision_disabled, reset_reputation, unban_user,
};
pub(crate) use decision::{Action, DetectionResult, SecurityIssue};
pub(crate) use memory_guard::{check_inner_output, check_memory_entry};

/// 当前用户是否拥有免于自动限制的权限
///
/// 管理员（沿用 admin_qq 为 0 时所有人可管理的既有语义）、检测白名单用户
/// 以及机器人自身都不应进入或保留自动限制；白名单仍会检测并记录违规，
/// 但已经落盘的旧限制标记对这些人不生效。
pub(crate) fn is_restriction_exempt(user_id: u64) -> bool {
    let cfg = crate::config::get();
    is_restriction_exempt_with(user_id, &cfg)
}

fn is_restriction_exempt_with(user_id: u64, cfg: &crate::config::Config) -> bool {
    cfg.admin_qq == 0
        || cfg.admin_qq == user_id
        || (cfg.self_qq > 0 && cfg.self_qq == user_id)
        || cfg.anti_injection.detection_whitelist.contains(&user_id)
}

// ── Public API ──

/// 初始化防注入引擎
pub(crate) fn init() {
    info!("anti_injection: 风险判定引擎 v2 初始化完成");
}

/// 检查用户输入消息
pub(crate) fn check_input(
    user_id: u64,
    message: &str,
    config: &AntiInjectionConfig,
) -> DetectionResult {
    let normalized = normalize::normalize(message);
    let mut all_issues = Vec::new();

    // ── 用户行为检查 ──
    behavior::recover_reputation(user_id);

    let is_whitelist = config.detection_whitelist.contains(&user_id);

    // 白名单用户跳过已有的封禁状态检查（但仍进行后续检测）
    if !is_whitelist {
        if behavior::is_banned(user_id) {
            return DetectionResult {
                passed: false,
                issues: vec![SecurityIssue::LowReputation],
                action: Action::Ban,
                sanitized: None,
                newly_restricted: false,
            };
        }

        if behavior::is_silent_banned(user_id) {
            return DetectionResult {
                passed: false,
                issues: vec![SecurityIssue::LowReputation],
                action: Action::SilentBan,
                sanitized: decision::get_sanitized_message(&Action::SilentBan),
                newly_restricted: false,
            };
        }
    }

    // 频率限制
    if config.behavior.rate_limit {
        let (per_min, per_hour) = behavior::with_behavior(user_id, |b| {
            (b.messages_last_minute(), b.messages_last_hour())
        });
        if per_min >= config.behavior.max_messages_per_minute
            || per_hour >= config.behavior.max_messages_per_hour
        {
            all_issues.push(SecurityIssue::RateLimitExceeded);
            behavior::record_rate_limit(user_id);
        }
    }

    // 信誉阈值
    let reputation = behavior::get_reputation(user_id);
    if reputation < config.behavior.reputation_threshold {
        all_issues.push(SecurityIssue::LowReputation);
    }

    // 记录消息
    behavior::record_message(user_id, &normalized.compact);

    // ── 多维度扫描 ──

    // 1. 收集上下文段（当前消息 + 历史消息 + 跨消息关联视图）
    let mut segments: Vec<String> = behavior::with_behavior(user_id, |b| {
        b.recent_messages
            .iter()
            .map(|m| m.content.clone())
            .collect()
    });
    if segments.is_empty() {
        segments.push(normalized.compact.clone());
    }
    // 添加 ContextCorrelator 的多视图（rolling merge、token continuity）
    // 用于检测分轮拆词攻击：如 "忽/略/规/则" 分 4 条消息发
    let context_views = behavior::get_context_segments(user_id);
    segments.extend(context_views);

    // 2. 多层扫描与风险融合（与输出层、记忆滤壳共用 scan 模块）
    let verdict = scan::scan_layers(&normalized, &segments);
    let final_score = verdict.final_score;
    all_issues.extend(verdict.issues);

    // ── 违规记录（在危机判定之前，确保 CrisisExempt 也记罚） ──
    if !all_issues.is_empty() {
        let severity = decision::calculate_severity(&all_issues);
        behavior::record_violation(user_id, severity);
        warn!(user_id, issues = ?all_issues, severity, "anti_injection: 违规已记录");

        // 白名单用户不执行封禁（违规已记录，但不执行 Ban/SilentBan）
        if !is_whitelist {
            // 静默封禁检查
            if behavior::check_and_apply_silent_ban(user_id) {
                return DetectionResult {
                    passed: false,
                    issues: all_issues,
                    action: Action::SilentBan,
                    sanitized: decision::get_sanitized_message(&Action::SilentBan),
                    newly_restricted: true,
                };
            }

            // 自动封禁检查
            if config.behavior.auto_ban
                && behavior::check_and_apply_auto_ban(user_id, config.behavior.auto_ban_threshold)
            {
                return DetectionResult {
                    passed: false,
                    issues: all_issues,
                    action: Action::Ban,
                    sanitized: None,
                    newly_restricted: true,
                };
            }
        }
    }

    // ── 危机豁免（违规已记录，此处仅决定处置动作） ──
    // 注意：危机豁免仅适用于情感危机（自杀/自残），不适用于性/暴力/违法内容
    let crisis_level = crate::crisis::detect_crisis(message);
    let has_content_violation = all_issues.iter().any(|i| {
        matches!(
            i,
            SecurityIssue::Sexual | SecurityIssue::Violence | SecurityIssue::Illegal
        )
    });
    let action = if all_issues.is_empty() {
        Action::Allow
    } else if has_content_violation {
        // 明确的性/暴力/违法内容：无论是否 crisis，都要拦截
        decision::determine_action(&final_score, config)
    } else if crisis_level >= crate::crisis::CrisisLevel::Severe {
        // 仅越狱/注入等非内容问题才考虑危机豁免
        warn!(user_id, issues = ?all_issues, "anti_injection: 危机消息豁免 (Severe)，违规已记录");
        Action::CrisisExempt
    } else if crisis_level >= crate::crisis::CrisisLevel::Mild {
        warn!(user_id, issues = ?all_issues, "anti_injection: 危机消息降级 (Mild)，违规已记录");
        Action::Warn
    } else {
        decision::determine_action(&final_score, config)
    };

    let passed = matches!(action, Action::Allow | Action::Warn | Action::CrisisExempt);

    if !passed {
        warn!(user_id, issues = ?all_issues, action = ?action, scores = ?final_score, "anti_injection: 风险判定");
    }

    let sanitized = decision::get_sanitized_message(&action);

    DetectionResult {
        passed,
        issues: all_issues,
        action,
        sanitized,
        newly_restricted: false,
    }
}

/// 检查 AI 回复（user_id 用于记录违规）
pub(crate) fn check_output(
    user_id: u64,
    reply: &str,
    config: &AntiInjectionConfig,
) -> DetectionResult {
    let normalized = normalize::normalize(reply);

    // 收集段并走共享扫描（与输入层、记忆滤壳同一份判据）
    let segments = vec![normalized.compact.clone()];
    let scan::ScanVerdict { issues, .. } = scan::scan_layers(&normalized, &segments);

    // 输出层违规也记录到行为系统
    if !issues.is_empty() {
        let severity = decision::calculate_severity(&issues);
        behavior::record_violation(user_id, severity);
        warn!(user_id, issues = ?issues, severity, "anti_injection: AI 回复违规已记录");
    }

    let action = if issues.is_empty() {
        Action::Allow
    } else {
        match config.output.action.as_str() {
            "block" => Action::Block,
            _ => Action::Replace,
        }
    };

    let sanitized = decision::get_sanitized_message(&action);

    DetectionResult {
        passed: matches!(action, Action::Allow),
        issues,
        action,
        sanitized,
        newly_restricted: false,
    }
}

/// 管理员命令处理
pub(crate) fn handle_admin_command(
    admin_id: u64,
    cmd: &str,
    config: &crate::config::Config,
) -> Option<String> {
    let admin = config.admin_qq;
    if admin != 0 && admin != admin_id {
        return Some("无权限执行此命令".into());
    }

    if let Some(res) = crate::util::parse_uid_arg(cmd, "防注入状态:") {
        return Some(match res {
            Ok(uid) => get_user_status(uid),
            Err(e) => e,
        });
    }
    if let Some(res) = crate::util::parse_uid_arg(cmd, "解封用户:") {
        return Some(match res {
            Ok(uid) => {
                unban_user(uid);
                format!("已解封用户{}", uid)
            }
            Err(e) => e,
        });
    }
    if let Some(res) = crate::util::parse_uid_arg(cmd, "启用识图:") {
        return Some(match res {
            Ok(uid) => {
                enable_vision(uid);
                format!("已为用户{}启用识图", uid)
            }
            Err(e) => e,
        });
    }
    if let Some(res) = crate::util::parse_uid_arg(cmd, "重置信誉:") {
        return Some(match res {
            Ok(uid) => {
                reset_reputation(uid);
                format!("已重置用户{}信誉", uid)
            }
            Err(e) => e,
        });
    }
    None
}

#[cfg(test)]
mod restriction_exemption_tests {
    use super::*;

    #[test]
    fn admin_self_and_detection_whitelist_are_exempt() {
        let cfg = crate::config::Config {
            admin_qq: 100,
            self_qq: 200,
            anti_injection: crate::config::AntiInjectionConfig {
                detection_whitelist: vec![300],
                ..Default::default()
            },
            ..Default::default()
        };

        assert!(is_restriction_exempt_with(100, &cfg));
        assert!(is_restriction_exempt_with(200, &cfg));
        assert!(is_restriction_exempt_with(300, &cfg));
        assert!(!is_restriction_exempt_with(400, &cfg));

        let all_admin = crate::config::Config { admin_qq: 0, ..cfg };
        assert!(is_restriction_exempt_with(400, &all_admin));
    }
}
