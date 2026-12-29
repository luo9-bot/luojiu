use std::collections::{HashMap, HashSet};
use std::time::Instant;

use super::debounce::{CoalescePolicy, Scenario, Window};
use super::shared::CtxKey;

/// 对话流：聚合的粒度是"一段正在进行的对话"，不是"某个人"
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum StreamKey {
    Group(u64),
    Private(u64),
}

impl StreamKey {
    fn of(key: CtxKey) -> Self {
        match key {
            (group, _) if group > 0 => Self::Group(group),
            (_, user) => Self::Private(user),
        }
    }

    /// 当前这段对话属于哪一档场景：私聊优先，其次被点名、续聊、旁观
    fn scenario(self, urgent: bool, active_groups: &HashSet<u64>) -> Scenario {
        match self {
            Self::Private(_) => Scenario::Private,
            Self::Group(_) if urgent => Scenario::Called,
            Self::Group(group) if active_groups.contains(&group) => Scenario::Active,
            Self::Group(_) => Scenario::Ambient,
        }
    }
}

/// 一个对话流此刻的聚合现场
struct StreamSnapshot {
    /// 流里最老一条的到达时刻
    oldest: Instant,
    /// 流里最新一条的到达时刻
    newest: Instant,
    /// 有没有人点名找她——被点名不等窗口
    urgent: bool,
}

impl StreamSnapshot {
    fn absorb(&mut self, batch: &MessageBatch) {
        self.oldest = self.oldest.min(batch.created);
        self.newest = self.newest.max(batch.last_update);
        self.urgent |= batch.urgent;
    }

    /// 这段话在给定窗口下是不是已经"说完了"，或者再不看就太迟钝了
    fn is_ready(&self, now: Instant, window: Window) -> bool {
        window.is_ready(now, self.oldest, self.newest)
    }
}

/// 批次里的一句话
///
/// 早先批次是"一段拼好的文本 + 三个平行数组"（工作记忆行 / 到达秒 / 到达毫秒），
/// 于是"撤回一句"无从下手：正文已经粘成一整块，只能整批作废。逐条记下来以后，
/// 每条消息都有自己的身份（消息号）、到达时刻与工作记忆行——撤回只丢掉那一条，
/// 同一批里别人的话原样留着。
///
/// 到达时刻要存两份：`Instant` 精确到亚秒但不可与其它时间来源比较，
/// `arrived_at` 只有秒级精度，跨用户排序还需要一份毫秒级、可比较的时刻，
/// 否则同一秒内两个人的话谁先谁后只能靠 HashMap 迭代顺序决定。
#[derive(Debug, Clone)]
struct BatchLine {
    /// QQ 消息号（有符号，可为负）；0 表示这条消息没有身份（适配器没带），不参与撤回
    message_id: i64,
    text: String,
    /// 工作记忆行 id；0 表示没进工作记忆（私聊）
    entry_id: u64,
    /// 到达时刻（unix 秒）——批次合并后用于还原真实发言顺序
    arrived_at: u64,
    /// 到达毫秒（用于把同一秒内的发言排出确定顺序）
    arrived_at_ms: u64,
}

/// 消息批次 (合并一段时间内的连续消息)
pub(crate) struct MessageBatch {
    lines: Vec<BatchLine>,
    /// 这批第一条的到达时刻——硬上限从这里起算
    created: Instant,
    last_update: Instant,
    /// 有人点名找她（@ 或叫名字）：整批立刻交出去，不等静默窗口
    urgent: bool,
}

impl MessageBatch {
    fn push(&mut self, line: BatchLine, now: Instant, urgent: bool) {
        self.last_update = now;
        self.urgent |= urgent;
        let index = self
            .lines
            .partition_point(|existing| existing.arrived_at_ms <= line.arrived_at_ms);
        self.lines.insert(index, line);
    }
}

/// 从批次缓冲里取出的一批消息（交给群聊/私聊处理管线）
#[derive(Debug, Clone)]
pub(crate) struct TakenBatch {
    /// 合并后的消息文本
    pub messages: String,
    /// 每条消息的 QQ 消息号（0 表示没有），引用回复用
    pub message_ids: Vec<i64>,
    /// 每条消息对应的工作记忆写入时间戳（秒）
    pub entry_ids: Vec<u64>,
    /// 每条消息的到达时刻（秒）
    pub arrived_at: Vec<u64>,
    /// 每条消息的到达毫秒（排序用）
    pub arrived_at_ms: Vec<u64>,
}

impl TakenBatch {
    /// 这批消息最早到达的时刻（秒，找不到时取当前时间）
    pub(crate) fn first_arrival(&self) -> u64 {
        self.arrived_at
            .first()
            .copied()
            .unwrap_or_else(crate::util::now_secs)
    }

    /// 排序用的到达时刻（毫秒）
    pub(crate) fn sort_key_ms(&self) -> u64 {
        self.arrived_at_ms
            .first()
            .copied()
            .unwrap_or_else(crate::util::now_millis)
    }
}

// ── 批次缓冲：1ms 主循环线程独占 ──────────────────────────────

/// 待处理消息的批次缓冲
///
/// 只在主循环线程上读写：批次里存着 `Instant`，且"到期即取走"的语义
/// 依赖单一线程顺序。后台线程（admin HTTP、消息队列）不得触碰它——
/// 关闭一个对话不需要清空缓冲，主循环读门禁状态时自然会丢弃它。
#[derive(Default)]
pub(crate) struct BatchBuffer {
    batches: HashMap<CtxKey, MessageBatch>,
}

impl BatchBuffer {
    /// 当前是否有尚未取走的批次（主循环空转时跳过取配置与锁）
    pub(crate) fn is_empty(&self) -> bool {
        self.batches.is_empty()
    }

    pub(crate) fn append_at(
        &mut self,
        key: (u64, u64),
        message_id: i64,
        message: &str,
        entry_id: u64,
        urgent: bool,
        arrived_at_ms: u64,
    ) {
        let now = Instant::now();
        let line = BatchLine {
            message_id,
            text: message.to_string(),
            entry_id,
            arrived_at: arrived_at_ms / 1000,
            arrived_at_ms,
        };
        match self.batches.get_mut(&key) {
            Some(batch) => batch.push(line, now, urgent),
            None => {
                self.batches.insert(
                    key,
                    MessageBatch {
                        lines: vec![line],
                        created: now,
                        last_update: now,
                        urgent,
                    },
                );
            }
        }
    }

    /// 摘掉已经撤回的消息，返回摘掉的条数
    ///
    /// 一条不剩的批次直接丢掉：空批次交出去只会让她对着一片空白说话。
    pub(crate) fn retract(&mut self, recalled: &[crate::recall::Recalled]) -> usize {
        if recalled.is_empty() {
            return 0;
        }
        let mut removed = 0;
        self.batches.retain(|&(group_id, user_id), batch| {
            let before = batch.lines.len();
            batch.lines.retain(|line| {
                !recalled
                    .iter()
                    .any(|item| item.matches(group_id, user_id, line.message_id))
            });
            removed += before - batch.lines.len();
            !batch.lines.is_empty()
        });
        removed
    }

    /// 各对话流此刻的聚合现场（只统计未被 `is_busy` 认领的批次）
    fn stream_summaries(
        &self,
        is_busy: &impl Fn(CtxKey) -> bool,
    ) -> HashMap<StreamKey, StreamSnapshot> {
        self.batches.iter().filter(|(key, _)| !is_busy(**key)).fold(
            HashMap::new(),
            |mut snapshots, (&key, batch)| {
                snapshots
                    .entry(StreamKey::of(key))
                    .and_modify(|snapshot| snapshot.absorb(batch))
                    .or_insert(StreamSnapshot {
                        oldest: batch.created,
                        newest: batch.last_update,
                        urgent: batch.urgent,
                    });
                snapshots
            },
        )
    }

    /// 取出所有按各自场景窗口已经就绪的批次
    ///
    /// 一次性取出（而非逐个回调）是为了让调用方在**不持有缓冲借用**的情况下
    /// 继续做分发与投递。
    pub(crate) fn take_ready(
        &mut self,
        policy: CoalescePolicy,
        active_groups: &HashSet<u64>,
        is_busy: impl Fn(CtxKey) -> bool,
    ) -> Vec<(CtxKey, TakenBatch)> {
        let now = Instant::now();
        let ready: HashSet<StreamKey> = self
            .stream_summaries(&is_busy)
            .into_iter()
            .filter(|(stream, snapshot)| {
                let scenario = stream.scenario(snapshot.urgent, active_groups);
                snapshot.is_ready(now, policy.window(scenario))
            })
            .map(|(stream, _)| stream)
            .collect();

        self.batches
            .keys()
            .copied()
            .filter(|key| !is_busy(*key) && ready.contains(&StreamKey::of(*key)))
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|key| self.take(key).map(|taken| (key, taken)))
            .collect()
    }

    fn take(&mut self, key: CtxKey) -> Option<TakenBatch> {
        let batch = self.batches.remove(&key)?;
        Some(TakenBatch {
            messages: batch
                .lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            message_ids: batch.lines.iter().map(|line| line.message_id).collect(),
            entry_ids: batch.lines.iter().map(|line| line.entry_id).collect(),
            arrived_at: batch.lines.iter().map(|line| line.arrived_at).collect(),
            arrived_at_ms: batch.lines.iter().map(|line| line.arrived_at_ms).collect(),
        })
    }

    /// 丢弃某个用户的全部未处理批次
    pub(crate) fn forget_user(&mut self, user_id: u64) {
        self.batches.retain(|&(_, uid), _| uid != user_id);
    }
}

// ── 门禁状态：进程级，任何线程都可读写 ────────────────────────

/// "谁在对话、谁被拉黑"
///
/// 与 [`BatchBuffer`] 分开是因为两者的**所有者不同**：后台线程（admin HTTP、
/// 管理命令）必须能改门禁状态并且立刻生效，而批次缓冲只属于主循环线程。
/// 早先两者共用一个 `thread_local`，于是后台改的永远是**自己线程的副本**——
/// 对话开关从未生效过，拉黑/解禁也要重启才生效。
pub(crate) struct GateState {
    active: HashSet<u64>,
    active_groups: HashSet<u64>,
    blacklist: HashSet<u64>,
}

impl GateState {
    /// 从状态库载入门禁快照
    ///
    /// 激活与黑名单都是**持久**状态：先前它们只活在内存里（黑名单另有一个
    /// `blocklist.json` 作为第二份真相），于是后台开的对话重启即失。
    /// 读库失败时回落到空集合：门禁拿不到名单时应当拒绝放行，
    /// 而不是把所有人当成已授权。
    pub(crate) fn load() -> Self {
        let db = crate::db::db();
        let active = db
            .activations(crate::db::Scope::Private)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "gate: 读取活跃私聊失败，按空集合处理");
                Vec::new()
            });
        let active_groups = db
            .activations(crate::db::Scope::Group)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "gate: 读取活跃群聊失败，按空集合处理");
                Vec::new()
            });
        let blacklist = db.blocked_users().unwrap_or_else(|error| {
            tracing::warn!(%error, "gate: 读取黑名单失败，按空集合处理");
            Vec::new()
        });

        Self {
            active: active.into_iter().collect(),
            active_groups: active_groups.into_iter().collect(),
            blacklist: blacklist.into_iter().collect(),
        }
    }

    pub(crate) fn is_private_active(&self, user_id: u64) -> bool {
        self.active.contains(&user_id)
    }

    /// 返回状态是否真的发生了变化
    pub(crate) fn set_private_active(&mut self, user_id: u64, enabled: bool) -> bool {
        if enabled {
            self.active.insert(user_id)
        } else {
            self.active.remove(&user_id)
        }
    }

    pub(crate) fn is_group_active(&self, group_id: u64) -> bool {
        self.active_groups.contains(&group_id)
    }

    /// 返回状态是否真的发生了变化
    pub(crate) fn set_group_active(&mut self, group_id: u64, enabled: bool) -> bool {
        if enabled {
            self.active_groups.insert(group_id)
        } else {
            self.active_groups.remove(&group_id)
        }
    }

    pub(crate) fn is_blacklisted(&self, user_id: u64) -> bool {
        self.blacklist.contains(&user_id)
    }

    /// 返回状态是否真的发生了变化
    pub(crate) fn set_blacklisted(&mut self, user_id: u64, blocked: bool) -> bool {
        if blocked {
            self.blacklist.insert(user_id)
        } else {
            self.blacklist.remove(&user_id)
        }
    }

    pub(crate) fn active_users(&self) -> impl Iterator<Item = u64> + '_ {
        self.active.iter().copied()
    }

    pub(crate) fn active_groups(&self) -> impl Iterator<Item = u64> + '_ {
        self.active_groups.iter().copied()
    }

    pub(crate) fn blacklisted(&self) -> impl Iterator<Item = u64> + '_ {
        self.blacklist.iter().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn snapshot(oldest_ms: u64, newest_ms: u64, urgent: bool) -> (StreamSnapshot, Instant) {
        let now = Instant::now();
        (
            StreamSnapshot {
                oldest: now - Duration::from_millis(oldest_ms),
                newest: now - Duration::from_millis(newest_ms),
                urgent,
            },
            now,
        )
    }

    const AMBIENT: Window = Window::new(3500, 15000);

    #[test]
    fn a_stream_still_talking_is_not_done() {
        let (s, now) = snapshot(4000, 500, false);
        assert!(!s.is_ready(now, AMBIENT), "安静才 0.5s，这段话还没说完");
    }

    #[test]
    fn a_quiet_gap_hands_over_the_whole_batch() {
        let (s, now) = snapshot(4000, 3600, false);
        assert!(s.is_ready(now, AMBIENT), "已经安静 3.6s，该看了");
    }

    #[test]
    fn a_stream_that_never_goes_quiet_still_gets_read() {
        // 最老的已经等了 15s，但最新一条刚刚才到：靠静默永远不触发，硬上限兜底
        let (s, now) = snapshot(15100, 100, false);
        assert!(s.is_ready(now, AMBIENT), "最老一条等了 15s，不能再拖");
    }

    #[test]
    fn scenario_is_chosen_by_stream_urgency_and_recent_group_activity() {
        let active = HashSet::from([20001]);
        assert_eq!(
            StreamKey::Private(1001).scenario(true, &active),
            Scenario::Private,
            "私聊永远走私聊档"
        );
        assert_eq!(
            StreamKey::Group(20001).scenario(true, &active),
            Scenario::Called,
            "被点名优先于续聊"
        );
        assert_eq!(
            StreamKey::Group(20001).scenario(false, &active),
            Scenario::Active,
            "她刚回过的群走续聊档"
        );
        assert_eq!(
            StreamKey::Group(20002).scenario(false, &active),
            Scenario::Ambient,
            "没参与过的群走旁观档"
        );
    }

    #[test]
    fn active_group_can_finish_before_ambient_window() {
        let (s, now) = snapshot(4000, 2500, false);
        assert!(s.is_ready(now, Window::new(2500, 12000)), "续聊窗口更短");
        assert!(!s.is_ready(now, Window::new(3500, 15000)), "旁观窗口还在等");
    }

    #[test]
    fn called_batch_is_ready_immediately_under_zero_window() {
        let policy = CoalescePolicy {
            private: Window::new(60_000, 60_000),
            called: Window::new(0, 0),
            active: Window::new(60_000, 60_000),
            ambient: Window::new(60_000, 60_000),
        };
        let mut buffer = BatchBuffer::default();
        buffer.append_at((20001, 10_001), 1, "叫你呢", 0, true, 1_000);
        assert_eq!(
            buffer.take_ready(policy, &HashSet::new(), |_| false).len(),
            1,
            "被点名默认 0/0 窗口，立刻交出去"
        );
    }

    #[test]
    fn take_ready_uses_the_active_group_set() {
        let policy = CoalescePolicy {
            private: Window::new(60_000, 60_000),
            called: Window::new(60_000, 60_000),
            active: Window::new(0, 0),
            ambient: Window::new(60_000, 60_000),
        };
        let mut buffer = BatchBuffer::default();
        buffer.append_at((20001, 10_001), 1, "续聊", 0, false, 1_000);
        assert!(
            buffer
                .take_ready(policy, &HashSet::new(), |_| false)
                .is_empty(),
            "不在活跃群集合里按旁观窗口等"
        );
        assert_eq!(
            buffer
                .take_ready(policy, &HashSet::from([20001]), |_| false)
                .len(),
            1,
            "在活跃群集合里按续聊窗口立刻取出"
        );
    }

    const NOW: CoalescePolicy = CoalescePolicy {
        private: Window::new(0, 0),
        called: Window::new(0, 0),
        active: Window::new(0, 0),
        ambient: Window::new(0, 0),
    };

    #[test]
    fn a_recalled_message_leaves_the_batch_without_its_neighbours() {
        let mut buffer = BatchBuffer::default();
        buffer.append_at((20001, 10_001), 7, "被撤回的那句", 0, false, 1_000);
        buffer.append_at((20001, 10_002), 8, "别人还在说的话", 0, false, 1_001);

        let removed = buffer.retract(&[crate::recall::Recalled {
            message: crate::recall::MessageRef::group(20001, 7),
            owner: 10_001,
        }]);
        assert_eq!(removed, 1, "只摘掉被撤回的那一条");

        let ready = buffer.take_ready(NOW, &HashSet::new(), |_| false);
        let messages: Vec<&str> = ready
            .iter()
            .map(|(_, taken)| taken.messages.as_str())
            .collect();
        assert_eq!(messages, vec!["别人还在说的话"], "同批里别人的话照旧");
    }

    #[test]
    fn a_batch_left_empty_by_a_recall_is_dropped() {
        let mut buffer = BatchBuffer::default();
        buffer.append_at((0, 10_001), 2, "只剩这一句", 0, false, 1_000);
        assert_eq!(
            buffer.retract(&[crate::recall::Recalled {
                message: crate::recall::MessageRef::private(2),
                owner: 10_001,
            }]),
            1
        );
        assert!(
            buffer.take_ready(NOW, &HashSet::new(), |_| false).is_empty(),
            "空批次不该被交出去"
        );
    }

    #[test]
    fn a_delayed_message_keeps_its_original_arrival_order() {
        let mut buffer = BatchBuffer::default();
        buffer.append_at((20001, 10_001), 2, "后到", 0, false, 2_000);
        buffer.append_at((20001, 10_001), 1, "先到", 0, false, 1_000);

        let ready = buffer.take_ready(NOW, &HashSet::new(), |_| false);
        assert_eq!(ready[0].1.messages, "先到\n后到");
        assert_eq!(ready[0].1.message_ids, vec![1, 2]);
    }
}
