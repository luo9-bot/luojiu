//! 表达提取：从群聊消息中学习语言风格与黑话
//!
//! 学习素材先在内存里按群累计（每群最多 `PENDING_MAX` 条），凑够 `MIN_MESSAGES`
//! 条且距上次尝试超过 `LEARN_INTERVAL_SECS` 才调用模型；同一群同一时刻只允许
//! 一个学习任务在跑。模型失败或返回不可解析时保留这批素材，下次再试，不再因为
//! 只有零散几批消息就永远学不到，也不会一次失败就把素材丢掉。
//!
//! 表达与黑话都按来源群归并：同一个群的相似表达累计次数，别的群各自保留自己的
//! 一份（`source_group == 0` 的旧通用条目视为全局经验）。这样 A 群学到的梗不会
//! 变成 B 群的计数，也不会因为别的群学过就跳过本群。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use tracing::{debug, info, warn};

use super::in_group;
use super::store::*;
use crate::util::MutexExt;

/// 一条待学习的用户群聊发言（只在内存里排队，不落盘）
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingMessage {
    user_id: u64,
    text: String,
}

impl PendingMessage {
    fn render(&self) -> String {
        format!("[{}] {}", self.user_id, self.text)
    }
}

/// 每群还没凑够一次学习的素材
static PENDING: OnceLock<Mutex<HashMap<u64, Vec<PendingMessage>>>> = OnceLock::new();
/// 正在学习的群：同群同一时刻只跑一次模型，避免重复学习与反复计费
static LEARNING: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
/// 上次尝试学习的时刻（失败也按同一间隔退避，不每条消息都打模型）
static LAST_ATTEMPT: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<u64, Vec<PendingMessage>>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn learning() -> &'static Mutex<HashSet<u64>> {
    LEARNING.get_or_init(|| Mutex::new(HashSet::new()))
}

fn last_attempt() -> &'static Mutex<HashMap<u64, u64>> {
    LAST_ATTEMPT.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 单飞守卫：线程正常结束或 panic 都会把群从进行中集合移除
struct LearningGuard(u64);

impl Drop for LearningGuard {
    fn drop(&mut self) {
        learning().lock_recover().remove(&self.0);
    }
}

fn try_begin_learning(group_id: u64) -> Option<LearningGuard> {
    let mut guard = learning().lock_recover();
    guard.insert(group_id).then_some(LearningGuard(group_id))
}

fn should_attempt(group_id: u64, now: u64) -> bool {
    let mut attempts = last_attempt().lock_recover();
    if now.saturating_sub(attempts.get(&group_id).copied().unwrap_or(0)) < LEARN_INTERVAL_SECS {
        return false;
    }
    attempts.insert(group_id, now);
    attempts.retain(|_, at| now.saturating_sub(*at) < LEARN_INTERVAL_SECS * 8);
    true
}

/// 只留下归属明确、非她自己、不在学习黑名单、带文字内容的用户发言：剥 emoji、压空白、限长
fn clean_messages(
    self_qq: u64,
    excluded: &[u64],
    messages: &[(u64, String)],
) -> Vec<PendingMessage> {
    messages
        .iter()
        .filter(|(user_id, _)| *user_id > 0 && (self_qq == 0 || *user_id != self_qq))
        .filter(|(user_id, _)| !excluded.contains(user_id))
        .filter_map(|(user_id, raw)| {
            let stripped = crate::emoji::strip_emoji(raw);
            let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
            if collapsed.is_empty() || crate::emoji::is_emoji_only(&collapsed) {
                return None;
            }
            Some(PendingMessage {
                user_id: *user_id,
                text: crate::util::truncate_with_ellipsis(&collapsed, MESSAGE_MAX_CHARS),
            })
        })
        .collect()
}

fn append_pending(
    pending: &mut HashMap<u64, Vec<PendingMessage>>,
    group_id: u64,
    messages: Vec<PendingMessage>,
) {
    if messages.is_empty() {
        return;
    }
    let bucket = pending.entry(group_id).or_default();
    bucket.extend(messages);
    if bucket.len() > PENDING_MAX {
        let drop = bucket.len() - PENDING_MAX;
        bucket.drain(..drop);
    }
}

fn take_pending(group_id: u64) -> Vec<PendingMessage> {
    pending().lock_recover().remove(&group_id).unwrap_or_default()
}

/// 学习失败时把这批素材放回去，并接在学习期间新到的素材前面
fn restore_pending(group_id: u64, messages: Vec<PendingMessage>) {
    let mut guard = pending().lock_recover();
    let bucket = guard.entry(group_id).or_default();
    let mut merged = messages;
    merged.append(bucket);
    if merged.len() > PENDING_MAX {
        let drop = merged.len() - PENDING_MAX;
        merged.drain(..drop);
    }
    *bucket = merged;
}

/// 模型给出的学习结果整理成结构化候选
#[derive(Debug, Default)]
struct LearnedCandidates {
    expressions: Vec<(String, String)>,
    jargons: Vec<(String, JargonType, String)>,
}

/// 本轮实际写入的学习结果计数
#[derive(Debug, Default, PartialEq, Eq)]
struct LearnStats {
    expressions_added: usize,
    expressions_merged: usize,
    jargons_added: usize,
    jargons_merged: usize,
}

fn parse_learned(parsed: &serde_json::Value) -> LearnedCandidates {
    let mut out = LearnedCandidates::default();
    if let Some(expressions) = parsed.get("expressions").and_then(|v| v.as_array()) {
        for expr in expressions {
            let situation = expr
                .get("situation")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let style = expr
                .get("style")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !situation.is_empty() && !style.is_empty() {
                out.expressions
                    .push((situation.to_string(), style.to_string()));
            }
        }
    }
    if let Some(jargons) = parsed.get("jargon").and_then(|v| v.as_array()) {
        for jargon in jargons {
            let content = jargon
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let kind = match jargon.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                "pinyin" => JargonType::Pinyin,
                "english" => JargonType::English,
                "chinese" => JargonType::Chinese,
                _ => continue,
            };
            if !content.is_empty() {
                out.jargons.push((content.to_string(), kind, String::new()));
            }
        }
    }
    out
}

/// 只在该群还没有这条黑话时查含义：查含义本身也是一次模型调用
fn resolve_jargon_meanings(
    group_id: u64,
    candidates: &mut LearnedCandidates,
    lines: &[String],
) {
    let snapshot = load_store();
    let mut seen = HashSet::new();
    for (content, _, meaning) in &mut candidates.jargons {
        if !meaning.is_empty() || !seen.insert(content.clone()) {
            continue;
        }
        let already_known = snapshot
            .jargon
            .iter()
            .any(|entry| entry.content == *content && in_group(entry.source_group, group_id));
        if !already_known {
            *meaning = infer_jargon_meaning(content, lines);
        }
    }
}

fn apply_learned(
    store: &mut LearnerStore,
    group_id: u64,
    candidates: &LearnedCandidates,
) -> LearnStats {
    let mut stats = LearnStats::default();
    for (situation, style) in &candidates.expressions {
        if let Some(existing) = store.expressions.iter_mut().find(|entry| {
            in_group(entry.source_group, group_id)
                && text_sim(&entry.situation, situation) > SIMILARITY_THRESHOLD
                && text_sim(&entry.style, style) > SIMILARITY_THRESHOLD
        }) {
            existing.count += 1;
            stats.expressions_merged += 1;
        } else {
            store.expressions.push(ExpressionHabit {
                situation: situation.clone(),
                style: style.clone(),
                count: 1,
                source_group: group_id,
            });
            stats.expressions_added += 1;
        }
    }
    for (content, kind, meaning) in &candidates.jargons {
        if let Some(existing) = store
            .jargon
            .iter_mut()
            .find(|entry| entry.content == *content && in_group(entry.source_group, group_id))
        {
            if existing.meaning.is_empty() && !meaning.is_empty() {
                existing.meaning = meaning.clone();
            }
            stats.jargons_merged += 1;
        } else {
            store.jargon.push(JargonEntry {
                content: content.clone(),
                jargon_type: kind.clone(),
                meaning: meaning.clone(),
                source_group: group_id,
            });
            stats.jargons_added += 1;
        }
    }
    stats
}

/// 真的调用一次模型并把通过解析的结果写入状态库
fn learn_batch(
    group_id: u64,
    now: u64,
    batch: &[PendingMessage],
) -> Result<LearnStats, String> {
    let lines: Vec<String> = batch.iter().map(PendingMessage::render).collect();
    let persona = crate::config::prompt();
    let persona_constraint = if persona.is_empty() {
        "只提取符合一般社交礼仪的表达。".to_string()
    } else {
        format!(
            "重要约束：只提取符合以下人设的表达，不符合的直接忽略：\n{}\n\
             提取的表达应该与上述人设的性格、语气、风格一致。\
             如果某个表达与人设冲突（比如温柔的人设不应该学毒舌），不要提取。",
            persona
        )
    };

    let prompt_template = crate::prompt::PromptManager::get().raw("learn_style");
    let prompt = prompt_template.replace("{persona_constraint}", &persona_constraint);
    let content = format!("群聊消息:\n{}", lines.join("\n"));

    debug!(group_id, msg_count = batch.len(), "learner: starting");
    let response = crate::ai::analyze(crate::ai::ModelTier::Fast, &prompt, &content).map_err(|e| e.to_string())?;
    let json_str =
        crate::ai::extract_json(&response).ok_or_else(|| "模型输出里没有 JSON".to_string())?;
    let parsed = serde_json::from_str::<serde_json::Value>(&json_str)
        .map_err(|e| format!("模型 JSON 解析失败: {e}"))?;
    if !parsed.is_object() {
        return Err("模型输出的 JSON 不是对象".to_string());
    }

    let mut candidates = parse_learned(&parsed);
    resolve_jargon_meanings(group_id, &mut candidates, &lines);
    let stats = update_store(|store| {
        let stats = apply_learned(store, group_id, &candidates);
        store.last_learned.insert(group_id, now);
        stats
    });
    Ok(stats)
}

/// 后台累计入口：每条群批次把素材放进待学习桶，凑够一批且到间隔才真正学习
pub(crate) fn learn_from_messages(group_id: u64, messages: &[(u64, String)]) {
    if group_id == 0 {
        return;
    }
    let cfg = crate::config::get();
    let cleaned = clean_messages(cfg.self_qq, &cfg.learner.exclude_users, messages);
    if cleaned.is_empty() {
        return;
    }
    {
        let mut guard = pending().lock_recover();
        append_pending(&mut guard, group_id, cleaned);
    }

    let ready = pending()
        .lock_recover()
        .get(&group_id)
        .is_some_and(|items| items.len() >= MIN_MESSAGES);
    if !ready {
        return;
    }
    let Some(_guard) = try_begin_learning(group_id) else {
        return;
    };
    let now = crate::util::now_secs();
    if !should_attempt(group_id, now) {
        return;
    }
    let batch = take_pending(group_id);
    if batch.len() < MIN_MESSAGES {
        restore_pending(group_id, batch);
        return;
    }

    match learn_batch(group_id, now, &batch) {
        Ok(stats) => {
            info!(
                group_id,
                samples = batch.len(),
                expressions_added = stats.expressions_added,
                expressions_merged = stats.expressions_merged,
                jargons_added = stats.jargons_added,
                jargons_merged = stats.jargons_merged,
                "learner: 学习了一批群聊表达素材"
            );
        }
        Err(error) => {
            warn!(
                group_id,
                samples = batch.len(),
                error = %error,
                "learner: 学习失败，素材保留待下次重试"
            );
            restore_pending(group_id, batch);
        }
    }
}

fn text_sim(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let ca: Vec<char> = a.chars().collect();
    let cb: HashSet<char> = b.chars().collect();
    ca.iter().filter(|c| cb.contains(c)).count() as f64 / ca.len().max(1) as f64
}

/// 使用 LLM 推断黑话含义；上下文里没出现这个词就不浪费一次调用
fn infer_jargon_meaning(jargon: &str, context_lines: &[String]) -> String {
    let context: Vec<&str> = context_lines
        .iter()
        .filter(|line| line.contains(jargon))
        .take(3)
        .map(String::as_str)
        .collect();
    if context.is_empty() {
        return String::new();
    }

    let prompt = format!(
        "在以下对话上下文中，\"{}\" 是什么意思？\n\n\
         上下文：\n{}\n\n\
         用一句话简短解释这个词的含义。如果无法确定，返回空。",
        jargon,
        context.join("\n")
    );

    match crate::ai::analyze(crate::ai::ModelTier::Fast, "", &prompt) {
        Ok(response) => {
            let trimmed = response.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 60 {
                String::new()
            } else {
                trimmed.to_string()
            }
        }
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(uid: u64, text: &str) -> (u64, String) {
        (uid, text.to_string())
    }

    #[test]
    fn clean_messages_skips_unknown_bot_empty_and_emoji_only() {
        let long = format!("长{}", "啊".repeat(MESSAGE_MAX_CHARS * 2));
        let raw = vec![
            msg(0, "没有主人"),
            msg(999, "她自己说的话"),
            msg(10001, "   "),
            msg(10001, "😀🎉"),
            msg(10002, "今天  \n 吃火锅"),
            msg(10003, &long),
        ];
        let cleaned = clean_messages(999, &[], &raw);
        let without_excluded = clean_messages(999, &[10002], &raw);
        assert!(without_excluded.iter().all(|m| m.user_id != 10002));
        assert_eq!(cleaned.len(), 2);
        assert_eq!(cleaned[0].user_id, 10002);
        assert_eq!(cleaned[0].text, "今天 吃火锅");
        assert!(cleaned[1].text.chars().count() <= MESSAGE_MAX_CHARS + 1);
        assert!(cleaned[1].text.ends_with('…'));
    }

    #[test]
    fn pending_keeps_the_newest_when_it_overflows() {
        let mut map: HashMap<u64, Vec<PendingMessage>> = HashMap::new();
        for i in 0..(PENDING_MAX + 5) {
            append_pending(
                &mut map,
                20001,
                vec![PendingMessage {
                    user_id: 1,
                    text: format!("m{i}"),
                }],
            );
        }
        let items = map.get(&20001).expect("应有待学习素材");
        assert_eq!(items.len(), PENDING_MAX);
        assert_eq!(items.first().unwrap().text, "m5");
        assert_eq!(
            items.last().unwrap().text,
            format!("m{}", PENDING_MAX + 4)
        );
    }

    #[test]
    fn learned_items_are_merged_only_inside_their_source_group() {
        let mut store = LearnerStore::default();
        let first = LearnedCandidates {
            expressions: vec![("被夸奖时".into(), "先损对方一句再收下".into())],
            jargons: vec![("典".into(), JargonType::Chinese, "形容很典型".into())],
        };
        let s1 = apply_learned(&mut store, 20001, &first);
        assert_eq!(
            s1,
            LearnStats {
                expressions_added: 1,
                expressions_merged: 0,
                jargons_added: 1,
                jargons_merged: 0,
            }
        );

        let second = apply_learned(&mut store, 20001, &first);
        assert_eq!(second.expressions_merged, 1);
        assert_eq!(second.expressions_added, 0);
        assert_eq!(second.jargons_merged, 1);
        assert_eq!(second.jargons_added, 0);
        assert_eq!(store.expressions.len(), 1);
        assert_eq!(store.expressions[0].count, 2, "同群的相似表达累计次数");

        let other = apply_learned(&mut store, 20002, &first);
        assert_eq!(other.expressions_added, 1);
        assert_eq!(other.jargons_added, 1);
        assert_eq!(store.expressions.len(), 2, "别的群各自保留一份");
        assert_eq!(store.jargon.len(), 2);
        assert_eq!(store.expressions[0].source_group, 20001);
        assert_eq!(store.expressions[1].source_group, 20002);
    }

    #[test]
    fn parse_learned_skips_incomplete_or_unknown_items() {
        let parsed = serde_json::json!({
            "expressions": [
                {"situation": "被夸时", "style": "嘴硬"},
                {"situation": "", "style": "丢弃"},
                {"situation": "缺风格"}
            ],
            "jargon": [
                {"content": "yyds", "type": "english"},
                {"content": "unknown", "type": "mystery"},
                {"content": "", "type": "chinese"}
            ]
        });
        let candidates = parse_learned(&parsed);
        assert_eq!(
            candidates.expressions,
            vec![("被夸时".to_string(), "嘴硬".to_string())]
        );
        assert_eq!(candidates.jargons.len(), 1);
        assert_eq!(candidates.jargons[0].0, "yyds");
        assert_eq!(candidates.jargons[0].1, JargonType::English);
    }
}
