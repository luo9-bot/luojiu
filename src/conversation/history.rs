//! 私聊对话历史的落盘与恢复
//!
//! `SharedState.contexts` 里的那份历史是 `run_tool_loop` 真正拿到的
//! `(role, content)` 消息序列，但它只活在进程里。这个模块给它一个稳定的落点：
//!
//! - **写**：先更新内存里的历史，再把这一条追加到状态库；落盘失败只告警，
//!   当前会话照常（历史丢的是下次启动时的恢复，不是这一轮的回复）。
//! - **读**：启动时把最近 72 小时的历史装回内存，旧 → 新。
//! - **遗忘**：`遗忘对话` / `重启对话` / 拉黑都走 `forget`，内存与库一起清。
//!
//! 只有私聊走这里。群聊的"较早现场"是跨用户的 `group_history`，它按
//! `current_count` 从尾部扣掉本批消息，语义与逐用户历史不同，不能共用一张表。

use crate::db;

/// 重启后愿意接回的最近对话时长（秒）
///
/// 比工作记忆的默认过期（6 小时）长，因为"接上刚才的话"通常跨一次
/// 夜间重启；比一周短，免得把上周的寒暄当成现在的话题。
const RESTORE_WINDOW_SECS: u64 = 72 * 3600;

/// 追加一条私聊历史（内存 + 状态库）
pub(crate) fn push(user_id: u64, role: &str, content: &str, max_pairs: usize) {
    crate::with_shared_state(|s| s.push_private_history(user_id, role, content, max_pairs));
    // 与内存窗口保持一致：内存里最多 max_pairs × 2 条，
    // 库里也裁到同一个上限，重启后装回来的才是同一个窗口。
    let keep = max_pairs.saturating_mul(2).max(2);
    if let Err(error) = db::db().append_private_turn(user_id, role, content, keep) {
        tracing::warn!(%error, user_id, "conversation: 私聊历史落盘失败");
    }
}

/// 启动时把最近一段私聊历史装回内存
pub(crate) fn restore(max_pairs: usize) {
    let since = crate::util::now_secs().saturating_sub(RESTORE_WINDOW_SECS) as i64;
    let turns = match db::db().private_turns_since(since) {
        Ok(turns) => turns,
        Err(error) => {
            tracing::warn!(%error, "conversation: 读取私聊历史失败，本次从空历史开始");
            return;
        }
    };
    if turns.is_empty() {
        return;
    }
    // 状态层不依赖状态库：这里把行摊平成 `(user_id, role, content)`，
    // 由 `SharedState` 只负责装回内存。
    let rows: Vec<(u64, String, String)> = turns
        .into_iter()
        .map(|turn| (turn.user_id, turn.role, turn.content))
        .collect();
    crate::with_shared_state(|s| s.restore_private_history(rows, max_pairs));
}

/// 清空一个用户的私聊历史（内存 + 状态库）
///
/// `遗忘对话`、`重启对话`、拉黑都调用它：遗忘必须是真遗忘，
/// 否则下次启动又会把刚删掉的话恢复回来。
pub(crate) fn forget(user_id: u64) {
    crate::with_shared_state(|s| s.forget_user_shared(user_id));
    if let Err(error) = db::db().clear_private_turns(user_id) {
        tracing::warn!(%error, user_id, "conversation: 清空私聊历史失败");
    }
}
