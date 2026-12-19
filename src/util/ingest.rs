//! 主循环 → 工作线程的一次性转交队列
//!
//! 通知（crate::notice）与好友申请（crate::request）是同一条纪律的两个实例：
//! 解析、滤壳、落盘、调 NapCat 全部在工作线程上做，1ms 主循环只做一次 try_send。
//! 纪律只有一份，实现也就只有一份：
//!
//! - 容量固定，**满了就丢**并记一条 debug：载荷是感官不是业务，宁可少感觉一次，
//!   也不让主循环为一条 group_msg_emoji_like 停一下。
//! - 线程只起一次（OnceLock::set 失败即返回）；没起来时 handoff 静默丢弃，
//!   不 panic——插件入口是 extern "C"，一次 panic 不刷日志。
//! - 处理器是 fn(&str) 而不是闭包：这两条入口的 handle 都是自由函数，
//!   线程里除了 recv 与调用没有别的状态。

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use tracing::debug;

/// 一条"主循环只转交、工作线程干活"的入口队列
pub(crate) struct Ingest {
    /// 日志与丢弃记录里的名字（notice / request）
    name: &'static str,
    capacity: usize,
    tx: OnceLock<SyncSender<String>>,
}

impl Ingest {
    /// 定义一个入口队列（只能是 static：tx 要在整个进程里只被设置一次）
    pub(crate) const fn new(name: &'static str, capacity: usize) -> Self {
        Self {
            name,
            capacity,
            tx: OnceLock::new(),
        }
    }

    /// 启动工作线程（只应在 run_plugin 里调用一次）
    pub(crate) fn start(&self, handle: fn(&str)) {
        let (tx, rx) = sync_channel(self.capacity);
        if self.tx.set(tx).is_err() {
            return;
        }
        crate::logging::spawn(move || worker(rx, handle));
    }

    /// 主循环把一条载荷交给工作线程：永不阻塞
    pub(crate) fn handoff(&self, json: &str) {
        let Some(tx) = self.tx.get() else {
            return;
        };
        if let Err(error) = tx.try_send(json.to_owned()) {
            debug!(queue = self.name, %error, "队列已满或线程已退出，这条丢弃");
        }
    }
}

fn worker(rx: Receiver<String>, handle: fn(&str)) {
    while let Some(json) = crate::shutdown::recv(&rx) {
        handle(&json);
    }
}
