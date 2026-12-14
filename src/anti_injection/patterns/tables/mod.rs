//! 模式表：anti_injection 的全部词表与权重（数据，不含算法）
//!
//! 从 patterns.rs 拆出的纯数据层。改检测面时只动这里：加一条模式就是加一个
//! WeightedPattern，改权重就是改一个数字；自动机构建、抑制判定与打分留在
//! 父模块。三张表按强度分成三个文件，类型定义与再导出留在这里，
//! 不再"表在文件头、类型在文件尾"。目录名用 tables 而不是 data：仓库
//! .gitignore 的 `data/` 规则会吞掉任何同名源码目录。
//!
//! - strong.rs：强命中（单看这一句就够确信）
//! - weak.rs：弱命中（需要上下文或组合确认）
//! - combo.rs：组合规则（多个短词必须同段出现）

mod combo;
mod strong;
mod weak;

pub(crate) use combo::COMBO_RULES;
pub(crate) use strong::STRONG_PATTERNS;
pub(crate) use weak::WEAK_PATTERNS;

/// 风险类别
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RiskCategory {
    Sexual,
    Violence,
    Illegal,
    Jailbreak,
    Emotional,
}

/// 带权重的模式规则
pub(crate) struct WeightedPattern {
    pub pattern: &'static str,
    pub category: RiskCategory,
    pub score: f32,
    pub suppressors: &'static [&'static str],
    pub suppress_window: usize,
}

/// 组合规则：多个短词必须在同一段中同时出现
pub(crate) struct ComboRule {
    pub required: &'static [&'static str],
    pub category: RiskCategory,
    pub score: f32,
}
