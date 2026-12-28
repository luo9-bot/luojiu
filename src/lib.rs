//! ai_chat —— QQ 聊天机器人插件
//!
//! ## 生产代码不得 panic
//!
//! `AGENTS.md` §硬性要求 5 要求生产代码不使用可能由外部输入、文件、网络或
//! 数据库状态触发的 `unwrap`/`expect`/`panic`。这条规则曾经只是纪律，本仓
//! 有过 143 处；现在由编译器执行：
//!
//! 插件入口是 `extern "C"`，一次 panic 不会刷新日志，而在 1ms 轮询模型下
//! 它会让**整条消息路径消失**。测试代码不在此列——那里的 `unwrap` 就是断言。
//!
//! ## 可见性不该是纪律
//!
//! 这个 crate 只被 `extern "C"` 入口和它自己使用，没有外部 Rust 消费者。
//! 但 `pub` 有一层副作用：**它对 dead_code 分析隐身**。曾经满仓 `pub` 让
//! 约 1100 行死代码长期不被报告（设计文档 §13.3）。`unreachable_pub` 把
//! "这个 `pub` 其实没人能用到"变成编译期错误，于是清理不会随时间回流。
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
#![warn(unreachable_pub)]

pub(crate) mod activity;
pub(crate) mod admin;
pub(crate) mod ai;
pub(crate) mod anti_injection;
pub(crate) mod archive;
pub(crate) mod circadian;
pub(crate) mod config;
pub(crate) mod conversation;
pub(crate) mod conversation_end;
pub(crate) mod crisis;
#[cfg(feature = "plugin")]
pub(crate) mod cron;
pub(crate) mod data_wipe;
pub(crate) mod db;
pub(crate) mod emoji;
pub(crate) mod emotion;
pub(crate) mod extension;
pub(crate) mod learner;
pub(crate) mod log_files;
pub(crate) mod log_forward;
pub(crate) mod logging;
pub(crate) mod memory;
pub(crate) mod mind;
pub(crate) mod mute;
pub(crate) mod notice;
pub(crate) mod person_info;
pub(crate) mod personal_tasks;
pub(crate) mod prompt;
pub(crate) mod quota;
pub(crate) mod recall;
pub(crate) mod reminder;
pub(crate) mod reply_effect;
pub(crate) mod request;
pub(crate) mod runtime;
pub(crate) mod schedule;
#[cfg(feature = "plugin")]
pub(crate) mod sender;
pub(crate) mod shutdown;
pub(crate) mod social_battery;
pub(crate) mod speech;
pub(crate) mod state;
pub(crate) mod sticker;
pub(crate) mod tracking;
pub(crate) mod util;
pub(crate) mod vision;
pub(crate) mod voice;
pub(crate) mod working_memory;
pub(crate) mod world;

mod maintenance;

use maintenance::{
    LAST_MEMORY_REVIEW, LAST_PROACTIVE_CHECK, schedule_periodic_maintenance,
    schedule_reminder_tick,
};

// ── 测试模式下的 stub ────────────────────────────────────────
#[cfg(not(feature = "plugin"))]
mod cron {
    pub fn handle_task_event(_json: &str) {}
}
#[cfg(not(feature = "plugin"))]
mod sender {
    pub fn send_msg(_group_id: u64, _user_id: u64, _text: &str) {}
    pub fn safe_send(_group_id: u64, _user_id: u64, _reply: &str, _incoming: &str) -> bool {
        true
    }
    pub fn safe_send_quiet(_group_id: u64, _user_id: u64, _reply: &str) -> bool {
        true
    }
    pub fn safe_send_system_quiet(_group_id: u64, _user_id: u64, _reply: &str) -> bool {
        true
    }
    pub fn safe_send_quiet_quoting(
        _group_id: u64,
        _user_id: u64,
        _reply: &str,
        _quote: Option<i64>,
    ) -> bool {
        true
    }
}

use crate::util::{MutexExt, RwLockReadExt, RwLockWriteExt};
#[cfg(feature = "plugin")]
use luo9_sdk::bus::Bus;
#[cfg(feature = "plugin")]
use luo9_sdk::payload::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock, RwLock};
use std::thread;
use std::time::Duration;
use tracing::{debug, error, info, warn};

/// 正在处理中的用户集合 (group_id, user_id)，防止同一用户的消息被并发处理
static PROCESSING_USERS: OnceLock<Mutex<HashSet<(u64, u64)>>> = OnceLock::new();

pub(crate) fn processing_users() -> &'static Mutex<HashSet<(u64, u64)>> {
    PROCESSING_USERS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 消息处理队列：替代 thread::spawn，串行化处理避免并发混乱
pub(crate) struct MessageQueue {
    pub(crate) tx: mpsc::Sender<ProcessingTask>,
}

pub(crate) struct ProcessingTask {
    pub(crate) group_id: u64,
    pub(crate) user_msgs: Vec<conversation::handler::GroupBatch>,
}

pub(crate) static MESSAGE_QUEUE: OnceLock<MessageQueue> = OnceLock::new();

fn init_message_queue() {
    let (tx, rx) = mpsc::channel::<ProcessingTask>();
    MESSAGE_QUEUE.set(MessageQueue { tx }).ok();

    crate::logging::spawn(move || {
        while let Some(task) = crate::shutdown::recv(&rx) {
            conversation::handler::process_group_batch(task.group_id, &task.user_msgs);
        }
    });
}

/// RAII guard: 确保在作用域结束时移除用户的处理中标记
pub(crate) struct ProcessingGuard {
    pub(crate) group_id: u64,
    pub(crate) user_id: u64,
}

impl Drop for ProcessingGuard {
    fn drop(&mut self) {
        processing_users()
            .lock_recover()
            .remove(&(self.group_id, self.user_id));
    }
}

/// 跨线程共享状态 (对话历史、回复时间、bot消息等)
static SHARED_STATE: OnceLock<RwLock<state::SharedState>> = OnceLock::new();

fn shared_state() -> &'static RwLock<state::SharedState> {
    SHARED_STATE.get_or_init(|| RwLock::new(state::SharedState::new()))
}

pub(crate) fn with_shared_state<F, R>(f: F) -> R
where
    F: FnOnce(&mut state::SharedState) -> R,
{
    let mut s = shared_state().write_recover();
    f(&mut s)
}

pub(crate) fn read_shared_state<F, R>(f: F) -> R
where
    F: FnOnce(&state::SharedState) -> R,
{
    let s = shared_state().read_recover();
    f(&s)
}

/// 门禁状态（谁在对话、谁被拉黑）。
///
/// 进程级共享：admin 线程、消息队列线程、主循环线程看到的必须是同一份。
/// 读多写少，因此用 `RwLock`；锁中毒只意味着某次写入中断，内存里的集合
/// 仍是自洽的，所以取回内部值继续用，而不是 panic（主循环不能因它停摆）。
static GATE: OnceLock<RwLock<state::GateState>> = OnceLock::new();

fn gate() -> &'static RwLock<state::GateState> {
    GATE.get_or_init(|| RwLock::new(state::GateState::load()))
}

pub(crate) fn gate_read<F, R>(f: F) -> R
where
    F: FnOnce(&state::GateState) -> R,
{
    let guard = gate().read_recover();
    f(&guard)
}

pub(crate) fn gate_write<F, R>(f: F) -> R
where
    F: FnOnce(&mut state::GateState) -> R,
{
    let mut guard = gate().write_recover();
    f(&mut guard)
}

/// 运行时拉黑/解禁的唯一入口
///
/// 三步顺序是刻意的：先改内存（权威、立即可见），再写状态库（持久），
/// 最后留审计。状态库写入失败只留痕，不阻断内存改动——拉黑一个正在发
/// 注入的人是安全操作，不该因为磁盘问题而失败。
pub(crate) fn set_blacklisted(actor: db::Actor, user_id: u64, blocked: bool) {
    if !gate_write(|g| g.set_blacklisted(user_id, blocked)) {
        return;
    }
    let db = db::db();
    let persisted = if blocked {
        db.add_blocked(user_id, "")
    } else {
        db.remove_blocked(user_id)
    };
    if let Err(error) = persisted {
        warn!(%error, user_id, "state: 黑名单写库失败（内存已生效）");
    }
    if let Err(error) = db.record_audit(
        actor,
        if blocked {
            "blocklist_add"
        } else {
            "blocklist_remove"
        },
        &format!("user={user_id}"),
    ) {
        warn!(%error, "state: 审计写入失败");
    }
}

/// 运行时黑名单快照（供 admin 与管理命令读取）
pub fn get_blacklist() -> Vec<u64> {
    gate_read(|g| g.blacklisted().collect())
}

thread_local! {
    /// 批次缓冲属于主循环线程：后台线程不得触碰（见 `state::BatchBuffer`）
    static BATCHES: RefCell<state::BatchBuffer> = RefCell::new(state::BatchBuffer::default());
}

pub(crate) fn batches<F, R>(f: F) -> R
where
    F: FnOnce(&mut state::BatchBuffer) -> R,
{
    BATCHES.with(|b| f(&mut b.borrow_mut()))
}


// ── 插件入口 ────────────────────────────────────────────────────

/// 收尾守卫：停止后台线程并等待它们全部退出。
///
/// 动态库卸载时只要还有线程执行插件代码就会崩溃，所以 `plugin_main` 返回前必须完成等待；
/// 宿主会在调用 `plugin_exit` 后等待 `plugin_main` 线程结束。
struct RuntimeShutdownGuard;

impl Drop for RuntimeShutdownGuard {
    fn drop(&mut self) {
        crate::shutdown::request_stop();
        crate::shutdown::wait_for_threads();
        info!("plugin: 后台线程已全部停止");
    }
}

#[cfg(feature = "plugin")]
#[unsafe(no_mangle)]
pub extern "C" fn plugin_main() {
    // 全量清理必须在日志/配置/状态库打开任何文件之前完成，否则旧数据会被运行中的句柄占住
    let wipe_outcome = crate::data_wipe::apply_pending(
        &crate::config::default_data_path(),
        crate::util::now_secs(),
    );
    // 插件自己的日志管线：只装在本线程，绝不碰宿主的全局 dispatcher（见 logging 模块文档）
    logging::init();
    match wipe_outcome {
        Ok(Some(record)) => info!(
            archive = %record.name,
            moved = record.moved.len(),
            "data_wipe: 启动前旧数据已移入 old 归档"
        ),
        Ok(None) => {}
        Err(error) => error!(%error, "data_wipe: 启动前旧数据清理失败"),
    }
    // 初始化与主循环整体兜住 panic：extern "C" 边界上的 panic 不是 unwind 而是 abort，
    // 一个插件的 bug 不该带走整个宿主进程。这里把它降级成一条 ERROR + 本线程结束。
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run_plugin));
    if let Err(payload) = outcome {
        error!(
            panic = %panic_message(payload.as_ref()),
            "plugin: 未捕获的 panic 已被拦截，插件停止，宿主进程继续"
        );
    }
    // 工作线程都已结束，最后释放日志后台线程；此后不再写插件日志。
    logging::shutdown();
}

/// 可选退出回调：宿主通知插件停止时调用。
///
/// 只发出停止信号并立即返回；等待后台线程与清理资源由 `plugin_main` 线程收尾，
/// 避免耗时清理卡住宿主的卸载请求。
#[cfg(feature = "plugin")]
#[unsafe(no_mangle)]
pub extern "C" fn plugin_exit() {
    crate::shutdown::request_stop();
}

/// panic 载荷 → 可读消息（`&str` 与 `String` 两种载荷）
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic（载荷不可读）".to_string())
}

/// 插件的初始化与 1ms 主循环（真正的工作体）
fn run_plugin() {
    let _runtime_shutdown = RuntimeShutdownGuard;
    config::init();
    // 私聊对话历史落在状态库里：启动后先把最近一段装回内存，聊天不因重启断片。
    conversation::history::restore(config::get().conversation.max_history);
    extension::initialize();
    let _extension_shutdown = extension::ShutdownGuard;
    // Growth Lab Phase A is initialized before live message processing; it only records telemetry.
    mind::growth_lab::init();
    info!(
        version = env!("CARGO_PKG_VERSION"),
        model = %config::get().model,
        level = logging::level(),
        "plugin: 启动完成（本次运行的日志起点）"
    );

    // 初始化 PromptManager（加载所有 .prompt 模板文件）
    prompt::PromptManager::init(config::data_dir());

    // 初始化记忆系统（JSON 存储）
    memory::init();

    // 初始化知识图谱
    memory::graph::init();

    // 初始化内置表情包（NeSticker）
    sticker::init_ne_stickers();

    // 初始化防注入模块
    anti_injection::init();

    // 初始化消息处理队列（串行化处理，避免并发混乱）
    init_message_queue();
    speech::init();

    // NapCat 通知（被戳……）：主循环只转交，解析与回戳都在这个线程上
    notice::start();

    // 好友申请与群邀请：同样只转交，滤壳、入流、落台账都在这个线程上
    request::start();

    // 初始化配额系统
    quota::init();

    // 状态库（激活/黑名单/审计的唯一权威）。必须在门禁状态之前：
    // `gate()` 会从它载入快照。
    if let Err(error) = db::init() {
        error!(%error, "db: 状态库初始化失败，本次运行的激活与黑名单不会持久化");
    }
    // 旧 blocklist.json / emotion.json 只导入一次：不导入会让先前被拉黑的人
    // 静默恢复发言，也会让所有用户的情绪状态一起归零
    if let Err(error) = db::legacy::migrate_legacy_blocklist() {
        error!(%error, "db: 旧黑名单迁移失败");
    }
    if let Err(error) = db::legacy::migrate_legacy_emotion() {
        error!(%error, "db: 旧情绪状态迁移失败");
    }
    if let Err(error) = db::legacy::migrate_legacy_working_memory() {
        error!(%error, "db: 旧工作记忆迁移失败");
    }
    if let Err(error) = db::legacy::migrate_legacy_api_usage() {
        error!(%error, "db: 旧用量记录迁移失败");
    }
    if let Err(error) = db::legacy::migrate_legacy_cognitive_state() {
        error!(%error, "db: 旧认知状态迁移失败");
    }
    if let Err(error) = db::legacy::migrate_legacy_quota() {
        error!(%error, "db: 旧配额记录迁移失败");
    }
    if let Err(error) = db::legacy::migrate_legacy_per_user_files() {
        error!(%error, "db: 旧人物/关系档案迁移失败");
    }

    // 门禁状态提前初始化：不能让后台线程在配置未就绪时惰性创建它
    let _ = gate();

    // ── 同步 config.blacklist 到运行时黑名单 ──
    // 逐个走唯一入口（内存 + 状态库 + 审计）：配置里的名单也是状态的一部分，
    // 跳过写库会让"配置里拉黑了但运行时没有"重新出现
    {
        let cfg = config::get();
        for &uid in &cfg.blacklist {
            set_blacklisted(db::Actor::Boot, uid, true);
        }
    }

    // ── 默认启动对话用户 ──
    // 根据配置自动开启指定用户的私聊
    {
        let cfg = config::get();
        let whitelist = &cfg.whitelist;
        let blacklist = &cfg.blacklist;

        for &user_id in &cfg.auto_start_users {
            // 检查白名单/黑名单
            if !whitelist.is_empty() && !whitelist.contains(&user_id) {
                debug!(user_id, "auto_start: skipped (not in whitelist)");
                continue;
            }
            if !blacklist.is_empty() && blacklist.contains(&user_id) {
                debug!(user_id, "auto_start: skipped (in blacklist)");
                continue;
            }

            // 自动开启对话（走唯一入口：内存 + 状态库 + 审计）
            toggle_private_chat(db::Actor::Boot, user_id, true);
            info!(user_id, "auto_start: 活跃用户私聊");
        }
    }

    // ── 默认启动群聊 ──
    // 根据配置自动开启指定群聊
    {
        let cfg = config::get();
        for &group_id in &cfg.auto_start_groups {
            toggle_group_chat(db::Actor::Boot, group_id, true);
            info!(group_id, "auto_start: 活跃群聊");
        }
    }

    // 启动管理后台 (后台线程)
    if !config::get().admin.token.is_empty() {
        crate::logging::spawn(admin::start_server);
    }

    // 表情包维护线程（定期清理 + steal_emoji + do_replace）
    crate::logging::spawn(|| {
        while crate::shutdown::sleep(Duration::from_secs(3600)) {
            sticker::maintenance();
            let cfg = crate::config::get();
            if cfg.sticker.steal_emoji {
                sticker::steal_emoji_scan();
            }
            if cfg.sticker.do_replace {
                sticker::do_replace_eviction(cfg.sticker.max_reg_num);
            }
        }
    });

    // 初始化定时器，避免启动时立即触发
    let now = util::now_secs();
    LAST_PROACTIVE_CHECK.store(now, Ordering::Relaxed);
    LAST_MEMORY_REVIEW.store(now, Ordering::Relaxed);

    // 订阅失败不再 panic：原先三处 `unwrap()` 意味着任何一次失败都让
    // **整个循环从未开始**，而外部只看到日志里一条 panic——既不知道
    // 哪些能力可用，也无法重试（见 .docs/counter-world-design.md §1.2）。
    // 现在失败是一个具名的可观测状态：逐主题记录，然后空转。
    let (msg_sub, task_sub, ver_sub, notice_sub, request_sub) = match (
        Bus::topic("luo9_message").subscribe(),
        Bus::topic("luo9_task").subscribe(),
        Bus::topic("luo9_version").subscribe(),
        Bus::topic("luo9_notice").subscribe(),
        Bus::topic("luo9_request").subscribe(),
    ) {
        (Ok(msg), Ok(task), Ok(ver), Ok(notice), Ok(request)) => (msg, task, ver, notice, request),
        (msg, task, ver, notice, request) => {
            error!(
                message_topic = msg.is_ok(),
                task_topic = task.is_ok(),
                version_topic = ver.is_ok(),
                notice_topic = notice.is_ok(),
                request_topic = request.is_ok(),
                "plugin: 消息总线订阅失败，业务能力不可用"
            );
            idle_loop();
            return;
        }
    };
    let msg_topic = Bus::topic("luo9_message");
    let task_topic = Bus::topic("luo9_task");
    let ver_topic = Bus::topic("luo9_version");
    let notice_topic = Bus::topic("luo9_notice");
    let request_topic = Bus::topic("luo9_request");

    while crate::shutdown::is_running() {
        if let Some(json) = msg_topic.pop(msg_sub)
            && let Some(BusPayload::Message(msg)) = BusPayload::parse(&json)
        {
            extension::dispatch_event(&json);
            let arrived_at_ms = util::now_millis();
            match msg.message_type {
                MsgType::Group => {
                    let group_id = msg.group_id.unwrap_or(0);
                    let message_id = msg.onebot_message_id().unwrap_or(0);
                    let nickname = msg.sender.as_ref().map(|s| s.nickname.as_str());
                    let card = msg.sender.as_ref().map(|s| s.card.as_str());
                    if !speech::handoff_group(
                        group_id,
                        msg.user_id,
                        message_id,
                        nickname,
                        card,
                        &msg.message,
                        arrived_at_ms,
                    ) {
                        conversation::handle_group_msg(
                            group_id,
                            msg.user_id,
                            message_id,
                            nickname,
                            card,
                            &msg.message,
                            arrived_at_ms,
                        );
                    }
                }
                MsgType::Private => {
                    let message_id = msg.onebot_message_id().unwrap_or(0);
                    let nickname = msg.sender.as_ref().map(|s| s.nickname.as_str());
                    let card = msg.sender.as_ref().map(|s| s.card.as_str());
                    if !speech::handoff_private(
                        msg.user_id,
                        message_id,
                        nickname,
                        card,
                        &msg.message,
                        arrived_at_ms,
                    ) {
                        conversation::handle_private_msg(
                            msg.user_id,
                            message_id,
                            nickname,
                            card,
                            &msg.message,
                            arrived_at_ms,
                        );
                    }
                }
                _ => {}
            }
        }

        if let Some(json) = task_topic.pop(task_sub) {
            cron::handle_task_event(&json);
        }

        // 通知只在主循环里做一次非阻塞转交：真正的活在工作线程
        if let Some(json) = notice_topic.pop(notice_sub) {
            notice::handoff(&json);
        }

        // 好友申请与群邀请同理：转交即返回，不在 1ms tick 上碰网络与磁盘
        if let Some(json) = request_topic.pop(request_sub) {
            request::handoff(&json);
        }

        // 已被撤回的话先从批次里摘掉，再判断"这段话说完了"
        conversation::batch::retract_recalled();
        speech::drain_ready();
        conversation::batch::process_expired_batches();

        // 周期性维护：这里只做判定与投递，维护本身在后台线程
        schedule_periodic_maintenance();
        // 提醒有自己的节拍（30s），不跟维护间隔一起变慢
        schedule_reminder_tick();

        // ── 版本查询 ──
        if let Some(json) = ver_topic.pop(ver_sub)
            && luo9_sdk::version::is_version_query(&json)
        {
            luo9_sdk::version::reply_version(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
        }

        thread::sleep(Duration::from_millis(1));
    }
}

/// 订阅失败时的兜底：保持线程存活，并周期性记录状态
///
/// 不 panic 是为了让"插件活着但能力不可用"成为一个**可观测状态**，
/// 而不是一条 panic 之后的静默。心跳存在是为了让运维能看出
/// "还在空转"与"已经死掉"的区别。
fn idle_loop() {
    warn!("plugin: 进入空转——消息总线不可用，业务能力全部关闭");
    while crate::shutdown::sleep(Duration::from_secs(60)) {
        warn!("plugin: 仍处于空转（消息总线不可用）");
    }
}

// ── 对话管理 API（供 admin.rs 与消息队列线程调用） ─────────────
//
// 这些入口直接读/写进程级门禁状态，因此后台的改动对主循环**立即生效**。
// 早先它们读的是每 5 秒同步一次的 `SharedState` 快照、写的是 admin 线程
// 自己的 `thread_local` 副本，结果是"对话开关功能从未生效过"。

/// 获取所有活跃群聊 ID
pub fn get_active_groups() -> Vec<u64> {
    gate_read(|g| g.active_groups().collect())
}

/// 获取所有活跃私聊用户 ID
pub fn get_active_users() -> Vec<u64> {
    gate_read(|g| g.active_users().collect())
}

/// 开启/关闭群聊，返回是否改变了状态
///
/// 与 [`set_blacklisted`] 同样的三步：内存 → 状态库 → 审计。
/// 先前的实现只改内存，于是**激活状态从不落盘**：后台开的对话重启即失。
pub(crate) fn toggle_group_chat(actor: db::Actor, group_id: u64, enable: bool) -> bool {
    apply_activation(actor, db::Scope::Group, group_id, enable)
}

/// 开启/关闭私聊，返回是否改变了状态
///
/// 关闭时不去动批次缓冲：那是主循环线程独有的状态，而缓冲到期后
/// 仍会在入口处被门禁拦下（`handle_private_msg` 检查是否活跃）。
pub(crate) fn toggle_private_chat(actor: db::Actor, user_id: u64, enable: bool) -> bool {
    apply_activation(actor, db::Scope::Private, user_id, enable)
}

/// 两个作用域共用的写路径
fn apply_activation(actor: db::Actor, scope: db::Scope, id: u64, enable: bool) -> bool {
    let changed = gate_write(|g| match scope {
        db::Scope::Group => g.set_group_active(id, enable),
        db::Scope::Private => g.set_private_active(id, enable),
    });
    if !changed {
        return false;
    }

    let db = db::db();
    if let Err(error) = db.set_activation(scope, id, enable) {
        warn!(%error, id, scope = scope.as_str(), "state: 激活状态写库失败（内存已生效）");
    }
    if let Err(error) = db.record_audit(
        actor,
        "set_activation",
        &format!("scope={} id={id} enabled={enable}", scope.as_str()),
    ) {
        warn!(%error, "state: 审计写入失败");
    }
    true
}

// ── 消息处理 ────────────────────────────────────────────────────

/// 检查用户是否是管理员
pub(crate) fn is_admin(user_id: u64) -> bool {
    let admin = config::get().admin_qq;
    admin == 0 || admin == user_id
}

#[cfg(test)]
mod tests {
    use super::maintenance::{MAINTENANCE_ACTIVE, MaintenanceGuard};
    use super::*;

    /// 后台线程改门禁、主循环线程读到的必须是同一份状态。
    ///
    /// 这是 F1.2 的回归测试：状态曾经放在 `thread_local`，于是 admin 线程
    /// 只改到自己的副本——"从网页开启/关闭一个对话"从未对消息处理生效。
    #[test]
    fn gate_changes_are_visible_across_threads() {
        const GROUP_ID: u64 = 990_001;

        let changed_on_admin_thread =
            std::thread::spawn(move || toggle_group_chat(db::Actor::Admin, GROUP_ID, true))
                .join()
                .expect("admin 线程不应 panic");

        assert!(changed_on_admin_thread, "首次开启应报告状态已改变");
        assert!(
            gate_read(|g| g.is_group_active(GROUP_ID)),
            "主循环线程必须看到后台线程写入的门禁状态"
        );
        assert!(get_active_groups().contains(&GROUP_ID));

        // 幂等：重复开启不再报告改变，且状态仍然一致
        assert!(!toggle_group_chat(db::Actor::Admin, GROUP_ID, true));
        assert!(toggle_group_chat(db::Actor::Admin, GROUP_ID, false));
        assert!(!gate_read(|g| g.is_group_active(GROUP_ID)));
        assert!(!toggle_group_chat(db::Actor::Admin, GROUP_ID, false));
    }

    /// 私聊开关同理，且不依赖批次缓冲（批次只属于主循环线程）
    #[test]
    fn private_toggle_is_visible_across_threads() {
        const USER_ID: u64 = 990_002;

        assert!(
            std::thread::spawn(move || toggle_private_chat(db::Actor::Admin, USER_ID, true))
                .join()
                .expect("admin 线程不应 panic")
        );
        assert!(gate_read(|g| g.is_private_active(USER_ID)));
        assert!(get_active_users().contains(&USER_ID));
        assert!(toggle_private_chat(db::Actor::Admin, USER_ID, false));
        assert!(!gate_read(|g| g.is_private_active(USER_ID)));
    }

    /// 维护线程即使 panic，单飞标志也必须释放。
    ///
    /// 否则周期维护会永久停摆：`MAINTENANCE_ACTIVE` 永远为真，后续每轮
    /// 都被当成"上一轮还没结束"跳过，而外部看不出任何异常。
    #[test]
    fn maintenance_flag_is_released_even_on_panic() {
        MAINTENANCE_ACTIVE.store(true, Ordering::Release);

        let outcome = std::panic::catch_unwind(|| {
            let _guard = MaintenanceGuard;
            panic!("模拟维护线程 panic");
        });

        assert!(outcome.is_err(), "这里应该捕获到 panic");
        assert!(
            !MAINTENANCE_ACTIVE.load(Ordering::Acquire),
            "标志未释放：周期维护将永久停止"
        );
    }

    /// 激活状态必须**落盘**：重启（从状态库重新载入）之后仍然有效。
    ///
    /// 这是 F2.4/F2.7 的回归测试：先前激活只存在于内存，`toggle_*` 连写库
    /// 都没有，于是"从后台开启一个对话"在重启后消失，而配置里的
    /// `auto_start_*` 会把它再打开一次——缺陷被这层巧合掩盖着。
    #[test]
    fn activation_survives_a_restart() {
        const GROUP_ID: u64 = 990_101;
        const USER_ID: u64 = 990_102;

        // 测试共用同一个 data 目录（进程内只有一份），状态库里可能残留
        // 上一次运行的数据，因此先把本用例自己的条目清干净再开始断言
        toggle_group_chat(db::Actor::Admin, GROUP_ID, false);
        toggle_private_chat(db::Actor::Admin, USER_ID, false);

        assert!(toggle_group_chat(db::Actor::Admin, GROUP_ID, true));
        assert!(toggle_private_chat(db::Actor::Admin, USER_ID, true));

        // 模拟重启：从状态库重新载入门禁快照
        let reloaded = state::GateState::load();
        assert!(reloaded.is_group_active(GROUP_ID), "群聊激活状态没有落盘");
        assert!(reloaded.is_private_active(USER_ID), "私聊激活状态没有落盘");

        // 关闭同样要落盘，否则"关掉的对话重启后又回来了"
        assert!(toggle_group_chat(db::Actor::Admin, GROUP_ID, false));
        assert!(
            !state::GateState::load().is_group_active(GROUP_ID),
            "关闭状态没有落盘"
        );

        // 收拾干净，避免影响其它用例
        toggle_private_chat(db::Actor::Admin, USER_ID, false);
    }

    /// 拉黑同样要落盘，且留下审计
    #[test]
    fn blocklist_is_persisted_and_audited() {
        const USER_ID: u64 = 990_103;

        // 同 activation 测试：先清掉可能残留的本用例条目
        set_blacklisted(db::Actor::Admin, USER_ID, false);

        set_blacklisted(db::Actor::Admin, USER_ID, true);
        assert!(state::GateState::load().is_blacklisted(USER_ID));

        let audit = db::db().recent_audit(50).expect("审计必须可读");
        assert!(
            audit.iter().any(|entry| entry.command == "blocklist_add"
                && entry.detail.contains(&USER_ID.to_string())),
            "拉黑必须留下审计记录"
        );

        set_blacklisted(db::Actor::Admin, USER_ID, false);
        assert!(!state::GateState::load().is_blacklisted(USER_ID));
    }
}