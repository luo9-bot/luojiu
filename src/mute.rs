//! 群禁言状态：她说不出话的这段时间，不再调用模型，也不尝试发注定失败的消息
//! 
//! 状态由 `notice` 线程从 NapCat 的 `group_ban` 通知写入，由群聊批次线程在
//! 决策前读取；两边都不在 1ms 主循环上。禁言有截止时刻（通知带时长时），
//! 到点自动失效；通知没带时长时保持到解禁通知。落盘 `data/.../mute.json`，
//! 重启后仍知道自己在哪些群说不出话。
//! 
//! 禁言期间群里的话仍然会被听见：工作记忆在消息入口写入，群历史与感官由
//! `conversation::handler` 的只观察路径补上，解禁后下一次开口接得上。

use std::collections::HashMap;
use std::path::PathBuf;

use tracing::info;

use crate::util::CachedJson;

/// 群号 → 禁言截止毫秒时刻；`u64::MAX` 表示通知没带时长、等到解禁通知为止
type Mutes = HashMap<u64, u64>;

static MUTES: CachedJson<Mutes> = CachedJson::new(mute_path, "mute");

fn mute_path() -> PathBuf {
    crate::config::data_dir().join("mute.json")
}

fn until_for(secs: u64, now_ms: u64) -> u64 {
    match secs {
        0 => u64::MAX,
        secs => now_ms.saturating_add(secs.saturating_mul(1000)),
    }
}

fn is_active(mutes: &Mutes, group_id: u64, now_ms: u64) -> bool {
    mutes
        .get(&group_id)
        .is_some_and(|until| *until > now_ms)
}

fn record(mutes: &mut Mutes, group_id: u64, secs: u64, now_ms: u64) {
    mutes.retain(|_, until| *until > now_ms);
    mutes.insert(group_id, until_for(secs, now_ms));
}

/// 她在群 `group_id` 被禁言：`secs == 0` 表示通知没带时长
pub(crate) fn on_muted(group_id: u64, secs: u64, now_ms: u64) {
    if group_id == 0 {
        return;
    }
    MUTES.update(|mutes| record(mutes, group_id, secs, now_ms));
    info!(group_id, secs, "mute: 她被禁言，暂停群里的模型调用与发言");
}

/// 她在群 `group_id` 被解禁
pub(crate) fn on_unmuted(group_id: u64) {
    if group_id == 0 {
        return;
    }
    MUTES.update(|mutes| mutes.remove(&group_id));
    info!(group_id, "mute: 禁言状态已清除");
}

/// 这个群此刻是否让她说不出话
pub(crate) fn is_muted(group_id: u64, now_ms: u64) -> bool {
    group_id > 0 && MUTES.with_mut(|mutes| is_active(mutes, group_id, now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_mute_expires_at_its_deadline() {
        let now = 1_000_000;
        let mut mutes = Mutes::new();
        record(&mut mutes, 20_001, 600, now);
        assert!(is_active(&mutes, 20_001, now + 599_999));
        assert!(!is_active(&mutes, 20_001, now + 600_000), "到点应当自动恢复");
        assert!(!is_active(&mutes, 20_002, now), "别的群不受影响");
    }

    #[test]
    fn unknown_duration_waits_for_the_lift_notice() {
        let mut mutes = Mutes::new();
        record(&mut mutes, 20_001, 0, 100);
        assert!(is_active(&mutes, 20_001, u64::MAX - 1));
        assert!(mutes.remove(&20_001).is_some());
        assert!(!is_active(&mutes, 20_001, 200));
    }

    #[test]
    fn a_new_mute_prunes_expired_groups() {
        let mut mutes = Mutes::new();
        record(&mut mutes, 1, 10, 1_000);
        record(&mut mutes, 2, 60, 100_000);
        assert!(!mutes.contains_key(&1), "过期条目应当被清掉");
        assert!(is_active(&mutes, 2, 100_000));
    }

    #[test]
    fn state_round_trips_as_json() {
        let mut mutes = Mutes::new();
        record(&mut mutes, 20_001, 60, 1_000);
        let json = serde_json::to_string(&mutes).expect("序列化");
        let restored: Mutes = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(restored.get(&20_001), Some(&61_000));
    }
}
