//! 主动私聊：允许名单、静默间隔与自动想起
//!
//! 回神本身只兑现她留下的想起；这里补上“想起从哪里来”：
//! 对配置允许的、已开启且未被拉黑的私聊用户，在他们安静了一段时间后
//! 替她挂起一条指向该用户的想起。说不说仍由回神里的她自己决定。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::config;
use crate::util::{self, JsonFile, MutexExt};

const PROACTIVE_FILE: &str = "proactive.json";
/// 间隔下限：防止配置成 0 后在每个维护周期里反复唤醒模型
const MIN_INTERVAL_SECS: u64 = 60;

/// 每个用户上次挂起主动想起的时间（unix 秒）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PrivateProactiveState {
    #[serde(default)]
    last_attempts: BTreeMap<u64, u64>,
}

fn state_path() -> PathBuf {
    config::data_dir().join("mind").join(PROACTIVE_FILE)
}

static STORE_LOCK: Mutex<()> = Mutex::new(());
static STORE: JsonFile = JsonFile::new(state_path, "private_proactive");

/// 这个私聊用户现在是否允许她主动开口
///
/// 同时检查配置名单、私聊是否开启、是否被拉黑；配置热更新与会话开关立即生效。
pub(crate) fn allows_private(user_id: u64) -> bool {
    if user_id == 0 {
        return false;
    }
    let cfg = config::get();
    user_id != cfg.self_qq
        && cfg.proactive.private_users.contains(&user_id)
        && crate::gate_read(|g| g.is_private_active(user_id) && !g.is_blacklisted(user_id))
}

/// 距离上次活动/上次主动尝试是否已经足够久
fn idle_enough(now: u64, last_activity: u64, interval: u64) -> bool {
    now.saturating_sub(last_activity) >= interval
}

/// 周期维护调用：为名单内且安静的活跃私聊用户挂起“主动想起”
pub(crate) fn schedule_private_thoughts() {
    let cfg = config::get();
    if cfg.proactive.private_users.is_empty() || crate::mind::is_night() {
        return;
    }
    let now = util::now_secs();
    let interval = cfg.proactive.private_interval_secs.max(MIN_INTERVAL_SECS);
    let mut planned: Vec<u64> = Vec::new();
    {
        let _guard = STORE_LOCK.lock_recover();
        let mut state: PrivateProactiveState = STORE.load();
        let mut changed = false;
        for &user_id in &cfg.proactive.private_users {
            if !allows_private(user_id) || crate::mind::wake::has_pending_target(user_id) {
                continue;
            }
            let last_turn = crate::db::db()
                .latest_private_turn_at(user_id)
                .unwrap_or_else(|error| {
                    warn!(%error, user_id, "proactive: 读取私聊最近活动时间失败，按无历史处理");
                    None
                });
            let last_attempt = state.last_attempts.get(&user_id).copied().unwrap_or(0);
            if !idle_enough(now, last_turn.unwrap_or(0).max(last_attempt), interval) {
                continue;
            }
            state.last_attempts.insert(user_id, now);
            changed = true;
            planned.push(user_id);
        }
        if changed {
            STORE.save(&state);
        }
    }
    for user_id in planned {
        let name = crate::person_info::get_display_name(user_id, 0)
            .unwrap_or_else(|| format!("QQ{user_id}"));
        let reason = format!("有阵子没和{name}聊了，突然有点想TA，想主动找TA说句话");
        let mut plan = crate::mind::WakePlan::new(crate::mind::WakeKind::Idle, now, reason)
            .with_about(user_id);
        plan.target_user = Some(user_id);
        crate::mind::add_wake_plan(plan);
        info!(user_id, "proactive: 已为活跃私聊挂起主动想起");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_must_elapse_before_next_attempt() {
        assert!(!idle_enough(1_000, 500, 600));
        assert!(idle_enough(1_100, 500, 600));
        assert!(idle_enough(10_000, 0, 7_200));
    }

    #[test]
    fn state_round_trips_last_attempts() {
        let mut state = PrivateProactiveState::default();
        state.last_attempts.insert(42, 1_234);
        let json = serde_json::to_string(&state).expect("序列化");
        let back: PrivateProactiveState = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back.last_attempts.get(&42), Some(&1_234));
    }
}
