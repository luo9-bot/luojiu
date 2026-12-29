//! 消息发送：底层发送、打字延迟、安全检查
//!
//! AI 回复保留模型的自然短气泡，单个气泡超过
//! `style.max_reply_chars` 才按标点自然断句（最多 4 条）；系统消息仍按 |^| 和换行原样分段。
//! 发送端同时负责节奏：打字速度受电量/节律/注意力影响，首条消息前有思考延迟，
//! 气泡间隔按下一条的字数模拟"先把下一条打完再发"的真人节奏。
//!
//! 节奏等待必须发生在**决策之外**：群聊批次由一个串行队列线程处理，
//! 如果发送时在那里 `sleep` 打字时间，同一个群里后到的消息就要排队
//! 等她"打完字"——实测用户消息要等 5~12 秒才被看见。因此对外暴露的
//! `safe_send` 只同步做安全检查，真正的发送（含等待）交给独立线程。

use luo9_sdk::Bot;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use tracing::{info, warn};

use super::segments::{clean_reply, normalize_segment_sep, shape_ai_reply, split_segments};
use super::timing::ResponseTiming;
use crate::anti_injection;
use crate::config;
use crate::util::MutexExt;

/// 每条会话（群或私聊）的发送锁
///
/// 发送现在跑在独立线程里，而"她的一次回复"可能分成几条气泡、
/// 泡与泡之间还有打字间隔。没有这把锁，两轮回复的线程会在间隔里
/// 交错，群里看到的是甲句、乙句、甲句。锁只保护发送序列本身——
/// 决策线程从不等待它。
fn send_locks() -> &'static Mutex<HashMap<u64, &'static Mutex<()>>> {
    static LOCKS: OnceLock<Mutex<HashMap<u64, &'static Mutex<()>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn conversation_key(group_id: u64, user_id: u64) -> u64 {
    if group_id > 0 { group_id } else { user_id }
}

/// 取得该会话的发送锁；等待时打印一次告警（正常情况不该等）
fn lock_conversation(key: u64) -> MutexGuard<'static, ()> {
    let cell: &'static Mutex<()> = {
        let mut locks = send_locks().lock_recover();
        locks
            .entry(key)
            .or_insert_with(|| Box::leak(Box::new(Mutex::new(()))))
    };
    match cell.try_lock() {
        Ok(guard) => guard,
        Err(_) => {
            warn!(key, "sender: 上一条还在发，等它发完");
            cell.lock_recover()
        }
    }
}

/// 发送载荷：带引用时在前面接上 QQ 引用段（群聊与私聊通用）
fn reply_payload(text: &str, quote: Option<i64>) -> String {
    match quote {
        Some(message_id) => format!("[CQ:reply,id={message_id}]{text}"),
        None => text.to_string(),
    }
}

/// 底层发送：发送单条原始消息（不分割、无延迟）
///
/// `quote` 只在第一条气泡上生效；工作记忆里记的仍是她说的话本身。
fn raw_send_msg(group_id: u64, user_id: u64, text: &str, quote: Option<i64>) {
    if group_id > 0 {
        info!(group_id, user_id, content = text, ?quote, "send: group msg");
        let msg = crate::util::to_c_string(reply_payload(text, quote));
        Bot::send_group_msg(group_id, msg);
        crate::working_memory::record_bot_reply(group_id, text);
    } else {
        info!(user_id, content = text, ?quote, "send: private msg");
        let msg = crate::util::to_c_string(reply_payload(text, quote));
        Bot::send_private_msg(user_id, msg);
    }
}

/// 按她的状态构建当前打字节奏
fn current_timing() -> ResponseTiming {
    let cfg = config::get();
    let mut timing = ResponseTiming::default();
    if !cfg.humanity.response_timing_enabled {
        return timing;
    }
    let battery_level = if cfg.humanity.social_battery_enabled {
        crate::social_battery::load().level / cfg.humanity.battery_capacity
    } else {
        0.7
    };
    let circadian_energy = if cfg.humanity.circadian_enabled {
        crate::circadian::get_energy_multiplier()
    } else {
        0.7
    };
    let attention_level = if cfg.humanity.attention_enabled {
        crate::conversation::attention::load_attention().attention_level
    } else {
        0.7
    };
    timing.update_modifiers(battery_level, circadian_energy, attention_level);
    // 手上的事占着注意力：回消息慢半拍是真实的代价，不是抖动参数
    let absorbed = 1.0 - 0.35 * crate::activity::occupancy();
    timing.speed_modifier = (timing.speed_modifier * absorbed).clamp(0.3, 1.5);
    timing
}

/// 发送消息，带打字模拟延迟（阻塞当前线程）
///
/// `incoming` 是这条回复在回应的原文——用来估算"读完对方的话"的时间。
pub(crate) fn send_with_typing(
    group_id: u64,
    user_id: u64,
    reply: &str,
    incoming: &str,
    quote: Option<i64>,
) {
    let _guard = lock_conversation(conversation_key(group_id, user_id));
    let cfg = config::get();
    let timing = current_timing();

    let normalized = normalize_segment_sep(reply);
    let parts = shape_ai_reply(&normalized, cfg.style.max_reply_chars);
    let cap = cfg.conversation.max_typing_delay_ms;

    for (i, text) in parts.iter().enumerate() {
        if i == 0 {
            // 第一条消息前应用思考延迟
            let delay = timing.calculate_delay(text, incoming, cap);
            if delay > 0 && !crate::shutdown::sleep(Duration::from_millis(delay.min(cap))) {
                return;
            }
        }

        // 只有第一条气泡带引用：一次回复引一次就够了
        raw_send_msg(group_id, user_id, text, quote.filter(|_| i == 0));

        // 段间隔 = 打下一条消息所需的时间：真人要先把下一条打完才发出来
        if let Some(next) = parts.get(i + 1) {
            let delay_ms = timing.calculate_delay(next, "", cap).min(cap);
            if delay_ms > 0 && !crate::shutdown::sleep(Duration::from_millis(delay_ms)) {
                return;
            }
        }
    }
}

/// 系统消息发送（无延迟）：按 |^| 和换行原样分割，不做 AI 气泡合并
pub(crate) fn send_msg(group_id: u64, user_id: u64, text: &str) {
    let normalized = normalize_segment_sep(text);
    let segments = split_segments(&normalized);
    for segment in &segments {
        raw_send_msg(group_id, user_id, segment, None);
    }
}

/// 依次发送气泡，气泡之间带随机节奏（避免机械同秒连发）
fn send_rhythmic_segments(
    group_id: u64,
    user_id: u64,
    segments: &[String],
    quote: Option<i64>,
) {
    let _guard = lock_conversation(conversation_key(group_id, user_id));
    for (i, segment) in segments.iter().enumerate() {
        raw_send_msg(group_id, user_id, segment, quote.filter(|_| i == 0));
        if i + 1 < segments.len() {
            let delay_ms = 600 + fastrand::u64(0..1200);
            if !crate::shutdown::sleep(Duration::from_millis(delay_ms)) {
                return;
            }
        }
    }
}

/// AI 的安静发送：按气泡整形后带节奏发出去
fn send_ai_msg_rhythmic(group_id: u64, user_id: u64, text: &str, quote: Option<i64>) {
    let normalized = normalize_segment_sep(text);
    let segments = shape_ai_reply(&normalized, config::get().style.max_reply_chars);
    send_rhythmic_segments(group_id, user_id, &segments, quote);
}

/// 系统消息的安静发送：逐行/分段原样投递，不做 AI 气泡合并
fn send_system_msg_rhythmic(group_id: u64, user_id: u64, text: &str) {
    let normalized = normalize_segment_sep(text);
    let segments = split_segments(&normalized);
    send_rhythmic_segments(group_id, user_id, &segments, None);
}

/// 输出安全检查结果
enum OutputScreen {
    /// 原样通过
    Pass(String),
    /// 被拦截但允许发送脱敏版本
    Sanitized(String),
    /// 被拦截且没有可用文本
    Blocked,
}

/// 统一出口安全检查：清理标签/emoji 并过防注入滤壳
fn screen_output(group_id: u64, user_id: u64, reply: &str) -> OutputScreen {
    let cleaned = clean_reply(reply);
    let cfg = config::get();
    let check = anti_injection::check_output(user_id, &cleaned, &cfg.anti_injection);
    if check.passed {
        return OutputScreen::Pass(cleaned);
    }
    warn!(
        user_id,
        group_id,
        issues = ?check.issues,
        action = ?check.action,
        "sender: 消息被安全系统拦截"
    );
    match check.sanitized {
        Some(sanitized) => OutputScreen::Sanitized(sanitized),
        None => OutputScreen::Blocked,
    }
}

/// 安全发送 AI 生成的消息：clean_reply + check_output + 气泡整形 + 打字延迟
///
/// `incoming` 是她正在回应的原文（用于估算阅读时间）；传空串表示
/// 没有具体原文（主动消息、表情包后的补话）。
///
/// **本函数不阻塞**：安全检查在这里同步做完，节奏等待与实际发送交给
/// 独立线程。这样群聊的串行决策线程不会因为"她正在打字"而卡住，
/// 后到的消息能立刻进入下一轮判断。返回 false 表示内容被安全系统拦截。
/// 第一条气泡可引用 `quote` 指向的消息（群聊与私聊通用）。
pub(crate) fn safe_send_quoting(
    group_id: u64,
    user_id: u64,
    reply: &str,
    incoming: &str,
    quote: Option<i64>,
) -> bool {
    match screen_output(group_id, user_id, reply) {
        OutputScreen::Pass(cleaned) => {
            spawn_typed_send(group_id, user_id, cleaned, incoming.to_string(), quote);
            true
        }
        OutputScreen::Sanitized(sanitized) => {
            spawn_typed_send(group_id, user_id, sanitized, incoming.to_string(), quote);
            false
        }
        OutputScreen::Blocked => false,
    }
}

/// 在独立线程里按她的节奏把消息发出去
fn spawn_typed_send(
    group_id: u64,
    user_id: u64,
    reply: String,
    incoming: String,
    quote: Option<i64>,
) {
    crate::logging::spawn(move || {
        send_with_typing(group_id, user_id, &reply, &incoming, quote);
    });
}

/// 安静版安全发送 AI 消息：无打字延迟，同样不阻塞调用方；
/// 第一条气泡可引用 `quote` 指向的消息（群聊与私聊通用）
pub(crate) fn safe_send_quiet_quoting(
    group_id: u64,
    user_id: u64,
    reply: &str,
    quote: Option<i64>,
) -> bool {
    match screen_output(group_id, user_id, reply) {
        OutputScreen::Pass(cleaned) => {
            crate::logging::spawn(move || send_ai_msg_rhythmic(group_id, user_id, &cleaned, quote));
            true
        }
        OutputScreen::Sanitized(sanitized) => {
            crate::logging::spawn(move || {
                send_ai_msg_rhythmic(group_id, user_id, &sanitized, quote)
            });
            false
        }
        OutputScreen::Blocked => false,
    }
}

/// 安全发送系统消息（提醒等）：逐行/分段原样投递，同样不阻塞调用方
pub(crate) fn safe_send_system_quiet(group_id: u64, user_id: u64, reply: &str) -> bool {
    match screen_output(group_id, user_id, reply) {
        OutputScreen::Pass(cleaned) => {
            crate::logging::spawn(move || send_system_msg_rhythmic(group_id, user_id, &cleaned));
            true
        }
        OutputScreen::Sanitized(sanitized) => {
            crate::logging::spawn(move || {
                send_system_msg_rhythmic(group_id, user_id, &sanitized)
            });
            false
        }
        OutputScreen::Blocked => false,
    }
}

#[cfg(test)]
mod tests {
    use super::reply_payload;

    #[test]
    fn quote_is_prefixed_as_cq_segment() {
        assert_eq!(reply_payload("好呀", Some(42)), "[CQ:reply,id=42]好呀");
        assert_eq!(reply_payload("好呀", None), "好呀");
        // NapCat 的消息号会是负数，原样写进引用段
        assert_eq!(reply_payload("好呀", Some(-7)), "[CQ:reply,id=-7]好呀");
    }
}