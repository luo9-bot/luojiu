//! 插件自己的日志管线：只属于插件线程，**绝不设置进程全局 dispatcher**。
//!
//! 为什么不能 init()：插件是 extern "C" 的 cdylib，跑在宿主（luo9_bot）进程里。
//! 宿主自己的 utils::logger 已经 try_init() 过全局订阅，插件再初始化只会拿到
//! SetGlobalDefaultError("a global default trace dispatcher has already been set")；
//! 而 extern "C" 边界上的 panic 不是 unwind 而是 abort——一次重复初始化就会把
//! **整个 bot 进程**带走（2026-12-09 现场：装插件后 thread caused non-unwinding panic）。
//!
//! 所以这里只做两件事：
//!
//! 1. 构建一份插件自己的 Dispatch（文件 + stdout 两层），用
//!    tracing::dispatcher::set_default 装到**本线程**；
//! 2. spawn / spawn_named 在每个插件线程的入口装同一份订阅。
//!
//! 宿主的订阅照常工作（它的控制台/内存日志不受影响），插件日志照常落
//! data/plugin_ai_chat/logs/ai_chat.log.YYYY-MM-DD，插件 WebUI 的「运行日志」读的就是它。
//!
//! 代价是明确的：**没经过 spawn 包装的线程**（例如某个库自己起的线程）不会写进
//! 插件日志文件，它的日志回落到宿主订阅——不丢，只是不在这里。新增线程请一律走 spawn。

use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;

use tracing::Dispatch;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

use crate::util::MutexExt;

/// 插件唯一的订阅实例；OnceLock 保证文件 appender 只建一次
static DISPATCH: OnceLock<Dispatch> = OnceLock::new();

/// non_blocking writer 的 guard；收尾时取出释放，让日志后台线程随插件一起结束。
static FILE_GUARD: Mutex<Option<tracing_appender::non_blocking::WorkerGuard>> = Mutex::new(None);

/// 本次运行实际生效的级别（log.enabled: false 时为 error）
static LEVEL: OnceLock<String> = OnceLock::new();

/// 在当前线程安装插件订阅；plugin_main 与每个 spawn 出来的线程都走这里
pub(crate) fn init() {
    let dispatch = dispatch();
    // guard 故意泄漏：本线程整个生命周期都用这份订阅，提前 drop 会让日志回到宿主订阅
    std::mem::forget(tracing::dispatcher::set_default(dispatch));
}

/// 起一个插件线程：入口先装订阅，再跑任务
pub(crate) fn spawn<F, R>(task: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let token = crate::shutdown::register_thread();
    std::thread::spawn(move || {
        let _token = token;
        init();
        task()
    })
}

/// 同 spawn，但给线程起个名字（便于 /proc/<pid>/task 与 panic 输出定位）
pub(crate) fn spawn_named<F, R>(name: &str, task: F) -> std::io::Result<JoinHandle<R>>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let token = crate::shutdown::register_thread();
    std::thread::Builder::new().name(name.to_string()).spawn(move || {
        let _token = token;
        init();
        task()
    })
}

/// 插件收尾：所有工作线程结束后释放日志后台线程与文件缓冲。
pub(crate) fn shutdown() {
    drop(FILE_GUARD.lock_recover().take());
}

/// 本次运行的生效级别（供启动日志标注）
pub(crate) fn level() -> &'static str {
    LEVEL.get().map(String::as_str).unwrap_or("info")
}

fn dispatch() -> &'static Dispatch {
    DISPATCH.get_or_init(build)
}

/// 文件 + stdout 两层订阅；格式、级别与历史版本保持一致
fn build() -> Dispatch {
    use time::macros::format_description;

    // 日志目录与数据目录同源推导：这里早于 config::init()，不能走 data_dir()
    let log_dir = crate::config::logs_dir();
    std::fs::create_dir_all(&log_dir).ok();
    let file_appender = tracing_appender::rolling::daily(&log_dir, "ai_chat.log");
    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);
    *FILE_GUARD.lock_recover() = Some(guard);

    // 从配置读取日志级别 (config.yaml 可能在 init 之前)
    let log_config = read_log_config(&log_dir);
    let log_level = log_config
        .as_ref()
        .map(|c| c.level.as_str())
        .unwrap_or("info");
    let log_enabled = log_config.as_ref().map(|c| c.enabled).unwrap_or(true);
    // 禁用日志时用 error 级别，实际上不输出任何内容
    let effective_level = if log_enabled { log_level } else { "error" };
    LEVEL.set(effective_level.to_string()).ok();

    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("plugin_ai_chat={effective_level},warn")));

    // 使用东八区（北京时间）格式: 2026-05-03 14:30:45
    let timer = fmt::time::LocalTime::new(format_description!(
        "[year]-[month]-[day] [hour]:[minute]:[second]"
    ));

    // target 必须保留：没有它一行 "memory: 写入失败" 看不出是哪个模块报的，
    // WebUI 的「问题来源」也只能凭空猜。文件与控制台用同一套格式。
    let file_layer = fmt::layer()
        .with_writer(file_writer)
        .with_ansi(false)
        .with_timer(timer.clone());
    let stdout_layer = fmt::layer().with_ansi(false).with_timer(timer);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(file_layer)
        .with(stdout_layer)
        .with(crate::log_forward::ForwardLayer)
        .into()
}

/// 轻量读取 config.yaml 中的 log 配置 (在完整 config::init 之前调用)
fn read_log_config(log_dir: &std::path::Path) -> Option<crate::config::LogConfig> {
    // log_dir = data/plugin_ai_chat/logs, config = data/plugin_ai_chat/config.yaml
    let config_path = log_dir.parent()?.join("config.yaml");
    let content = std::fs::read_to_string(&config_path).ok()?;
    #[derive(serde::Deserialize)]
    struct Partial {
        log: Option<crate::config::LogConfig>,
    }
    serde_yaml::from_str::<Partial>(&content).ok()?.log
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 裸线程（没有线程内订阅）里 INFO 是否可见——即进程全局 dispatcher 的形状
    fn bare_thread_sees_info() -> bool {
        std::thread::spawn(|| tracing::enabled!(tracing::Level::INFO))
            .join()
            .expect("探测线程不应 panic")
    }

    /// 插件的日志安装**不得**占用进程全局 dispatcher：宿主可能已经装好一个了。
    ///
    /// 判据是"裸线程看到的事件"，而不是 `has_been_set()`——后者被 `set_default`
    /// 一起置位，无法区分线程级与全局。
    #[test]
    fn installing_never_claims_the_global_dispatcher() {
        let before = bare_thread_sees_info();
        init();
        let after = bare_thread_sees_info();
        assert_eq!(
            before, after,
            "插件入口不能设置全局默认订阅（会与宿主冲突并以 abort 收场）"
        );
        assert!(!after, "进程全局 dispatcher 必须保持原样（这里是未设置）");
    }

    /// 插件线程必须继承插件订阅：否则日志会静默回落到宿主订阅、进不了插件日志文件。
    #[test]
    fn spawned_threads_inherit_the_plugin_subscription() {
        // 本地日志可能被配置为 error 级别；检查最低仍启用的级别，避免测试依赖用户配置。
        let enabled = spawn(|| tracing::enabled!(tracing::Level::ERROR))
            .join()
            .expect("插件线程不应 panic");
        assert!(enabled, "spawn 出来的线程必须能写到插件自己的日志管线");
    }

    /// 没有经过 spawn 的裸线程不具备插件订阅——这正是"新增线程请走 spawn"的理由。
    #[test]
    fn bare_threads_do_not_inherit() {
        let enabled = std::thread::spawn(|| tracing::enabled!(tracing::Level::INFO))
            .join()
            .expect("裸线程不应 panic");
        assert!(!enabled, "未包装的线程不应继承插件订阅");
    }
}
