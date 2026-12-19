//! 插件协作式退出：plugin_exit 只发出停止信号，plugin_main 负责收尾并等待后台线程结束。
//!
//! 宿主在卸载前调用 `plugin_exit`，然后等待 `plugin_main` 返回。退出回调不能做耗时
//! 清理，否则会卡住宿主的停止请求；清理与等待统一放在 `plugin_main` 的收尾路径里。
//!
//! - 长时间循环与阻塞队列通过本模块的停止信号提前醒来；
//! - `logging::spawn` / `logging::spawn_named` 启动的线程都会登记完成标记，
//!   收尾时等待所有工作线程退出后才释放日志后台线程，避免动态库卸载后仍有线程执行插件代码。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::util::MutexExt;

/// 阻塞队列检查退出信号的间隔；只影响收尾速度，不影响正常消息延迟。
const RECV_POLL_INTERVAL: Duration = Duration::from_millis(50);

static RUNNING: AtomicBool = AtomicBool::new(true);
static STOP_SIGNAL: Mutex<()> = Mutex::new(());
static STOP_WAIT: Condvar = Condvar::new();
static THREAD_STATE: Mutex<ThreadState> = Mutex::new(ThreadState { active: 0 });
static THREAD_DONE: Condvar = Condvar::new();

struct ThreadState {
    active: usize,
}

/// 工作线程的完成标记：线程函数返回（或 unwind）时递减计数。
pub(crate) struct ThreadToken;

impl Drop for ThreadToken {
    fn drop(&mut self) {
        let mut state = THREAD_STATE.lock_recover();
        state.active = state.active.saturating_sub(1);
        if state.active == 0 {
            THREAD_DONE.notify_all();
        }
    }
}

/// 在真正 spawn 线程之前登记一个完成标记，避免线程结束后才登记的竞态。
pub(crate) fn register_thread() -> ThreadToken {
    THREAD_STATE.lock_recover().active += 1;
    ThreadToken
}

pub(crate) fn is_running() -> bool {
    RUNNING.load(Ordering::Acquire)
}

/// 请求插件退出；由 plugin_exit 或收尾守卫调用，可重复调用。
pub(crate) fn request_stop() {
    let _signal = STOP_SIGNAL.lock_recover();
    RUNNING.store(false, Ordering::Release);
    STOP_WAIT.notify_all();
}

/// 可被停止信号打断的休眠；返回 false 表示已经收到退出请求。
pub(crate) fn sleep(duration: Duration) -> bool {
    if !is_running() {
        return false;
    }
    let deadline = Instant::now() + duration;
    let mut signal = STOP_SIGNAL.lock_recover();
    loop {
        if !is_running() {
            return false;
        }
        let now = Instant::now();
        if now >= deadline {
            return true;
        }
        let (next, _) = STOP_WAIT
            .wait_timeout(signal, deadline - now)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        signal = next;
    }
}

/// 等待队列任务；收到停止请求或发送端全部关闭时返回 None。
pub(crate) fn recv<T>(receiver: &Receiver<T>) -> Option<T> {
    loop {
        if !is_running() {
            return None;
        }
        match receiver.recv_timeout(RECV_POLL_INTERVAL) {
            Ok(item) => return Some(item),
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// 等待所有登记的工作线程退出；由 plugin_main 收尾路径调用。
pub(crate) fn wait_for_threads() {
    let mut state = THREAD_STATE.lock_recover();
    while state.active > 0 {
        state = THREAD_DONE
            .wait(state)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}
