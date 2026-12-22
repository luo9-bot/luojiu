//! 要不要引用原消息再回
//!
//! 群里一句话说出口之前，别人又聊了好几条，不带引用的回复就会显得答非所问；
//! 紧接着回的话再带引用又很刻意。所以只按"她回的那句话后面已经隔了几条"来定：
//! 同批里排在它后面的别人的话，加上她生成回复期间新到的消息。

use super::handler::GroupBatch;

/// 本批里可引用的那句话：主要对象最后一条带消息号的发言
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuoteCandidate {
    message_id: i64,
    /// 同批里在它之后到达的别人的消息条数
    behind_in_batch: u32,
}

impl QuoteCandidate {
    /// 从本批消息里找主要对象的最后一句
    pub(crate) fn find(batches: &[GroupBatch], primary: u64) -> Option<Self> {
        let (message_id, arrived) = batches
            .iter()
            .filter(|batch| batch.user_id == primary)
            .flat_map(|batch| {
                batch
                    .taken
                    .message_ids
                    .iter()
                    .copied()
                    .zip(batch.taken.arrived_at_ms.iter().copied())
            })
            .filter(|(id, _)| *id != 0)
            .max_by_key(|(_, arrived)| *arrived)?;
        let behind = batches
            .iter()
            .filter(|batch| batch.user_id != primary)
            .flat_map(|batch| batch.taken.arrived_at_ms.iter())
            .filter(|at| **at > arrived)
            .count();
        Some(Self {
            message_id,
            behind_in_batch: u32::try_from(behind).unwrap_or(u32::MAX),
        })
    }

    /// 隔得够远就返回要引用的消息号；`threshold` 为 0 表示从不引用
    pub(crate) fn resolve(self, arrived_while_thinking: u32, threshold: u32) -> Option<i64> {
        let behind = self.behind_in_batch.saturating_add(arrived_while_thinking);
        (threshold > 0 && behind >= threshold).then_some(self.message_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TakenBatch;

    fn batch(user_id: u64, lines: &[(i64, u64)]) -> GroupBatch {
        GroupBatch {
            group_id: 1,
            user_id,
            taken: TakenBatch {
                messages: String::new(),
                message_ids: lines.iter().map(|(id, _)| *id).collect(),
                entry_ids: vec![0; lines.len()],
                arrived_at: vec![0; lines.len()],
                arrived_at_ms: lines.iter().map(|(_, at)| *at).collect(),
            },
        }
    }

    #[test]
    fn picks_latest_line_of_primary_and_counts_others_after_it() {
        let batches = [
            batch(7, &[(11, 100), (12, 200)]),
            batch(8, &[(21, 150), (22, 300), (23, 400)]),
        ];
        let candidate = QuoteCandidate::find(&batches, 7).expect("应找到候选");
        assert_eq!(candidate.resolve(0, 2), Some(12));
        assert_eq!(candidate.resolve(0, 3), None);
        assert_eq!(candidate.resolve(1, 3), Some(12));
    }

    #[test]
    fn negative_message_ids_are_quotable() {
        let batches = [batch(7, &[(-11, 100)]), batch(8, &[(21, 150)])];
        let candidate = QuoteCandidate::find(&batches, 7).expect("负数消息号也应可引用");
        assert_eq!(candidate.resolve(0, 1), Some(-11));
    }

    #[test]
    fn disabled_threshold_and_missing_id_never_quote() {
        let batches = [batch(7, &[(0, 100)]), batch(8, &[(21, 150)])];
        assert_eq!(QuoteCandidate::find(&batches, 7), None);
        let candidate = QuoteCandidate::find(&batches, 8).expect("应找到候选");
        assert_eq!(candidate.resolve(99, 0), None);
    }
}
