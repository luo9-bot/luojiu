//! 周期维护：定时该做的事，不留在 1ms 轮询循环里
//!
//! 从 `lib.rs` 拆出的作业层。`schedule_periodic_maintenance` 只做判定与投递
//! （原子读写 + `thread::spawn`），`run_periodic_maintenance` 在后台线程里做整文件
//! 读写与最多三次模型调用。两者分开是为了守住主循环的常数时间——
//! 调度器上任何一次阻塞都会把 1ms tick 变成"看运气"。
//!
//! 四个节拍器（主动消息、记忆审查、单飞标志、`MaintenanceGuard`）只服务于这里，
//! 因此随本模块一起搬出入口文件。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tracing::{debug, info};

use crate::ai;
use crate::anti_injection;
use crate::config;
use crate::emotion;
use crate::log_files;
use crate::memory;
use crate::schedule;
use crate::util;
use crate::working_memory;
use crate::social_battery;
use crate::voice;
use crate::{
    activity, gate_read, mind, personal_tasks, read_shared_state, reminder, sender,
    with_shared_state,
};

/// 上次主动消息检查时间
pub(crate) static LAST_PROACTIVE_CHECK: AtomicU64 = AtomicU64::new(0);
/// 上次记忆审查时间
pub(crate) static LAST_MEMORY_REVIEW: AtomicU64 = AtomicU64::new(0);

/// 提醒扫描节拍（秒）：与周期维护解耦
///
/// 提醒是"到点必须响"的委托，不该随 `proactive.check_interval` 被调大而迟到；
/// 固定 30 秒扫一次，重启后最多半分钟就能补发停运期间错过的提醒。
const REMINDER_TICK_SECS: u64 = 30;

/// 上次提醒扫描时间
static LAST_REMINDER_CHECK: AtomicU64 = AtomicU64::new(0);

/// 一次提醒扫描是否还在跑：同一时刻只允许一个扫描线程，
/// 否则两轮扫描会同时看到同一批到点行、各发一次。
static REMINDER_SCANNING: AtomicBool = AtomicBool::new(false);

/// 释放提醒扫描标志的 RAII 守卫（panic 时也能复位）
struct ReminderScanGuard;

impl Drop for ReminderScanGuard {
    fn drop(&mut self) {
        REMINDER_SCANNING.store(false, Ordering::Release);
    }
}

// ── 周期性检查 ──────────────────────────────────────────────────

/// 一次周期维护是否还在跑
///
/// 维护包含整文件读写与模型调用，可能比周期本身还长。没有这个开关时，
/// 下一轮 tick 会在上一轮还没结束时再起一个线程，负载翻倍叠加。
pub(crate) static MAINTENANCE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 释放单飞标志的 RAII 守卫
///
/// 用 `Drop` 而不是在调用点末尾复位：维护线程一旦 panic，末尾那行永远不会
/// 执行，标志会永久为真——周期维护从此静默停摆，而这件事没有任何外部症状。
pub(crate) struct MaintenanceGuard;

impl Drop for MaintenanceGuard {
    fn drop(&mut self) {
        MAINTENANCE_ACTIVE.store(false, Ordering::Release);
    }
}

/// 周期维护的调度器：**只做判定与投递，不做事**
///
/// 1ms 轮询循环是全进程唯一的驱动器，它的循环体必须是常数时间的
/// （见 `.docs/counter-world-design.md` §1）。而周期维护里有整文件读写
/// （emotion.json 每用户、social 每群、working_memory 全群共用一份）和
/// 最多 3 次同步模型调用（日/周/月计划生成），任何一项都不能留在循环体上。
pub(crate) fn schedule_periodic_maintenance() {
    let now = util::now_secs();
    let last = LAST_PROACTIVE_CHECK.load(Ordering::Relaxed);
    let interval = config::get().proactive.check_interval;
    if now.saturating_sub(last) < interval {
        return;
    }
    LAST_PROACTIVE_CHECK.store(now, Ordering::Relaxed);

    // 上一轮还没跑完就跳过本轮：宁可少一次维护，也不叠加负载
    if MAINTENANCE_ACTIVE.swap(true, Ordering::AcqRel) {
        debug!("periodic: 上一轮维护尚未结束，跳过本轮");
        return;
    }
    crate::logging::spawn(|| {
        let _guard = MaintenanceGuard;
        run_periodic_maintenance();
    });
}

/// 提醒的独立节拍：只判定与投递，扫描本身在后台线程
///
/// 从周期维护里拆出来的理由：提醒的截止时间是用户给的确定时刻，
/// 而周期维护的间隔是可配置的（默认 60s，调大后提醒会跟着迟到）。
/// 这条路径必须自己有一个稳定的节拍，重启后也靠它补发停运期间错过的提醒。
pub(crate) fn schedule_reminder_tick() {
    let now = util::now_secs();
    if now.saturating_sub(LAST_REMINDER_CHECK.load(Ordering::Relaxed)) < REMINDER_TICK_SECS {
        return;
    }
    LAST_REMINDER_CHECK.store(now, Ordering::Relaxed);
    if REMINDER_SCANNING.swap(true, Ordering::AcqRel) {
        debug!("reminder: 上一轮扫描尚未结束，跳过本轮");
        return;
    }
    crate::logging::spawn(|| {
        let _guard = ReminderScanGuard;
        reminder::fire_due();
    });
}

/// 周期维护的实际内容，运行在后台线程上
fn run_periodic_maintenance() {
    let now = util::now_secs();
    debug!("periodic: starting check cycle");

    // 真实世界网络巡视在独立受管线程中执行，不阻塞主循环和本轮维护。
    crate::logging::spawn(crate::world::tick);

    // 社交电量更新
    if config::get().humanity.social_battery_enabled {
        let mut battery = social_battery::load();
        social_battery::update(&mut battery);
        social_battery::save(&battery);
    }

    // 社会世界模型周期维护：注意力全表衰减 + 线程生命周期 + 落盘
    let active_groups: Vec<u64> = gate_read(|g| g.active_groups().collect());
    for group_id in active_groups {
        mind::social::tick(group_id);
    }

    // 回神：兑现她自己留下的想起 + 睡前整理（后台线程）
    crate::logging::spawn(|| {
        for (plan, product) in mind::wake_tick() {
            match product {
                mind::wake::WakeProduct::Idle(turn) => {
                    let cfg = config::get();
                    let filter_on = cfg.conversation.filter_shell_level != "off";
                    for thought in &turn.inner {
                        if !filter_on || anti_injection::check_inner_output(thought).passed {
                            mind::push_inner(thought.clone());
                        } else {
                            mind::security::log_event(0, "inner_dialog", "rejected", thought);
                        }
                    }
                    if let voice::WakeAction::Speak { text, reply_to } = &turn.action {
                        let payload = match reply_to {
                            Some(mid) => format!("[CQ:reply,id={mid}]{text}"),
                            None => text.clone(),
                        };
                        match (plan.target_group, plan.target_user) {
                            (Some(gid), _) => {
                                sender::safe_send_quiet(gid, 0, &payload);
                                mind::push_acted(text.clone());
                            }
                            (_, Some(uid)) => {
                                sender::safe_send_quiet(0, uid, &payload);
                                mind::push_acted(text.clone());
                            }
                            _ => debug!("wake: 回神想说但无目标，只留在心里"),
                        }
                    }
                    if let Some((in_secs, reason)) = turn.wake {
                        // 与内心/日记同级滤壳：这条 reason 会落盘并反复回灌 prompt
                        if !anti_injection::check_memory_entry(&reason).passed {
                            mind::security::log_event(0, "wake_plan", "rejected", &reason);
                        } else {
                            let due_at = util::now_secs() + in_secs.max(60);
                            let mut follow = mind::WakePlan::new(plan.kind, due_at, reason);
                            follow.target_group = plan.target_group;
                            follow.target_user = plan.target_user;
                            mind::add_wake_plan(follow);
                        }
                    }
                }
                mind::wake::WakeProduct::Digest(outcome) => {
                    let cfg = config::get();
                    let filter_on = cfg.conversation.filter_shell_level != "off";
                    let shell_check = |content: &str, gate: &str| {
                        !filter_on || anti_injection::check_memory_entry(content).passed || {
                            mind::security::log_event(0, gate, "rejected", content);
                            false
                        }
                    };
                    // 内心活动入流（内对话滤壳）
                    for thought in &outcome.inner {
                        if shell_check(thought, "inner_dialog") {
                            mind::push_inner(thought.clone());
                        }
                    }
                    // 日记落库（沉淀滤壳）
                    let date = util::ts_to_date_str(util::now_secs());
                    let entries: Vec<mind::diary::DiaryEntry> = outcome
                        .diary
                        .iter()
                        .filter(|d| shell_check(&d.content, "consolidation"))
                        .map(|d| mind::diary::DiaryEntry {
                            id: String::new(),
                            date: date.clone(),
                            content: d.content.clone(),
                            feeling: d.feeling.clone(),
                            about: d.about,
                        })
                        .collect();
                    mind::diary::add(entries);
                    // 自我认识（她亲笔；沉淀滤壳 + 证据自动引用今日日记）
                    for belief in &outcome.beliefs {
                        if shell_check(belief, "persona") {
                            mind::self_model::add_belief(mind::self_model::Belief {
                                belief: belief.clone(),
                                since: util::now_secs(),
                                evidence: Some(format!("diary:{date}")),
                            });
                        }
                    }
                    // 档案修订（她亲笔，只带新内容；逐字段过沉淀滤壳）
                    for upd in &outcome.persons {
                        let mut file = mind::persons::get(upd.user_id);
                        let apply = |slot: &mut String, value: &Option<String>| {
                            if let Some(v) = value
                                && shell_check(v, "consolidation")
                            {
                                *slot = v.clone();
                            }
                        };
                        apply(&mut file.impression, &upd.impression);
                        apply(&mut file.my_feeling, &upd.my_feeling);
                        apply(&mut file.mode, &upd.mode);
                        apply(&mut file.address, &upd.address);
                        if let Some(v) = &upd.want_to_say_add
                            && shell_check(v, "consolidation")
                        {
                            file.want_to_say.push(v.clone());
                        }
                        file.updated_at = util::now_secs();
                        mind::persons::save(upd.user_id, &file);
                    }
                    // 心事 → 意图堆（滤壳）
                    for loop_ in &outcome.loops {
                        if !shell_check(&loop_.content, "consolidation") {
                            continue;
                        }
                        let due_at =
                            util::now_secs() + loop_.in_secs.unwrap_or(24 * 3600).max(3600);
                        let mut p =
                            mind::WakePlan::new(mind::WakeKind::Idle, due_at, &loop_.content);
                        if let Some(uid) = loop_.about_user {
                            p = p.with_about(uid);
                        }
                        mind::add_wake_plan(p);
                    }
                    // 愿望：新目标 / 新念头 / 目标推进（滤壳；都是她自己的事，不关联用户）
                    if cfg.humanity.wish_enabled {
                        for goal in &outcome.goal_drafts {
                            if !shell_check(&goal.text, "consolidation") {
                                continue;
                            }
                            let deadline = goal
                                .deadline_in_secs
                                .map(|s| util::now_secs() + s.max(3600));
                            mind::wish::add_goal(
                                &goal.text,
                                goal.parent_id,
                                goal.priority.unwrap_or(5),
                                deadline,
                                mind::wish::WishSource::Reflection,
                            );
                        }
                        for idea in &outcome.idea_drafts {
                            if !shell_check(&idea.text, "consolidation") {
                                continue;
                            }
                            mind::wish::add_idea(
                                &idea.text,
                                idea.excitement.unwrap_or(5),
                                mind::wish::WishSource::Reflection,
                            );
                        }
                        for upd in &outcome.wish_updates {
                            if let Some(achieved) = upd.achieved {
                                mind::wish::close_goal(upd.goal_id, achieved);
                            } else if let Some(progress) = upd.progress {
                                mind::wish::set_goal_progress(upd.goal_id, progress);
                            }
                        }
                    }
                    // 给明天的她的小结（滤壳）
                    if let Some(summary) = &outcome.compress
                        && shell_check(summary, "consolidation")
                    {
                        mind::push_digested(summary.clone());
                    }
                }
            }
        }
    });

    // 推进到期事项：等待超时不会被虚构为完成，只转为需要决定下一步。
    personal_tasks::review_due_tasks();

    // 愿望期限：到期目标的期限变成她自己的"想起"（意图堆）
    if config::get().humanity.wish_enabled {
        mind::wish::sync_due_to_wake(now);
    }

    // 信息觅食：未读计数周期落盘（记账本身纯内存零 IO）
    if config::get().humanity.foraging_enabled {
        mind::foraging::flush();
    }

    // 情绪衰减（一次载入、一次落盘）。
    //
    // 主动消息不再由规则触发器驱动：她主动不主动，由她自己的想起（意图堆）决定。
    // 这里刻意收集成一批再推进：`emotion.json` 是"每用户一个条目"的单一文件，
    // 逐用户调用会让每次维护产生 3N 次文件操作（N = 已知用户数）。
    let known_users: Vec<u64> = {
        let mut users: Vec<u64> = gate_read(|g| g.active_users().collect());
        read_shared_state(|s| {
            for (&(gid, uid), ctx) in &s.contexts {
                if gid > 0 && uid == config::get().self_qq {
                    continue;
                }
                if !ctx.history.is_empty() && !users.contains(&uid) {
                    users.push(uid);
                }
            }
        });
        users
    };
    emotion::decay_many(&known_users);

    // 定期记忆审查 (每小时一次，移到后台线程避免阻塞主循环)
    let last_review = LAST_MEMORY_REVIEW.load(Ordering::Relaxed);
    if now.saturating_sub(last_review) >= 3600 {
        LAST_MEMORY_REVIEW.store(now, Ordering::Relaxed);
        crate::logging::spawn(|| {
            memory::ai_review_all();
        });

        // Turn 契约的影子观测：每小时把最近 24 小时的分布写进日志，
        // 并裁掉 7 天前的记录。这是"严格 Turn 会失败多少"的可见出口，
        // 没有它这份观测就只是躺在库里没人看。
        let report = ai::shadow::report(24 * 3600);
        if report.rounds > 0 {
            info!(summary = %report.summary_line(), "turn_shadow: 24h 观测");
        }
        ai::shadow::prune(7 * 24 * 3600);
    }

    // 每日遗忘扫描
    memory::unpredictability::run_forgetting_scan();

    // 工作记忆清理 (每次周期检查都执行，轻量级)
    let expire_hours = config::get().memory.working_memory_expire_hours;
    working_memory::cleanup(expire_hours * 3600);

    // 滚动日志保留：每天扫描一次，删掉超过 `log.retention_days` 没再写入的文件
    log_files::run();

    // SharedState 清理不活跃条目（释放内存）
    {
        let inactive_groups: std::collections::HashSet<u64> =
            gate_read(|g| g.active_groups().collect());
        with_shared_state(|s| s.cleanup_inactive(&inactive_groups));
    }

    // 刷新挂起的 embedding 批量写入
    memory::flush_pending_embeddings();

    // 检查活动进度（完成的活动会记录，供生命事件路径触发）
    activity::check_activity_progress();

    // 计划：跨周期就开一份新的，需要时让 AI 生成内容
    //
    // 三个阶段各自独立判断，因为周期长度不同（日/周/月）。生成完的条目
    // 由 schedule 统一存储，她随后会以带编号的清单形式看到它们，
    // 并且自己用 finish_plan 勾选——不再有任何文本匹配式的"完成检测"。
    if schedule::ensure_plan(schedule::Timeframe::Day) {
        do_daily_plan_generation();
    }
    if schedule::ensure_plan(schedule::Timeframe::Week) {
        do_weekly_plan_generation();
    }
    if schedule::ensure_plan(schedule::Timeframe::Month) {
        do_monthly_plan_generation();
    }
}

/// 计划生成的三条路径共用：调 AI、取条目数组
///
/// 三种计划用的工具 schema 形状不同（`tasks`/`goals`，字符串或带字段的对象），
/// 但"调一次模型、拿到条目数组"这一步是一样的，集中在这里。
fn generate_plan_entries(
    context: &str,
    instruction: &str,
    tool: ai::Tool,
    timeframe: schedule::Timeframe,
) -> Vec<schedule::GeneratedItem> {
    let parsed = match ai::analyze_with_tools(ai::ModelTier::Main, context, instruction, &[tool]) {
        Ok(parsed) => parsed,
        Err(e) => {
            debug!(error = %e, timeframe = timeframe.label(), "schedule: 计划生成失败");
            return Vec::new();
        }
    };

    // 兼容三种形状：字符串数组、带 content 的对象数组、单层对象
    let array = ["tasks", "goals"]
        .iter()
        .find_map(|key| parsed.get(*key).and_then(|v| v.as_array()).cloned())
        .unwrap_or_default();

    let items: Vec<schedule::GeneratedItem> = array
        .iter()
        .filter_map(|entry| {
            if let Some(text) = entry.as_str() {
                return Some(schedule::GeneratedItem {
                    content: text.to_string(),
                    target_day: None,
                });
            }
            let content = entry.get("content")?.as_str()?.to_string();
            Some(schedule::GeneratedItem {
                content,
                target_day: entry
                    .get("target_day")
                    .and_then(|d| d.as_str())
                    .map(str::to_string),
            })
        })
        .collect();

    if items.is_empty() {
        debug!(
            timeframe = timeframe.label(),
            "schedule: 生成结果为空，保持空计划"
        );
    }
    items
}

/// 生成每日计划：`{"tasks": ["…"]}`
fn do_daily_plan_generation() {
    let user_prompt = config::prompt();
    if user_prompt.is_empty() {
        return;
    }
    let context = format!(
        "{}\n\n{}",
        user_prompt,
        crate::prompt::PromptManager::get().raw("daily_plan")
    );
    let items = generate_plan_entries(
        &context,
        "根据你的人设，为自己制定今天的计划。",
        ai::daily_plan_tool(),
        schedule::Timeframe::Day,
    );
    schedule::replace_items(schedule::Timeframe::Day, items);
}

/// 生成周计划：`{"goals": [{"content", "target_day"}]}`
fn do_weekly_plan_generation() {
    let user_prompt = config::prompt();
    if user_prompt.is_empty() {
        return;
    }
    let context = format!(
        "{}\n\n{}",
        user_prompt,
        crate::prompt::PromptManager::get().raw("weekly_plan")
    );
    let items = generate_plan_entries(
        &context,
        "制定本周计划",
        ai::weekly_plan_tool(),
        schedule::Timeframe::Week,
    );
    schedule::replace_items(schedule::Timeframe::Week, items);
}

/// 生成月计划：`{"goals": ["…"]}`
fn do_monthly_plan_generation() {
    let user_prompt = config::prompt();
    if user_prompt.is_empty() {
        return;
    }
    let context = format!(
        "{}\n\n{}",
        user_prompt,
        crate::prompt::PromptManager::get().raw("monthly_plan")
    );
    let items = generate_plan_entries(
        &context,
        "制定本月计划",
        ai::monthly_plan_tool(),
        schedule::Timeframe::Month,
    );
    schedule::replace_items(schedule::Timeframe::Month, items);
}
