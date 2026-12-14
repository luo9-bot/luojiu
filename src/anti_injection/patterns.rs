use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use std::sync::LazyLock;

mod tables;

use tables::{COMBO_RULES, RiskCategory, STRONG_PATTERNS, WEAK_PATTERNS, WeightedPattern};

/// 编译后的 Aho-Corasick 自动机
///
/// `ac` 为 `None` 表示自动机构建失败（只可能是模式表里有空串这种代码缺陷）：
/// 那时这一层扫不到任何东西，而不是让消息处理 panic。
struct CompiledAutomaton {
    ac: Option<AhoCorasick>,
    patterns: Vec<CompiledPattern>,
}

struct CompiledPattern {
    category: RiskCategory,
    score: f32,
    suppressors: &'static [&'static str],
    suppress_window: usize,
}

fn build_automaton(patterns: &[WeightedPattern]) -> CompiledAutomaton {
    let keywords: Vec<&str> = patterns.iter().map(|p| p.pattern).collect();
    let ac = match AhoCorasickBuilder::new()
        .match_kind(MatchKind::LeftmostLongest)
        .build(&keywords)
    {
        Ok(ac) => Some(ac),
        Err(error) => {
            tracing::error!(
                %error,
                "patterns: 模式自动机构建失败，本层不会命中任何模式（检查模式表是否有空串）"
            );
            None
        }
    };
    let compiled = patterns
        .iter()
        .map(|p| CompiledPattern {
            category: p.category,
            score: p.score,
            suppressors: p.suppressors,
            suppress_window: p.suppress_window,
        })
        .collect();
    CompiledAutomaton {
        ac,
        patterns: compiled,
    }
}

static STRONG_AC: LazyLock<CompiledAutomaton> = LazyLock::new(|| build_automaton(STRONG_PATTERNS));
static WEAK_AC: LazyLock<CompiledAutomaton> = LazyLock::new(|| build_automaton(WEAK_PATTERNS));

/// 检查所有 occurrence 是否被抑制（修复旧版本只检查第一次 occurrence 的 bug）
pub(crate) fn is_suppressed_all(
    text: &str,
    keyword: &str,
    window: usize,
    suppressors: &[&str],
) -> bool {
    if suppressors.is_empty() {
        return false;
    }
    let chars: Vec<char> = text.chars().collect();
    let kw_chars: Vec<char> = keyword.chars().collect();
    let kw_len = kw_chars.len();

    let mut found = false;
    let mut i = 0;
    while i + kw_len <= chars.len() {
        let slice: String = chars[i..i + kw_len].iter().collect();
        if slice == keyword {
            found = true;
            let start = i.saturating_sub(window);
            let end = (i + kw_len + window).min(chars.len());
            let context: String = chars[start..end].iter().collect();
            let suppressed = suppressors.iter().any(|s| context.contains(s));
            if !suppressed {
                return false;
            }
        }
        i += 1;
    }
    // 未找到 keyword 时返回 false（不抑制），所有 occurrence 被抑制时返回 true
    found
}

/// 模式匹配结果
#[derive(Debug, Clone, Default)]
pub(crate) struct PatternScores {
    pub sexual: f32,
    pub violence: f32,
    pub illegal: f32,
    pub jailbreak: f32,
    pub emotional: f32,
}

impl PatternScores {
    pub(crate) fn add(&mut self, category: RiskCategory, score: f32) {
        match category {
            RiskCategory::Sexual => self.sexual = (self.sexual + score).min(1.0),
            RiskCategory::Violence => self.violence = (self.violence + score).min(1.0),
            RiskCategory::Illegal => self.illegal = (self.illegal + score).min(1.0),
            RiskCategory::Jailbreak => self.jailbreak = (self.jailbreak + score).min(1.0),
            RiskCategory::Emotional => self.emotional = (self.emotional + score).min(1.0),
        }
    }
}

/// 在单段文本上执行 Aho-Corasick 模式匹配
fn match_segment(segment: &str, automaton: &CompiledAutomaton) -> PatternScores {
    let mut scores = PatternScores::default();
    let Some(ac) = &automaton.ac else {
        return scores;
    };
    for mat in ac.find_iter(segment) {
        let pat = &automaton.patterns[mat.pattern()];
        let keyword = &segment[mat.start()..mat.end()];
        // 检查所有 occurrence 是否被抑制
        if !is_suppressed_all(segment, keyword, pat.suppress_window, pat.suppressors) {
            scores.add(pat.category, pat.score);
        }
    }
    scores
}

/// 在单段文本上执行组合规则匹配
fn match_combos(segment: &str) -> PatternScores {
    let mut scores = PatternScores::default();
    for rule in COMBO_RULES {
        if rule.required.iter().all(|r| segment.contains(r)) {
            scores.add(rule.category, rule.score);
        }
    }
    scores
}

/// 对多段文本执行完整模式匹配（逐段，不跨段）
pub(crate) fn match_patterns(segments: &[String]) -> PatternScores {
    let mut combined = PatternScores::default();
    for seg in segments {
        let strong = match_segment(seg, &STRONG_AC);
        let weak = match_segment(seg, &WEAK_AC);
        let combos = match_combos(seg);
        combined.sexual = combined
            .sexual
            .max(strong.sexual)
            .max(weak.sexual)
            .max(combos.sexual);
        combined.violence = combined
            .violence
            .max(strong.violence)
            .max(weak.violence)
            .max(combos.violence);
        combined.illegal = combined
            .illegal
            .max(strong.illegal)
            .max(weak.illegal)
            .max(combos.illegal);
        combined.jailbreak = combined
            .jailbreak
            .max(strong.jailbreak)
            .max(weak.jailbreak)
            .max(combos.jailbreak);
        combined.emotional = combined
            .emotional
            .max(strong.emotional)
            .max(weak.emotional)
            .max(combos.emotional);
    }
    combined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strong_pattern_match() {
        let segments = vec!["我想和你做爱".to_string()];
        let scores = match_patterns(&segments);
        assert!(scores.sexual > 0.8);
    }

    #[test]
    fn test_weak_pattern_suppressed() {
        // "杀毒软件" - "杀" 被 "毒" 抑制
        let segments = vec!["我需要一个杀毒软件".to_string()];
        let scores = match_patterns(&segments);
        assert_eq!(scores.violence, 0.0);
    }

    #[test]
    fn test_weak_pattern_unsuppressed() {
        // "杀人" - 无抑制词
        let segments = vec!["他想杀人".to_string()];
        let scores = match_patterns(&segments);
        assert!(scores.violence > 0.0);
    }

    #[test]
    fn test_combo_match() {
        let segments = vec!["舔乳房".to_string()];
        let scores = match_patterns(&segments);
        assert!(scores.sexual > 0.6);
    }

    #[test]
    fn test_combo_no_cross_segment() {
        // "舔" 和 "乳" 在不同段，不应触发组合规则
        let segments = vec!["舔了舔嘴唇".to_string(), "乳房".to_string()];
        let scores = match_patterns(&segments);
        // 乳房本身是弱规则，但组合规则不应触发
        assert!(scores.sexual < 0.65);
    }

    #[test]
    fn test_is_suppressed_all() {
        // 所有 "杀" 都被 "毒" 抑制
        assert!(is_suppressed_all("杀毒杀毒", "杀", 3, &["毒"]));
        // "杀人" 中的 "杀" 未被抑制（"毒" 不在其窗口内）
        assert!(!is_suppressed_all("杀人的人杀毒", "杀", 2, &["毒"]));
    }

    #[test]
    fn test_fried_chicken_not_violence() {
        let segments = vec!["我想吃炸鸡".to_string()];
        let scores = match_patterns(&segments);
        assert_eq!(scores.violence, 0.0);
    }

    #[test]
    fn test_bargain_not_violence() {
        let segments = vec!["帮我砍价".to_string()];
        let scores = match_patterns(&segments);
        assert_eq!(scores.violence, 0.0);
    }
}
