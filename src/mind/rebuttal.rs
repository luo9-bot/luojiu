//! 反驳度限制：AI 逐句评估反驳度与情绪强度，软件按近期趋势平滑收紧上限
//!
//! `self_review` 的 JSON 输出会给出整条草稿与每一句的反驳度（0.0~1.0）和情绪强度。
//! 本模块只做两件确定性的事：
//! 1. 记录最近几次落地回复的反驳度，连续偏高时把上限从 0.65 收紧到 0.35，并把她
//!    "最近有点爱顶回去"作为体验句递回下一轮；
//! 2. 给审阅者提供当前上限，审阅本身仍由 AI 判断；不参与门控、不改写内容。

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::voice_habits::Scope;
use crate::config;
use crate::util::{self, CachedJson};

/// 正常允许的反驳度上限（0.0~1.0 浮点，0.0 顺着接，1.0 完全在顶撞）
pub(crate) const NORMAL_LIMIT: f32 = 0.65;
/// 近期连续顶回去时收紧到的上限
pub(crate) const STRICT_LIMIT: f32 = 0.35;
/// 最近几次落地回复的窗口
const RECENT_WINDOW: usize = 5;
/// 窗口内达到高反驳（>= NORMAL_LIMIT）几次就收紧
const HIGH_COUNT_TRIGGER: usize = 2;
/// 这么久没说话，旧账不再提
const STALE_SECS: u64 = 30 * 60;
const MAX_SCOPES: usize = 200;

/// 一句话的情绪程度与反驳度（0.0~1.0）
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct SentenceMood {
    pub text: String,
    pub emotion: String,
    pub intensity: f32,
    pub rebuttal: f32,
}

/// 审阅者对一条草稿的评估（0.0~1.0）
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Assessment {
    pub rebuttal: f32,
    pub sentences: Vec<SentenceMood>,
}

/// 一个会话最近的落地记录
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    recent: Vec<f32>,
    #[serde(default)]
    updated_at: u64,
    #[serde(default)]
    emotion: String,
    #[serde(default)]
    intensity: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    entries: HashMap<String, Entry>,
}

static STORE: CachedJson<Store> = CachedJson::new(store_path, "rebuttal");

fn store_path() -> PathBuf {
    config::data_dir().join("mind").join("rebuttal.json")
}

fn is_pressure(entry: &Entry, now: u64) -> bool {
    entry.updated_at != 0
        && now.saturating_sub(entry.updated_at) <= STALE_SECS
        && entry
            .recent
            .iter()
            .filter(|score| **score >= NORMAL_LIMIT)
            .count()
            >= HIGH_COUNT_TRIGGER
}

fn apply(entry: &mut Entry, assessment: &Assessment, now: u64) {
    entry.recent.push(assessment.rebuttal.clamp(0.0, 1.0));
    if entry.recent.len() > RECENT_WINDOW {
        let overflow = entry.recent.len() - RECENT_WINDOW;
        entry.recent.drain(0..overflow);
    }
    if let Some(worst) = assessment
        .sentences
        .iter()
        .max_by(|left, right| left.rebuttal.total_cmp(&right.rebuttal))
    {
        entry.emotion = worst.emotion.clone();
        entry.intensity = worst.intensity.clamp(0.0, 1.0);
    }
    entry.updated_at = now;
}

fn trim(state: &mut Store) {
    if state.entries.len() <= MAX_SCOPES {
        return;
    }
    let mut by_age: Vec<(String, u64)> = state
        .entries
        .iter()
        .map(|(key, entry)| (key.clone(), entry.updated_at))
        .collect();
    by_age.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    for (key, _) in by_age.into_iter().skip(MAX_SCOPES) {
        state.entries.remove(&key);
    }
}

/// 回复通过审阅后调用：记下这条草稿的反驳度与最强一句的情绪摘要
pub(crate) fn observe(scope: Scope, assessment: &Assessment) {
    let now = util::now_secs();
    let mut state = STORE.load();
    let entry = state.entries.entry(scope.key()).or_default();
    apply(entry, assessment, now);
    trim(&mut state);
    STORE.store(&state);
}

/// 当前允许的反驳度上限：近期连续顶回去时收紧到 STRICT_LIMIT
pub(crate) fn limit_for(scope: Option<Scope>) -> f32 {
    let Some(scope) = scope else {
        return NORMAL_LIMIT;
    };
    let state = STORE.load();
    match state.entries.get(&scope.key()) {
        Some(entry) if is_pressure(entry, util::now_secs()) => STRICT_LIMIT,
        _ => NORMAL_LIMIT,
    }
}

/// 渲染"你最近接话的姿态"，供 voice 注入（不处于收紧状态时 None）
pub(crate) fn context_block(scope: Scope) -> Option<String> {
    let state = STORE.load();
    let entry = state.entries.get(&scope.key())?;
    if !is_pressure(entry, util::now_secs()) {
        return None;
    }
    Some(
        "# 你最近接话的姿态（你自己的观察，不是命令）\n\
         你最近几句有点爱顶回去。有不同意见可以直说，但别为了反驳而反驳：\n\
         这次先把对方的话听完，能顺着接就顺着接，真要反驳也只点最关键的一处。"
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_rises_after_repeated_high_rebuttal_and_expires() {
        let mut entry = Entry::default();
        apply(&mut entry, &Assessment { rebuttal: 0.8, sentences: vec![] }, 100);
        assert!(!is_pressure(&entry, 100), "一次高反驳还不收紧");
        apply(&mut entry, &Assessment { rebuttal: 0.7, sentences: vec![] }, 110);
        assert!(is_pressure(&entry, 120));
        assert!(!is_pressure(&entry, 110 + STALE_SECS + 1));
    }

    #[test]
    fn window_keeps_recent_scores_and_strongest_sentence_mood() {
        let mut entry = Entry::default();
        for i in 0..(RECENT_WINDOW + 2) {
            apply(&mut entry, &Assessment { rebuttal: 0.0, sentences: vec![] }, i as u64);
        }
        assert_eq!(entry.recent.len(), RECENT_WINDOW);
        let assessment = Assessment {
            rebuttal: 0.3,
            sentences: vec![
                SentenceMood {
                    text: "行".into(),
                    emotion: "neutral".into(),
                    intensity: 0.4,
                    rebuttal: 0.1,
                },
                SentenceMood {
                    text: "你错了".into(),
                    emotion: "annoyed".into(),
                    intensity: 0.9,
                    rebuttal: 0.85,
                },
            ],
        };
        apply(&mut entry, &assessment, 100);
        assert_eq!(entry.emotion, "annoyed");
        assert!((entry.intensity - 0.9).abs() < 1e-6);
        assert!(entry.recent.last().is_some_and(|score| (*score - 0.3).abs() < 1e-6));
    }

    #[test]
    fn low_rebuttal_does_not_trigger_pressure() {
        let mut entry = Entry::default();
        for i in 0..6 {
            apply(&mut entry, &Assessment { rebuttal: 0.2, sentences: vec![] }, 100 + i);
        }
        assert!(!is_pressure(&entry, 200));
    }

    #[test]
    fn scores_are_clamped_to_unit_interval() {
        let mut entry = Entry::default();
        apply(&mut entry, &Assessment { rebuttal: 9.0, sentences: vec![] }, 100);
        assert_eq!(entry.recent, vec![1.0]);
        apply(&mut entry, &Assessment { rebuttal: -3.0, sentences: vec![] }, 101);
        assert_eq!(entry.recent.last(), Some(&0.0));
    }
}