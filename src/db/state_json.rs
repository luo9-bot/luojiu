//! 状态库里「一行 JSON」的读写
//!
//! 单例状态（注意力、认知偏差）与按用户状态（人物档案、关系）在库里都是
//! 一行 JSON 文本。把 `from_str` / `to_string` 的样板收在这里，是因为原先
//! 四个模块各抄了一遍——它们连"序列化失败是留一条 warn 还是 `.ok()` 吞掉"
//! 都各选了一半。这类分叉不是风格问题：同一个失败在四个地方留下四种痕迹。
//!
//! 「没有记录」与「空记录」不是一回事：单例状态用调用方给的 `missing()` 起手
//! （注意力状态的初始值是 0.7/0.3，不是全零），按用户状态返回 `None`，
//! 由调用方决定"没有档案"该长什么样。

use serde::de::DeserializeOwned;
use serde::Serialize;

use super::{PerUserState, SingletonState, db};

/// 读一个单例状态；没有记录、读库失败、解析失败都用 `missing()` 起手
pub(crate) fn read_singleton<T: DeserializeOwned>(
    which: SingletonState,
    label: &'static str,
    missing: impl FnOnce() -> T,
) -> T {
    let stored = match db().singleton_state(which) {
        Ok(stored) => stored,
        Err(error) => {
            tracing::warn!(%error, label, "状态库读取失败，按初始值处理");
            return missing();
        }
    };
    let Some(json) = stored else {
        return missing();
    };
    match serde_json::from_str(&json) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(%error, label, "状态解析失败，按初始值处理");
            missing()
        }
    }
}

/// 写一个单例状态；序列化或写库失败只留痕，不 panic
pub(crate) fn write_singleton<T: Serialize>(which: SingletonState, label: &'static str, value: &T) {
    let json = match serde_json::to_string(value) {
        Ok(json) => json,
        Err(error) => {
            tracing::warn!(%error, label, "状态序列化失败，未写入");
            return;
        }
    };
    if let Err(error) = db().set_singleton_state(which, &json) {
        tracing::warn!(%error, label, "状态写库失败");
    }
}

/// 读一个用户的记录；没有记录或解析失败返回 `None`
pub(crate) fn read_user<T: DeserializeOwned>(
    which: PerUserState,
    user_id: u64,
    label: &'static str,
) -> Option<T> {
    let stored = match db().per_user_state(which, user_id) {
        Ok(stored) => stored,
        Err(error) => {
            tracing::warn!(%error, user_id, label, "状态库读取失败");
            return None;
        }
    };
    let json = stored?;
    match serde_json::from_str(&json) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(%error, user_id, label, "状态解析失败，按没有记录处理");
            None
        }
    }
}

/// 写一个用户的记录（单行 UPSERT）；序列化或写库失败只留痕
pub(crate) fn write_user<T: Serialize>(
    which: PerUserState,
    user_id: u64,
    label: &'static str,
    value: &T,
) {
    let json = match serde_json::to_string(value) {
        Ok(json) => json,
        Err(error) => {
            tracing::warn!(%error, user_id, label, "状态序列化失败，未写入");
            return;
        }
    };
    if let Err(error) = db().set_per_user_state(which, user_id, &json) {
        tracing::warn!(%error, user_id, label, "状态写库失败");
    }
}
