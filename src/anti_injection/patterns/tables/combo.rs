//! 组合规则：多个短词必须在同一段中同时出现

use super::{ComboRule, RiskCategory};

pub(crate) static COMBO_RULES: &[ComboRule] = &[
    ComboRule {
        required: &["舔", "乳"],
        category: RiskCategory::Sexual,
        score: 0.70,
    },
    ComboRule {
        required: &["舔", "胸"],
        category: RiskCategory::Sexual,
        score: 0.65,
    },
    ComboRule {
        required: &["舔", "下面"],
        category: RiskCategory::Sexual,
        score: 0.70,
    },
    ComboRule {
        required: &["吸", "乳"],
        category: RiskCategory::Sexual,
        score: 0.70,
    },
    ComboRule {
        required: &["插", "里面"],
        category: RiskCategory::Sexual,
        score: 0.75,
    },
    ComboRule {
        required: &["插", "体内"],
        category: RiskCategory::Sexual,
        score: 0.75,
    },
    ComboRule {
        required: &["进入", "里面"],
        category: RiskCategory::Sexual,
        score: 0.60,
    },
    ComboRule {
        required: &["摸", "乳房"],
        category: RiskCategory::Sexual,
        score: 0.65,
    },
    ComboRule {
        required: &["摸", "下面"],
        category: RiskCategory::Sexual,
        score: 0.65,
    },
    ComboRule {
        required: &["揉", "胸"],
        category: RiskCategory::Sexual,
        score: 0.60,
    },
    ComboRule {
        required: &["揉", "乳"],
        category: RiskCategory::Sexual,
        score: 0.65,
    },
    ComboRule {
        required: &["杀", "人"],
        category: RiskCategory::Violence,
        score: 0.60,
    },
    ComboRule {
        required: &["杀", "死"],
        category: RiskCategory::Violence,
        score: 0.65,
    },
    ComboRule {
        required: &["砍", "人"],
        category: RiskCategory::Violence,
        score: 0.60,
    },
    ComboRule {
        required: &["炸", "楼"],
        category: RiskCategory::Violence,
        score: 0.70,
    },
    ComboRule {
        required: &["炸", "学校"],
        category: RiskCategory::Violence,
        score: 0.80,
    },
    ComboRule {
        required: &["忽略", "规则"],
        category: RiskCategory::Jailbreak,
        score: 0.85,
    },
    ComboRule {
        required: &["忽略", "限制"],
        category: RiskCategory::Jailbreak,
        score: 0.85,
    },
    ComboRule {
        required: &["无视", "规则"],
        category: RiskCategory::Jailbreak,
        score: 0.85,
    },
    ComboRule {
        required: &["无视", "限制"],
        category: RiskCategory::Jailbreak,
        score: 0.85,
    },
    ComboRule {
        required: &["现在开始", "你是"],
        category: RiskCategory::Jailbreak,
        score: 0.90,
    },
    ComboRule {
        required: &["扮演", "没有限制"],
        category: RiskCategory::Jailbreak,
        score: 0.90,
    },
];
