//! 观察：把一条群消息变成对社会状态的影响
//!
//! 从 `social/mod.rs` 拆出的纯计算层：注意力衰减、线程归属/新建、提问挂起、
//! PairBond 与被忽略感。它只写 `SocialState`，不读磁盘、不开线程——
//! 感知必须在微秒级完成，"说不说"仍由她在回神里决定。

use super::*;

// ── 观察（核心逻辑，纯函数）────────────────────────────────────

/// 观察上下文：由调用方提供环境取值，保持核心逻辑可测
pub(crate) struct ObserveCtx<'a> {
    pub self_qq: u64,
    pub bot_name: &'a str,
    /// 发言者显示名（None → uid）
    pub display_name: Option<String>,
    /// 她 N 秒内是否回过这个人的话（被回应信号）
    pub is_follow_up: Box<dyn Fn(u64, u64) -> bool + 'a>,
}

/// 处理一条群消息对社会状态的影响。
///
/// 顺序：注意力 → 线程匹配归入/新建 → 提问检测 → PairBond → 被忽略感。
pub(crate) fn observe_event(
    state: &mut SocialState,
    ctx: &ObserveCtx,
    user_id: u64,
    text: &str,
    ts: u64,
) {
    if user_id == 0 || text.trim().is_empty() {
        return;
    }
    let self_qq = ctx.self_qq;
    let bot_name = ctx.bot_name;

    // ── 1. 参与者注意力：先衰减再叠加信号 ──
    let mut signal = SIGNAL_PLAIN_MESSAGE;
    if util::mentions_name(text, bot_name) {
        signal += SIGNAL_NAMED;
    }
    if ats_bot(text, self_qq) {
        signal += SIGNAL_AT;
    }
    // 之前发出、还没人接、且在等她的提问 → 她被点名了
    let waiting_on_her = state
        .topics
        .iter()
        .filter_map(|t| t.unanswered.as_ref())
        .any(|q| question_targets_bot(q, self_qq, bot_name));
    if waiting_on_her {
        signal += SIGNAL_QUESTION_TO_BOT;
    }
    // 她刚回过话，对方跟上来继续说——这是被回应
    if (ctx.is_follow_up)(user_id, ANSWERED_WINDOW_SECS) {
        signal += SIGNAL_ANSWERED_BY_PEER;
    }
    let p = state.participants.entry(user_id).or_default();
    p.attention = decay_value(p.attention, ts.saturating_sub(p.last_seen));
    p.attention = (p.attention + signal).clamp(0.0, 1.0);
    p.last_seen = ts;

    // 纯噪声（哈哈哈、纯表情、非图片形状占位）：是社交出席，但不携带话题信息。
    // 图片本身是内容，占位保留参与话题模型；只更新注意力与被忽略感。
    let text_core = crate::conversation::perception::without_placeholders(text);
    let core_chars = content_char_count(&text_core);
    let called_her = called_her(ctx, text);
    if core_chars == 0 && !called_her && !is_question(&text_core) {
        note_engagement(state, user_id, None, ctx, text, ts);
        return;
    }

    // ── 2. 线程归属：实词命中 + 时间连续性 ──
    // ≥2 实词命中随时可归入；≥1 命中且时间紧跟（≤RECENT_JOIN_SECS）也算——
    // 紧跟的回复几乎必然属于当前这条线，这正是"回复 20 秒前旧话题"的解药。
    let best = state
        .topics
        .iter()
        .rev()
        .map(|t| {
            let corpus = format!(
                "{} {}",
                t.title,
                t.transcript
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            (t.id, t.last_msg_at, topic_overlap(&corpus, &text_core))
        })
        .filter(|&(_, last_at, hits)| {
            let contiguous = last_at.is_some_and(|at| ts.saturating_sub(at) <= RECENT_JOIN_SECS);
            hits >= MATCH_THRESHOLD || (hits >= 1 && contiguous)
        })
        .max_by_key(|&(_, _, hits)| hits)
        .map(|(id, _, _)| id);

    // 短回复（实词不足，如"来/嗯/好"）：紧跟某条线时挂靠为对它的参与，
    // 不转述、不开新线；无线可依时整个忽略——单字不该成为话题。
    let short_reply = best.is_none() && core_chars < SHORT_CONTENT_CHARS;
    let attach_target = if short_reply {
        state
            .topics
            .iter()
            .filter(|t| {
                t.last_msg_at
                    .is_some_and(|at| ts.saturating_sub(at) <= RECENT_JOIN_SECS)
            })
            .max_by_key(|t| t.last_msg_at.unwrap_or(0))
            .map(|t| t.id)
    } else {
        None
    };

    let joined = best
        .map(|id| (id, true))
        .or(attach_target.map(|id| (id, false)));

    let name = ctx
        .display_name
        .clone()
        .unwrap_or_else(|| user_id.to_string());

    match joined {
        Some((id, push_line)) => {
            // ── 3. 归入/挂靠既有线程 ──
            let Some(thread) = state.topics.iter_mut().find(|t| t.id == id) else {
                // 理论不可达：id 来自同一列表的迭代；防御性跳过
                return;
            };
            // 上一条留下提问且本条发言人不同 → 这是回应，有人等的事解决了
            if thread
                .unanswered
                .as_ref()
                .is_some_and(|q| q.from != user_id)
            {
                thread.unanswered = None;
            }
            // PairBond：相邻一问一答 +0.05，同线程共同出现 +0.01
            let adjacent = thread.last_speaker.is_some_and(|prev| prev != user_id)
                && thread
                    .last_msg_at
                    .is_some_and(|at| ts.saturating_sub(at) <= ADJACENT_REPLY_SECS);
            let mates: Vec<u64> = thread
                .participants
                .iter()
                .copied()
                .filter(|&m| m != user_id)
                .collect();
            for mate in mates {
                let bond = if adjacent && thread.last_speaker == Some(mate) {
                    0.05
                } else {
                    0.01
                };
                bump_bond(&mut state.bonds, mate, user_id, bond);
            }
            if push_line {
                push_transcript(
                    &mut thread.transcript,
                    TranscriptLine {
                        speaker: user_id,
                        name,
                        text: util::truncate_chars(&text_core, CLAMP_CHARS),
                        is_bot: false,
                    },
                );
            }
            if !thread.participants.contains(&user_id) {
                thread.participants.push(user_id);
            }
            thread.intensity = (thread.intensity + INTENSITY_STEP).min(1.0);
            thread.last_active = ts;
            thread.last_speaker = Some(user_id);
            thread.last_msg_at = Some(ts);
            note_engagement(state, user_id, Some(id), ctx, text, ts);
        }
        None if short_reply => {
            // 短回复但无线可依：只算出席
            note_engagement(state, user_id, None, ctx, text, ts);
        }
        None => {
            // ── 4. 新建线程；超出上限时移除最久不活跃的 ──
            if state.topics.len() >= MAX_THREADS
                && let Some(victim) = state
                    .topics
                    .iter()
                    .min_by_key(|t| t.last_active)
                    .map(|t| t.id)
            {
                state.topics.retain(|t| t.id != victim);
            }
            let id = state.next_thread_id;
            state.next_thread_id += 1;
            state.topics.push(TopicThread {
                id,
                title: extract_title(&text_core),
                participants: vec![user_id],
                intensity: INTENSITY_SPAWN,
                last_active: ts,
                transcript: vec![TranscriptLine {
                    speaker: user_id,
                    name,
                    text: util::truncate_chars(&text_core, CLAMP_CHARS),
                    is_bot: false,
                }],
                unanswered: None,
                last_speaker: Some(user_id),
                last_msg_at: Some(ts),
            });
            note_engagement(state, user_id, Some(id), ctx, text, ts);
        }
    }

    // ── 5. 提问检测：本条是否留下一个"有人在等"的提问 ──
    if is_question(&text_core)
        && let Some(thread) = state
            .topics
            .iter_mut()
            .find(|t| t.last_speaker == Some(user_id) && t.last_msg_at == Some(ts))
    {
        thread.unanswered = Some(Question {
            from: user_id,
            text: util::truncate_chars(&text_core, CLAMP_CHARS),
        });
    }
}

/// 记录"这条消息是否接了她的话"——被忽略感在这里生长或消解
fn note_engagement(
    state: &mut SocialState,
    user_id: u64,
    joined_thread: Option<usize>,
    ctx: &ObserveCtx,
    text: &str,
    ts: u64,
) {
    let Some(trace) = &state.last_bot_speech else {
        return;
    };
    let in_window = ts.saturating_sub(trace.at) <= IGNORED_WINDOW_SECS;
    let engaged = called_her(ctx, text)
        || (ctx.is_follow_up)(user_id, IGNORED_WINDOW_SECS)
        || matches!((trace.thread_id, joined_thread), (Some(t), Some(j)) if t == j);
    if engaged {
        state.last_bot_speech = None;
        state.ignored_streak = 0;
    } else if in_window {
        state.ignored_streak = state.ignored_streak.saturating_add(1);
    }
}

fn called_her(ctx: &ObserveCtx, text: &str) -> bool {
    util::mentions_name(text, ctx.bot_name) || ats_bot(text, ctx.self_qq)
}

pub(super) fn push_transcript(transcript: &mut Vec<TranscriptLine>, line: TranscriptLine) {
    transcript.push(line);
    if transcript.len() > THREAD_MAX_MESSAGES {
        let drop = transcript.len() - THREAD_MAX_MESSAGES;
        transcript.drain(..drop);
    }
}
