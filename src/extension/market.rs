//! 扩展市场目录：后台刷新、本地缓存与失败保留。
//!
//! 管理后台是单线程服务器（`src/admin/mod.rs` 串行处理请求），市场源一旦慢到
//! 超时，原先在快照里同步拉取会把已安装扩展列表一起拖住，甚至让“刷新”看起来
//! 永远不返回。这里把目录读取从快照里拆出去：
//! - 快照只读内存和本地缓存，立即返回已安装扩展和上次目录；
//! - 目录过期或手动刷新时启动后台线程，单飞避免并发重复拉取；
//! - 成功更新缓存并落盘，失败保留上次目录，只记录错误供页面提示。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tracing::{info, warn};

use super::{MarketEntry, MarketSnapshot};
use crate::config;
use crate::util;
use crate::util::MutexExt;

const CACHE_FILE: &str = "extensions/market-cache.json";
/// 成功后多久允许自动再刷新一次（秒）
const REFRESH_INTERVAL_SECS: u64 = 300;
/// 失败后等这么久再自动重试，避免每个页面轮询都打上游（秒）
const RETRY_INTERVAL_SECS: u64 = 60;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct MarketCache {
    #[serde(default)]
    source: String,
    #[serde(default)]
    fetched_at: u64,
    #[serde(default)]
    entries: Vec<MarketEntry>,
}

struct MarketState {
    source: String,
    attempted_at: u64,
    fetched_at: u64,
    entries: Vec<MarketEntry>,
    error: Option<String>,
}

static MARKET: OnceLock<Mutex<MarketState>> = OnceLock::new();
static REFRESHING: AtomicBool = AtomicBool::new(false);

fn cache_path() -> PathBuf {
    config::data_dir().join(CACHE_FILE)
}

fn state() -> &'static Mutex<MarketState> {
    MARKET.get_or_init(|| {
        let cache: MarketCache = util::load_at(&cache_path(), "extension_market_cache");
        Mutex::new(MarketState {
            source: cache.source,
            attempted_at: cache.fetched_at,
            fetched_at: cache.fetched_at,
            entries: cache.entries,
            error: None,
        })
    })
}

fn configured_source() -> Option<String> {
    let source = std::env::var("LUO9_EXTENSION_MARKET_URL").unwrap_or_default();
    let trimmed = source.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn needs_refresh(now: u64, attempted_at: u64, has_error: bool) -> bool {
    if attempted_at == 0 {
        return true;
    }
    let interval = if has_error {
        RETRY_INTERVAL_SECS
    } else {
        REFRESH_INTERVAL_SECS
    };
    now.saturating_sub(attempted_at) >= interval
}

fn apply_success(state: &mut MarketState, source: &str, entries: Vec<MarketEntry>, now: u64) {
    state.source = source.to_string();
    state.entries = entries;
    state.fetched_at = now;
    state.attempted_at = now;
    state.error = None;
}

fn apply_failure(state: &mut MarketState, now: u64, error: String) {
    state.attempted_at = now;
    state.error = Some(error);
}

fn persist_cache(cache: &MarketCache) {
    if let Err(error) = util::try_save_at(&cache_path(), "extension_market_cache", cache) {
        warn!(%error, "extension: 市场缓存落盘失败");
    }
}

fn parse_entries(raw: &str) -> Result<Vec<MarketEntry>, String> {
    serde_json::from_str::<Vec<MarketEntry>>(raw)
        .map_err(|error| format!("市场目录解析失败: {error}"))
}

fn refresh_worker(source: String) {
    let result = util::get_text(&source)
        .map_err(|error| format!("市场目录读取失败: {error}"))
        .and_then(|raw| parse_entries(&raw));
    let now = util::now_secs();
    let cache = {
        let mut guard = state().lock_recover();
        match result {
            Ok(entries) => {
                apply_success(&mut guard, &source, entries, now);
                info!(source = %source, entries = guard.entries.len(), "extension: 市场目录已刷新");
                Some(MarketCache {
                    source: guard.source.clone(),
                    fetched_at: guard.fetched_at,
                    entries: guard.entries.clone(),
                })
            }
            Err(error) => {
                apply_failure(&mut guard, now, error.clone());
                warn!(source = %source, %error, "extension: 市场目录刷新失败，保留上次缓存");
                None
            }
        }
    };
    if let Some(cache) = cache {
        persist_cache(&cache);
    }
    REFRESHING.store(false, Ordering::Release);
}

fn spawn_refresh(source: String) -> bool {
    if REFRESHING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    crate::logging::spawn(move || refresh_worker(source));
    true
}

fn snapshot_from(state: &MarketState, source: &str, refreshing: bool) -> MarketSnapshot {
    MarketSnapshot {
        configured: true,
        source: source.to_string(),
        entries: state.entries.clone(),
        error: state.error.clone(),
        refreshing,
        updated_at: (state.fetched_at > 0).then_some(state.fetched_at),
    }
}

fn reset_for_source(state: &mut MarketState, source: &str) {
    if state.source == source {
        return;
    }
    state.source = source.to_string();
    state.entries.clear();
    state.fetched_at = 0;
    state.attempted_at = 0;
    state.error = None;
}

pub(crate) fn snapshot() -> MarketSnapshot {
    let Some(source) = configured_source() else {
        return MarketSnapshot {
            configured: false,
            source: std::env::var("LUO9_EXTENSION_MARKET_URL").unwrap_or_default(),
            entries: Vec::new(),
            error: None,
            refreshing: false,
            updated_at: None,
        };
    };
    let now = util::now_secs();
    let refresh = {
        let mut guard = state().lock_recover();
        reset_for_source(&mut guard, &source);
        needs_refresh(now, guard.attempted_at, guard.error.is_some())
    };
    if refresh {
        spawn_refresh(source.clone());
    }
    let guard = state().lock_recover();
    snapshot_from(&guard, &source, REFRESHING.load(Ordering::Acquire))
}

pub(crate) fn refresh() -> MarketSnapshot {
    let Some(source) = configured_source() else {
        return snapshot();
    };
    {
        let mut guard = state().lock_recover();
        reset_for_source(&mut guard, &source);
    }
    spawn_refresh(source.clone());
    let guard = state().lock_recover();
    snapshot_from(&guard, &source, REFRESHING.load(Ordering::Acquire))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> MarketEntry {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id,
            "version": "1.0.0"
        }))
        .expect("市场条目应当可解析")
    }

    #[test]
    fn parse_entries_reports_parse_error() {
        assert!(parse_entries("[]").is_ok());
        let error = parse_entries("not json").expect_err("非法 JSON 应报错");
        assert!(error.contains("市场目录解析失败"));
    }

    #[test]
    fn failure_keeps_cached_entries_and_records_error() {
        let mut state = MarketState {
            source: "https://example.invalid/market.json".into(),
            attempted_at: 100,
            fetched_at: 100,
            entries: vec![entry("weather")],
            error: None,
        };
        apply_failure(&mut state, 200, "市场目录读取失败: 超时".into());
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].id, "weather");
        assert_eq!(state.fetched_at, 100);
        assert_eq!(state.attempted_at, 200);
        assert_eq!(state.error.as_deref(), Some("市场目录读取失败: 超时"));
    }

    #[test]
    fn success_replaces_entries_and_clears_error() {
        let mut state = MarketState {
            source: "https://old.invalid/market.json".into(),
            attempted_at: 100,
            fetched_at: 100,
            entries: vec![entry("old")],
            error: Some("上次失败".into()),
        };
        apply_success(
            &mut state,
            "https://new.invalid/market.json",
            vec![entry("new")],
            300,
        );
        assert_eq!(state.source, "https://new.invalid/market.json");
        assert_eq!(state.entries[0].id, "new");
        assert_eq!(state.fetched_at, 300);
        assert_eq!(state.attempted_at, 300);
        assert!(state.error.is_none());
    }

    #[test]
    fn retry_interval_depends_on_last_attempt_outcome() {
        assert!(needs_refresh(0, 0, false));
        assert!(!needs_refresh(100, 100, false));
        assert!(!needs_refresh(399, 100, false));
        assert!(needs_refresh(400, 100, false));
        assert!(!needs_refresh(159, 100, true));
        assert!(needs_refresh(160, 100, true));
    }

    #[test]
    fn cache_round_trip_preserves_entries_and_source() {
        let path = std::env::temp_dir().join(format!(
            "ai_chat_market_cache_{}.json",
            std::process::id()
        ));
        let cache = MarketCache {
            source: "https://example.invalid/market.json".into(),
            fetched_at: 123,
            entries: vec![entry("weather")],
        };
        util::save_at(&path, "test_market_cache", &cache);
        let loaded: MarketCache = util::load_at(&path, "test_market_cache");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.source, cache.source);
        assert_eq!(loaded.fetched_at, cache.fetched_at);
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].id, "weather");
    }
}
