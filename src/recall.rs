//! 撤回：被撤回的那句话不再是她的上下文
//!
//! `notice.rs` 已经让她**感觉得到**撤回——意识流里多一条
//! 「阿伟撤回了自己的一条消息」。但感觉之外还有一件事：那条正文仍然是她的上下文。
//! 批次里那句已经被撤掉的话若照常交出去，她会对着一段对方已经删除的发言回话；
//! 它留在工作记忆里，接下来几个小时的群历史她都会读到并可能引用。
//!
//! 这一层只做「把一条消息从她还没读的内容里摘掉」，三步：
//!
//! 1. 消息进批次时 [`note`] 登记 `(群号, 消息号) → (作者, 工作记忆行)`；
//! 2. 通知线程收到撤回时 [`retract`] 删掉工作记忆那一行，并把「批次里也要摘掉」
//!    放进待摘除队列；
//! 3. 主循环每个 tick [`drain`] 取空队列，批次缓冲据此丢掉那一行
//!    （`conversation::batch::retract_recalled`）。
//!
//! 纪律：
//!
//! - 台账只活在内存里且有过期与上限：她的上下文只回看几小时，一张永不清空的表
//!   等于内存泄漏；清理在 [`note`] 里顺手做，不新增节拍。
//! - 主循环侧只有一个「取空队列」（一次 `Mutex` + 一次 `Vec` 搬空），删库在工作线程上做。
//! - 摘不掉就摘不掉：消息号缺失（适配器没带）、或那条消息已经超过保留期，
//!   都不伪造效果，也不报错。
//!
//! 同一份最近消息台账也供引用解析：每条进上下文的消息留下感知文本，别人用 QQ 引用
//! 回复它时，感知层按 `(会话, 消息号)` 取回说话人与原文。撤回会同时删掉台账项，
//! 已经被撤回的话不会从引用里漏出来。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use tracing::{debug, info, warn};

use crate::util::{self, MutexExt};

/// 台账保留多久：她回看的上下文以小时计，半小时足够覆盖「刚说完就被撤回」
const LIVE_TTL_SECS: u64 = 30 * 60;

/// 台账上限：热闹的群里半小时几千条消息，超了先丢最老的
const LIVE_MAX: usize = 4096;

/// 待摘除队列上限：撤回是偶发事件，积压说明生产端异常，宁可漏摘也不无上限增长
const PENDING_MAX: usize = 256;

/// 一条消息在她上下文里的身份
///
/// 群号取 0 表示私聊：QQ 的群消息号与私聊消息号各自编号，
/// 只有带上会话才能确定是哪一条。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MessageRef {
    pub(crate) group_id: u64,
    /// OneBot 消息号。NapCat 的消息号是有符号 32 位整数，会出现负数；0 表示没有
    pub(crate) message_id: i64,
}

impl MessageRef {
    pub(crate) fn group(group_id: u64, message_id: i64) -> Self {
        Self {
            group_id,
            message_id,
        }
    }

    pub(crate) fn private(message_id: i64) -> Self {
        Self {
            group_id: 0,
            message_id,
        }
    }
}
/// 已经撤回、等主循环从批次里摘掉的一条消息
#[derive(Debug, Clone, Copy)]
pub(crate) struct Recalled {
    pub(crate) message: MessageRef,
    /// 被撤回那条消息的主人：私聊批次按 (群=0, 人) 分桶，摘除要认出是谁的批次
    pub(crate) owner: u64,
}

impl Recalled {
    /// 批次里的这一行是不是被撤回的那条
    pub(crate) fn matches(&self, group_id: u64, user_id: u64, message_id: i64) -> bool {
        if self.message.message_id != message_id {
            return false;
        }
        match self.message.group_id {
            0 => group_id == 0 && user_id == self.owner,
            group => group_id == group,
        }
    }
}

/// 一条还没被撤回的消息在她上下文里落在哪
#[derive(Debug, Clone)]
struct Live {
    owner: u64,
    /// 工作记忆行 id；0 表示这条没进工作记忆（私聊）
    entry_id: u64,
    at: u64,
    /// 进上下文时的感知文本（供引用解析；已不含 CQ 参数）
    text: String,
}

/// 台账与待摘除队列
///
/// 两件事共用一把锁：它们总在同一时刻被写（撤回既删台账又排队），
/// 分开两把锁只会多一次加锁与一种死锁顺序。
#[derive(Default)]
struct Ledger {
    live: HashMap<MessageRef, Live>,
    pending: Vec<Recalled>,
}

impl Ledger {
    /// 记下一条刚进批次的消息；过期与上限在这里顺手做
    fn note(&mut self, message: MessageRef, owner: u64, entry_id: u64, now: u64, text: &str) {
        if message.message_id == 0 {
            return;
        }
        self.live
            .retain(|_, item| now.saturating_sub(item.at) < LIVE_TTL_SECS);
        if self.live.len() >= LIVE_MAX
            && let Some(oldest) = self
                .live
                .iter()
                .min_by_key(|(_, item)| item.at)
                .map(|(key, _)| *key)
        {
            self.live.remove(&oldest);
        }
        self.live.insert(
            message,
            Live {
                owner,
                entry_id,
                at: now,
                text: text.to_string(),
            },
        );
    }

    /// 取回一条最近消息的说话人与感知文本；过期的不算
    fn quoted(&self, message: MessageRef, now: u64) -> Option<(u64, String)> {
        if message.message_id == 0 {
            return None;
        }
        let item = self.live.get(&message)?;
        (now.saturating_sub(item.at) < LIVE_TTL_SECS).then(|| (item.owner, item.text.clone()))
    }

    /// 认出一条被撤回的消息：退出台账并排队等主循环摘除
    fn retract(&mut self, message: MessageRef) -> Option<Live> {
        if message.message_id == 0 {
            return None;
        }
        let item = self.live.remove(&message)?;
        if self.pending.len() >= PENDING_MAX {
            warn!(
                count = self.pending.len(),
                "recall: 待摘除队列已满，这次只记账不排队（那条可能已经交出去了）"
            );
        } else {
            self.pending.push(Recalled {
                message,
                owner: item.owner,
            });
        }
        Some(item)
    }

    /// 取走所有等摘除的撤回
    fn drain(&mut self) -> Vec<Recalled> {
        std::mem::take(&mut self.pending)
    }
}
static LEDGER: OnceLock<Mutex<Ledger>> = OnceLock::new();

fn ledger() -> &'static Mutex<Ledger> {
    LEDGER.get_or_init(|| Mutex::new(Ledger::default()))
}

/// 记下一条刚进批次的消息（主循环线程）；`text` 是她的感知文本，供后续引用解析
pub(crate) fn note(message: MessageRef, owner: u64, entry_id: u64, text: &str) {
    ledger()
        .lock_recover()
        .note(message, owner, entry_id, util::now_secs(), text);
}

/// 取回一条最近消息的说话人与感知文本（供引用回复解析）
///
/// 只认同一会话里的消息号；过期、被撤回、消息号缺失的都不返回。
pub(crate) fn quoted(message: MessageRef) -> Option<(u64, String)> {
    ledger()
        .lock_recover()
        .quoted(message, util::now_secs())
}

/// 一条消息被撤回了（通知线程）：从她的上下文里摘掉它
///
/// 返回是否认出了这条消息。认不出来不是错误：可能她根本没在读那个会话，
/// 也可能消息号为空（适配器没带）——两种情况都没有东西可摘。
pub(crate) fn retract(message: MessageRef) -> bool {
    let Some(item) = ledger().lock_recover().retract(message) else {
        debug!(
            group_id = message.group_id,
            "recall: 这条消息不在她还没读的上下文里"
        );
        return false;
    };
    forget_entry(item.entry_id);
    true
}

/// 取走所有等摘除的撤回（主循环线程）
pub(crate) fn drain() -> Vec<Recalled> {
    ledger().lock_recover().drain()
}

/// 删掉工作记忆里那一行：被撤回的话不该留在群历史里
fn forget_entry(entry_id: u64) {
    if entry_id == 0 {
        return;
    }
    if crate::working_memory::forget(entry_id) {
        info!(entry_id, "recall: 已从工作记忆里摘掉被撤回的那条");
    } else {
        debug!(entry_id, "recall: 工作记忆里已经没有这一条");
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_noted_message_is_recognised_once() {
        let mut ledger = Ledger::default();
        ledger.note(MessageRef::group(20001, 7), 10_001, 42, 1_000, "被撤回的那句");

        let item = ledger.retract(MessageRef::group(20001, 7));
        assert_eq!(
            item.map(|item| item.entry_id),
            Some(42),
            "认得出来且带着工作记忆行"
        );
        assert!(
            ledger.retract(MessageRef::group(20001, 7)).is_none(),
            "同一条不会摘两次"
        );

        let pending = ledger.drain();
        assert_eq!(pending.len(), 1);
        assert!(pending[0].matches(20001, 10_001, 7));
        assert!(ledger.drain().is_empty(), "取空后不残留");
    }

    #[test]
    fn an_expired_or_anonymous_message_is_not_retractable() {
        let mut ledger = Ledger::default();
        ledger.note(MessageRef::group(20001, 0), 10_001, 42, 1_000, "没有身份的消息");
        assert!(
            ledger.retract(MessageRef::group(20001, 0)).is_none(),
            "没有身份的消息不进台账"
        );

        ledger.note(MessageRef::group(20001, 7), 10_001, 42, 1_000, "半小时前的那句");
        // 半小时之后又来了一条消息：过期清理在 note 里顺手做
        ledger.note(
            MessageRef::group(20001, 8),
            10_001,
            43,
            1_000 + LIVE_TTL_SECS + 1,
            "新来的那条",
        );
        assert!(
            ledger.retract(MessageRef::group(20001, 7)).is_none(),
            "超过保留期的消息不再摘"
        );
        assert!(
            ledger.retract(MessageRef::group(20001, 8)).is_some(),
            "新的那条仍然认得出来"
        );
    }

    #[test]
    fn a_recent_message_is_quotable_until_recalled_or_expired() {
        let mut ledger = Ledger::default();
        ledger.note(MessageRef::group(20001, 7), 10_001, 42, 1_000, "今晚吃火锅");
        ledger.note(MessageRef::private(7), 10_002, 0, 1_000, "私聊里的话");
        assert_eq!(
            ledger.quoted(MessageRef::group(20001, 7), 1_100),
            Some((10_001, "今晚吃火锅".to_string()))
        );
        assert!(
            ledger.quoted(MessageRef::private(7), 1_100).is_some(),
            "私聊同号各自独立"
        );
        assert!(
            ledger.quoted(MessageRef::group(20002, 7), 1_100).is_none(),
            "别的群查不到"
        );
        assert!(ledger.retract(MessageRef::group(20001, 7)).is_some());
        assert!(
            ledger.quoted(MessageRef::group(20001, 7), 1_100).is_none(),
            "撤回后引用查不到"
        );
        assert!(
            ledger
                .quoted(MessageRef::private(7), 1_000 + LIVE_TTL_SECS)
                .is_none(),
            "过期后引用查不到"
        );
        assert!(
            ledger.quoted(MessageRef::group(20001, 0), 1_000).is_none(),
            "没有消息号的不进台账、也查不到"
        );
    }

    #[test]
    fn a_retraction_matches_only_its_own_conversation() {
        let mut ledger = Ledger::default();
        ledger.note(MessageRef::private(2), 10_001, 0, 1_000, "私聊里的话");
        ledger.note(MessageRef::group(20001, 7), 10_001, 0, 1_000, "群里的话");
        assert!(ledger.retract(MessageRef::private(2)).is_some());
        assert!(ledger.retract(MessageRef::group(20001, 7)).is_some());

        let pending = ledger.drain();
        assert_eq!(pending.len(), 2);
        assert!(pending[0].matches(0, 10_001, 2), "私聊按 (0, 作者) 认批次");
        assert!(!pending[0].matches(0, 10_002, 2), "别人的私聊批次不动");
        assert!(!pending[0].matches(20001, 10_001, 2), "群批次不动");
        assert!(pending[1].matches(20001, 10_002, 7), "群里同一个号只可能在一条消息上");
        assert!(!pending[1].matches(20002, 10_001, 7), "别的群不动");
    }
}
