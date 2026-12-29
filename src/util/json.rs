//! JSON 状态文件：一份缓存，一份落盘
//!
//! 状态文件一律走 [`crate::util::atomic_write`]：直接覆盖会在中断后留下半个
//! JSON，而加载侧把解析失败当成 default，等于静默清空。
//!
//! [`CachedJson`] 是本仓"进程内缓存 + 落盘"的唯一实现。缓存让"每条消息读一遍
//! stickers.json"不必真的读盘；落盘发生在锁外——磁盘延迟不该决定锁的持有时间。
//! 加载失败必须留一条 warn：静默清空是最不能要的失败模式。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::util::MutexExt;

/// 读一份状态：文件不存在按空处理，解析失败留痕后按空处理
fn load_or_default<T: Default + DeserializeOwned>(path: &Path, label: &str) -> T {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(error) => {
            tracing::warn!(error = %error, path = %path.display(), label, "状态文件读取失败，按空处理");
            return T::default();
        }
    };
    match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(error = %error, path = %path.display(), label, "状态文件解析失败，按空处理");
            T::default()
        }
    }
}

/// 落盘：失败必须留痕，而不是被 `.ok()` 吞掉
fn persist<T: Serialize>(path: &Path, label: &str, value: &T) {
    // 失败已在 `try_save_at` 里留痕；这里只负责"不把错误往上抛"
    try_save_at(path, label, value).ok();
}

/// 落盘并把失败原因交给调用方
///
/// 管理 API 需要把"写不进去"回给页面，所以它不能只有"记一条 warn"这一种出口；
/// 序列化/原子写仍然只有这一份实现，`persist` 是它的"丢弃错误"形态。
pub(crate) fn try_save_at<T: Serialize>(path: &Path, label: &str, value: &T) -> Result<(), String> {
    let json = serde_json::to_string_pretty(value).map_err(|error| {
        tracing::warn!(error = %error, path = %path.display(), label, "状态文件序列化失败");
        format!("序列化失败: {error}")
    })?;
    crate::util::atomic_write(path, json).map_err(|error| {
        tracing::warn!(error = %error, path = %path.display(), label, "状态文件落盘失败");
        format!("落盘失败: {error}")
    })
}

/// 按路径读一份状态
///
/// 本仓**唯一**的 JSON 读入口：路径由调用方给（按用户、按群、按天派生），
/// 语义固定为"缺失按空、解析失败留痕后按空"。
pub(crate) fn load_at<T: Default + DeserializeOwned>(path: &Path, label: &str) -> T {
    load_or_default(path, label)
}

/// 按路径落盘
///
/// 本仓**唯一**的 JSON 写入口：原子写 + 失败留痕。调用方自己拿
/// `to_string_pretty`/`atomic_write` 拼一遍，就会在"失败被 `.ok()` 吞掉"和
/// "失败留 warn"之间各选一半——那是七份实现的由来，不是风格差异。
pub(crate) fn save_at<T: Serialize>(path: &Path, label: &str, value: &T) {
    persist(path, label, value);
}

/// 以文件为唯一真相的状态：每次读都读盘
///
/// 给 `wish` / `personal_tasks` 这类"状态必须立刻在磁盘上成立"的模块用；
/// 需要进程内缓存的走 [`CachedJson`]。
pub(crate) struct JsonFile {
    path: fn() -> PathBuf,
    label: &'static str,
}

impl JsonFile {
    pub(crate) const fn new(path: fn() -> PathBuf, label: &'static str) -> Self {
        Self { path, label }
    }

    pub(crate) fn load<T: Default + DeserializeOwned>(&self) -> T {
        load_at(&(self.path)(), self.label)
    }

    pub(crate) fn save<T: Serialize>(&self, value: &T) {
        save_at(&(self.path)(), self.label, value);
    }
}

/// 进程内缓存 + 落盘的 JSON 状态
///
/// `path` 是函数指针而不是 `PathBuf`：`data_dir()` 由配置决定，静态初始化时
/// 还不能求值，只能等到第一次读写。
pub(crate) struct CachedJson<T> {
    path: fn() -> PathBuf,
    /// 写进 warn 的模块名：同一份日志里要能看出是哪个状态文件出了问题
    label: &'static str,
    cell: OnceLock<Mutex<Option<T>>>,
}

impl<T: Clone + Default + Serialize + DeserializeOwned> CachedJson<T> {
    pub(crate) const fn new(path: fn() -> PathBuf, label: &'static str) -> Self {
        Self {
            path,
            label,
            cell: OnceLock::new(),
        }
    }

    /// 读：缓存命中就克隆，未命中才读盘
    pub(crate) fn load(&self) -> T {
        let mut guard = self.cell().lock_recover();
        guard
            .get_or_insert_with(|| load_or_default(&(self.path)(), self.label))
            .clone()
    }

    /// 写：先换缓存（只在内存里持锁），再在锁外落盘
    pub(crate) fn store(&self, value: &T) {
        {
            let mut guard = self.cell().lock_recover();
            *guard = Some(value.clone());
            // 锁在这里释放：磁盘延迟不该决定锁的持有时间
        }
        persist(&(self.path)(), self.label, value);
    }

    /// 读改写一次做完
    ///
    /// 两个线程各自 `load` 再各自 `store` 会丢掉对方的更新；注册、计数这类
    /// "先看再改"的写入必须走这里。
    pub(crate) fn update<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        let (result, snapshot) = {
            let mut guard = self.cell().lock_recover();
            let state = guard.get_or_insert_with(|| load_or_default(&(self.path)(), self.label));
            let result = change(state);
            (result, state.clone())
        };
        persist(&(self.path)(), self.label, &snapshot);
        result
    }

    /// 读改写，只有 `change` 返回 `Some` 时才落盘
    ///
    /// `None` 表示这次调用没有改变状态：内存保持原样、不触发磁盘写。
    /// 给每条消息都会调用、但绝大多数调用不改状态的高频路径用。
    pub(crate) fn update_if<R>(
        &self,
        change: impl FnOnce(&mut T) -> Option<R>,
    ) -> Option<R> {
        let (result, snapshot) = {
            let mut guard = self.cell().lock_recover();
            let state = guard.get_or_insert_with(|| load_or_default(&(self.path)(), self.label));
            let result = change(state)?;
            (result, state.clone())
        };
        persist(&(self.path)(), self.label, &snapshot);
        Some(result)
    }

    /// 只改内存、不落盘
    ///
    /// 给"每条消息都改、攒到周期节拍才写盘"的状态用（未读数、操作日志）：
    /// [`Self::update`] 每次都落盘，放在 1ms 主循环上等于每条消息一次磁盘写。
    /// 什么时候把内存里的这份状态写到磁盘，由调用方决定。
    pub(crate) fn with_mut<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        let mut guard = self.cell().lock_recover();
        let state = guard.get_or_insert_with(|| load_or_default(&(self.path)(), self.label));
        change(state)
    }

    fn cell(&self) -> &Mutex<Option<T>> {
        self.cell.get_or_init(|| Mutex::new(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
    struct State {
        count: u32,
    }

    static DIR: OnceLock<PathBuf> = OnceLock::new();
    static CACHED: CachedJson<State> = CachedJson::new(state_path, "test");
    static FRESH: CachedJson<State> = CachedJson::new(state_path, "test-fresh");

    fn state_path() -> PathBuf {
        DIR.get_or_init(|| {
            let dir =
                std::env::temp_dir().join(format!("ai_chat_cached_json_{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            dir
        })
        .join("state.json")
    }

    /// 缺失按空、读改写落盘、坏文件不 panic 且不再每次读盘
    #[test]
    fn cache_covers_missing_file_round_trip_and_corruption() {
        let path = state_path();
        let _ = std::fs::remove_file(&path);

        assert_eq!(CACHED.load(), State::default(), "缺失文件应当按空处理");

        CACHED.update(|state| state.count += 2);
        assert_eq!(CACHED.load().count, 2, "读改写后缓存与文件都该是 2");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap_or_default()
                .contains('2'),
            "读改写必须落盘"
        );

        std::fs::write(&path, "这不是 JSON").expect("写坏文件");
        assert_eq!(CACHED.load().count, 2, "缓存命中时不该再读盘");
        assert_eq!(
            FRESH.load(),
            State::default(),
            "坏文件按空处理，而不是 panic"
        );

        assert_eq!(
            CACHED.update_if(|state| {
                state.count += 1;
                Some(state.count)
            }),
            Some(3),
            "update_if 返回 Some 时应当落盘"
        );
        assert_eq!(CACHED.load().count, 3);
        assert_eq!(
            CACHED.update_if(|_| None::<()>),
            None,
            "None 表示没有变化，不落盘"
        );
        assert_eq!(CACHED.load().count, 3);

        let _ = std::fs::remove_dir_all(DIR.get().expect("临时目录已建立"));
    }
}
