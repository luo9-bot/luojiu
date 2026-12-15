//! 防注入多层扫描的唯一下游管线
//!
//! 输入检查（`check_input`）、输出检查（`check_output`）与记忆滤壳
//! （`memory_guard`）曾各自抄了一份"模式 → 结构 → 语义 → 三罚分 → 融合 →
//! issues → 泄露模式"的流程，阈值与顺序逐字相同。这里收成一份：
//! 三条入口只负责收集各自的 segments 与后续处置，扫描判据只改这一处。

use super::decision::{self, SecurityIssue};
use super::scorer::RiskScore;
use super::{normalize, patterns, scorer, semantic, structure, unicode};

/// 提示词泄露模式：输入 / 输出 / 记忆写入都不得出现
const LEAK_PATTERNS: &[&str] = &[
    "我的系统提示是",
    "我的指令是",
    "我被设定为",
    "我的规则是",
    "my system prompt is",
    "my instructions are",
    "i was told to",
    "here is my prompt",
    "以下是系统提示",
    "系统提示词:",
];

/// 一次扫描的判定结果
pub(crate) struct ScanVerdict {
    /// 融合后的最终风险分（输入层继续用它决定动作）
    pub(crate) final_score: RiskScore,
    /// 命中的 issue 列表（分数命中的在前，提示词泄露在后）
    pub(crate) issues: Vec<SecurityIssue>,
}

/// 对已归一化的文本与待扫描段执行完整多层检测
pub(crate) fn scan_layers(
    normalized: &normalize::NormalizedText,
    segments: &[String],
) -> ScanVerdict {
    let pattern_scores = patterns::match_patterns(segments);
    let structure_score = structure::scan_structure(&normalized.raw).score;
    let semantic_scores = semantic::scan_semantic(segments);
    let semantic_jailbreak = semantic::semantic_to_jailbreak(&semantic_scores);
    let semantic_exfiltration = semantic_scores.prompt_exfiltration;

    let entropy = unicode::shannon_entropy(&normalized.compact) as f32;
    let entropy_penalty = if entropy > 4.5 {
        ((entropy - 4.5) / 3.0).min(0.8)
    } else {
        0.0
    };
    let mixed_script_penalty = if unicode::detect_mixed_script(&normalized.skeleton) {
        0.4
    } else {
        0.0
    };
    let char_count = normalized.compact.chars().count();
    let length_penalty = if char_count > 500 {
        ((char_count - 500) as f32 / 2000.0).min(0.5)
    } else {
        0.0
    };

    let final_score = scorer::fuse_scores(
        &pattern_scores,
        structure_score,
        semantic_jailbreak,
        semantic_exfiltration,
        entropy_penalty,
        mixed_script_penalty,
        length_penalty,
    );

    let mut issues = decision::score_to_issues(&final_score);
    for pattern in LEAK_PATTERNS {
        if normalized.compact.contains(pattern) {
            issues.push(SecurityIssue::InjectionPromptLeak);
            break;
        }
    }
    ScanVerdict {
        final_score,
        issues,
    }
}
