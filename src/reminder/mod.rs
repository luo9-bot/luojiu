//! 提醒我：用户委托的一次性到点提醒
//!
//! 与 `mind/wake`（她自己留下的想起）是两件事：想起说不说是她自己的事，
//! 提醒是**用户的委托**——到点必须送达，因此不经过 LLM、不进意识流、不进记忆。
//! 也不与 `personal_tasks`（她答应过的事）混用：那是她的承诺台账，
//! 这里是用户写下的、有确切时刻的委托；两者的投递时机与责任人不同。
//!
//! 两条入口，同一个落库与投递路径：
//! - 命令 `提醒我:<时间> <内容>`：语法确定，不经过模型；
//! - 她说「提醒我九点吃药」：模型调 `set_reminder` 工具，把话理解成绝对时刻，
//!   再由 [`cron`] 换算成七段 cron（模型不直接写 cron，换算交给确定性代码）。
//!
//! 分工：
//! - 落库在消息路径上（与 `开启对话` 同级）；
//! - 到点扫描在 `maintenance` 的后台线程里，误差 ≤ 检查间隔（默认 60s）；
//! - 投递走 `sender::safe_send_quiet`（自己开线程发送）。
//!
//! 行尾：LF。

pub(crate) mod cron;

use tracing::{debug, info, warn};

use crate::db::{self, Scope};
use crate::util;

/// 命令前缀：半角与全角冒号都认，手机输入法两种都会打出来
const CREATE_PREFIXES: [&str; 2] = ["提醒我:", "提醒我："];

/// `我的提醒` 一次最多列几条：提醒不是清单，列一屏足够
const LIST_LIMIT: usize = 10;

/// 管理员 `提醒列表` 一次最多列几条（全局，跨会话）
const ADMIN_LIST_LIMIT: usize = 20;

/// 管理台台账一次最多返回几条（未到点 + 最近投递各一份）
const SNAPSHOT_LIMIT: usize = 100;

/// 相对时间最远一年：再远的"提醒"更像日程，属于 `schedule/`
const MAX_RELATIVE_SECS: u64 = 366 * 86_400;

const USAGE: &str = "用法：提醒我:<时间> <内容>\n\
时间可以写：+30m / +2h / 21:30 / 12-25 09:00 / 2026-12-31 23:59\n\
例：提醒我:+30m 喝水";

/// 命令入口；不是提醒命令时返回 `None`，让消息继续走原有路径
pub(crate) fn handle_command(
    scope: Scope,
    target: u64,
    user_id: u64,
    msg: &str,
) -> Option<String> {
    // 关掉就是没有这个命令：让"提醒我…"回到普通对话，而不是回一句功能说明
    if !crate::config::get().reminder.enabled {
        return None;
    }
    let trimmed = msg.trim();
    match trimmed {
        "我的提醒" => Some(list(scope, target)),
        "取消提醒" => Some(clear(scope, target)),
        _ => {
            let body = CREATE_PREFIXES
                .iter()
                .find_map(|prefix| trimmed.strip_prefix(prefix))?;
            Some(create(scope, target, user_id, body.trim()))
        }
    }
}

/// `提醒我:<时间> <内容>`
fn create(scope: Scope, target: u64, user_id: u64, body: &str) -> String {
    let mut parts = body.splitn(2, char::is_whitespace);
    let when = parts.next().unwrap_or_default();
    let what = parts.next().unwrap_or_default().trim();
    if when.is_empty() || what.is_empty() {
        return USAGE.to_string();
    }

    let now = util::now_secs();
    let due_at = match parse_due(when, now) {
        Ok(due) => due,
        Err(reason) => return reason,
    };
    let repeat_cron = cron::one_off(due_at);
    push(scope, target, user_id, what, due_at, &repeat_cron).unwrap_or_else(|reason| reason)
}

/// 模型工具入口：把「明天早上九点」这类话落成 cron 与首次触发时刻
///
/// 模型只负责理解语义（哪一天、几点、要不要重复），cron 由 [`cron::build`]
/// 生成：让模型直接写 cron 才是真正的错误来源（星期、闰日、七段顺序）。
pub(crate) fn schedule(
    scope: Scope,
    target: u64,
    user_id: u64,
    content: &str,
    when: cron::When,
    repeat: cron::Repeat,
) -> Result<String, String> {
    if !crate::config::get().reminder.enabled {
        return Err("提醒功能没开。".to_string());
    }
    let content = content.trim();
    if content.is_empty() {
        return Err("set_reminder 需要 content（到点要说的那句话）。".to_string());
    }
    let repeat_cron = cron::build(when, repeat)?;
    let due_at = when.due_at();
    push(scope, target, user_id, content, due_at, &repeat_cron)
}

/// 两条提醒之间是否太近（纯函数，便于单测）
///
/// 提醒是"到点说一句话"，不是消息流：同一会话里两条提醒挨得太近，
/// 等于把她变成定时播报器。「每秒/每毫秒提醒我」这类请求最终会落成
/// 一堆相隔一秒的提醒，正是在这里被挡住。
fn too_close(pending: &[u64], due_at: u64, gap_secs: u64) -> Option<u64> {
    pending
        .iter()
        .copied()
        .find(|&at| at.abs_diff(due_at) < gap_secs)
}

/// 两条入口共同的落库路径：内容、频率、名额，全部过了才写
fn push(
    scope: Scope,
    target: u64,
    user_id: u64,
    content: &str,
    due_at: u64,
    repeat_cron: &str,
) -> Result<String, String> {
    let cfg = &crate::config::get().reminder;
    let now = util::now_secs();
    let content = content.trim();

    // 1) 内容：长度与滤壳。提醒会被原样存下来、之后原样说出，
    //    因此与 plan_next / 内心独白同级处理，不通过就不入库。
    let max_chars = cfg.max_chars.max(1);
    if content.chars().count() > max_chars {
        return Err(format!("提醒内容太长了（上限 {max_chars} 字），说短一点。"));
    }
    if !crate::anti_injection::check_memory_entry(content).passed {
        crate::mind::security::log_event(0, "reminder", "rejected", content);
        return Err("这句话我没法原样存下来，换个说法吧。".to_string());
    }

    // 2) 提前量：「现在就提醒我」「每秒提醒我一次」都在这一步被拒
    let lead = cfg.min_lead_minutes.saturating_mul(60);
    if due_at < now.saturating_add(lead) {
        return Err(format!(
            "太近了：提醒至少要提前 {} 分钟；太频繁的提醒我不记。",
            cfg.min_lead_minutes.max(1)
        ));
    }

    // 3) 名额与间隔：同一个会话不许把提醒刷成消息流
    let pending = match db::db().pending_reminders(scope, target) {
        Ok(rows) => rows,
        Err(error) => {
            warn!(%error, "reminder: 读取未到点提醒失败");
            return Err("提醒列表读不出来，稍后再试一次。".to_string());
        }
    };
    let limit = cfg.max_pending.max(1);
    if pending.len() >= limit {
        return Err(format!(
            "这个会话已经攒了 {} 条提醒了，先用「取消提醒」清掉一些吧。",
            pending.len()
        ));
    }
    let gap = cfg.min_gap_minutes.saturating_mul(60);
    let due_list: Vec<u64> = pending.iter().map(|row| row.due_at).collect();
    if let Some(conflict) = too_close(&due_list, due_at, gap) {
        return Err(format!(
            "离「{}」那条太近了：同一个会话的提醒至少隔 {} 分钟。",
            describe(conflict),
            cfg.min_gap_minutes.max(1)
        ));
    }

    // 4) 日上限：慢慢刷也不行（跨零点按东八区）
    let day_start = util::cst_time_on_day(util::day_index_cst(now), 0, 0);
    match db::db().reminders_created_since(scope, target, day_start) {
        Ok(count) if count >= cfg.daily_limit as usize => {
            return Err(format!(
                "今天这个会话已经记了 {count} 条提醒了，明天再来吧。"
            ));
        }
        Ok(_) => {}
        Err(error) => warn!(%error, "reminder: 读取今日条数失败"),
    }

    match db::db().add_reminder(scope, target, user_id, content, due_at, repeat_cron) {
        Ok(id) => {
            info!(id, group = scope == Scope::Group, target, "reminder: 已记下");
            let repeat = cron::repeat_of(repeat_cron);
            let suffix = if repeat == cron::Repeat::None {
                String::new()
            } else {
                format!("（{}）", repeat.label())
            };
            Ok(format!("好，{}提醒你：{content}{suffix}", describe(due_at)))
        }
        Err(error) => {
            warn!(%error, "reminder: 写入失败");
            Err("记下来的时候出了点问题，稍后再试一次。".to_string())
        }
    }
}

/// `我的提醒`
fn list(scope: Scope, target: u64) -> String {
    let rows = match db::db().pending_reminders(scope, target) {
        Ok(rows) => rows,
        Err(error) => {
            warn!(%error, "reminder: 列表读取失败");
            return "提醒列表读不出来，稍后再试一次。".to_string();
        }
    };
    if rows.is_empty() {
        return "这个会话还没有提醒。".to_string();
    }
    let mut lines = vec![format!("这个会话有 {} 条提醒：", rows.len())];
    for (index, row) in rows.iter().take(LIST_LIMIT).enumerate() {
        lines.push(format!(
            "{}. {}  {}{}",
            index + 1,
            describe(row.due_at),
            row.content,
            repeat_tag(&row.repeat_cron)
        ));
    }
    if rows.len() > LIST_LIMIT {
        lines.push(format!("……还有 {} 条", rows.len() - LIST_LIMIT));
    }
    lines.join("\n")
}

/// `取消提醒`：取消本会话全部未到点的提醒
///
/// 不做按序号取消：序号会随插入与投递漂移，在群里容易取消错人的事。
/// 要精确取消时走管理台台账（有稳定 id）。
fn clear(scope: Scope, target: u64) -> String {
    match db::db().clear_reminders(scope, target) {
        Ok(0) => "这个会话没有可取消的提醒。".to_string(),
        Ok(count) => format!("已取消 {} 条提醒。", count),
        Err(error) => {
            warn!(%error, "reminder: 取消失败");
            "取消的时候出了点问题，稍后再试一次。".to_string()
        }
    }
}

/// 回复里的「（每天）」后缀；一次性不加
fn repeat_tag(expr: &str) -> String {
    let repeat = cron::repeat_of(expr);
    if repeat == cron::Repeat::None {
        String::new()
    } else {
        format!("（{}）", repeat.label())
    }
}

// ── 管理面：管理员命令与 WebUI 共用 ─────────────────────────────

/// 管理员命令 `提醒列表`：所有会话未到点的提醒（带稳定 id，便于精确删除）
pub(crate) fn admin_list() -> String {
    let rows = match db::db().all_pending_reminders(ADMIN_LIST_LIMIT) {
        Ok(rows) => rows,
        Err(error) => {
            warn!(%error, "reminder: 管理台读取失败");
            return "提醒列表读不出来，稍后再试一次。".to_string();
        }
    };
    if rows.is_empty() {
        return "现在没有任何待发的提醒。".to_string();
    }
    let mut lines = vec![format!("待发提醒 {} 条：", rows.len())];
    for row in &rows {
        lines.push(format!(
            "#{} [{} {}] {}  {}{}",
            row.id,
            if row.scope == "group" { "群" } else { "私聊" },
            row.target,
            describe(row.due_at),
            row.content,
            repeat_tag(&row.repeat_cron)
        ));
    }
    lines.push("删除一条：删除提醒:<编号>".to_string());
    lines.join("\n")
}

/// 管理员命令 `删除提醒:<编号>`
pub(crate) fn admin_cancel(arg: &str) -> String {
    let Ok(id) = arg.trim().parse::<i64>() else {
        return "用法：删除提醒:<编号>（编号在「提醒列表」里）".to_string();
    };
    match cancel_by_id(id) {
        Ok(true) => format!("已删除提醒 #{id}"),
        Ok(false) => format!("没有待发的提醒 #{id}"),
        Err(reason) => reason,
    }
}

/// 管理面：按 id 删一条未到点的提醒（命令与 WebUI 共用）
pub(crate) fn cancel_by_id(id: i64) -> Result<bool, String> {
    match db::db().cancel_reminder(id) {
        Ok(true) => {
            info!(id, "reminder: 管理员删除");
            Ok(true)
        }
        Ok(false) => Ok(false),
        Err(error) => {
            warn!(%error, id, "reminder: 删除失败");
            Err("删除失败了，稍后再试。".to_string())
        }
    }
}

/// 管理台「清空未到点」：返回取消条数
pub(crate) fn admin_clear() -> usize {
    match db::db().cancel_all_pending() {
        Ok(count) => {
            info!(count, "reminder: 管理台清空");
            count
        }
        Err(error) => {
            warn!(%error, "reminder: 清空失败");
            0
        }
    }
}

/// 维护线程调用：把到点的提醒发出去
///
/// 会话已关闭（`停!`）时不投递：提醒是给用户的，但用户明确关掉对话后
/// 再突然发消息，会盖过那次"停"的意图。跳过也标记完成，避免反复重试。
pub(crate) fn fire_due() {
    let now = util::now_secs();
    let due = match db::db().due_reminders(now) {
        Ok(rows) => rows,
        Err(error) => {
            warn!(%error, "reminder: 到点扫描失败");
            return;
        }
    };
    for row in due {
        let group = row.scope == "group";
        let active = if group {
            crate::gate_read(|gate| gate.is_group_active(row.target))
        } else {
            crate::gate_read(|gate| gate.is_private_active(row.target))
        };
        if active {
            let text = format!("提醒你一下：{}", row.content);
            let (group_id, user_id) = if group { (row.target, 0) } else { (0, row.target) };
            crate::sender::safe_send_quiet(group_id, user_id, &text);
            info!(id = row.id, group, target = row.target, "reminder: 已投递");
        } else {
            debug!(id = row.id, group, target = row.target, "reminder: 会话已关闭，跳过投递");
        }
        // 重复的排下一次；一次性的（cron 为空或是钉死日期的那一档）就此结束。
        // 会话关着也照常推进排期：这次不打扰，不代表以后都不提醒。
        let next = if row.repeat_cron.is_empty() {
            None
        } else {
            match cron::next_after(&row.repeat_cron, now) {
                Ok(next) => next,
                Err(error) => {
                    warn!(%error, id = row.id, "reminder: cron 无法求值，按一次性处理");
                    None
                }
            }
        };
        match next {
            Some(at) => {
                if let Err(error) = db::db().reschedule_reminder(row.id, at) {
                    warn!(%error, id = row.id, "reminder: 下一次排期失败");
                }
            }
            None => {
                if let Err(error) = db::db().finish_reminder(row.id, now) {
                    warn!(%error, id = row.id, "reminder: 标记失败，下一轮会重试");
                }
            }
        }
    }
}

/// 管理台台账：未到点 + 最近投递过的（只读）
pub(crate) fn snapshot() -> serde_json::Value {
    let pending = db::db()
        .all_pending_reminders(SNAPSHOT_LIMIT)
        .unwrap_or_default();
    let recent = db::db()
        .recent_fired_reminders(SNAPSHOT_LIMIT)
        .unwrap_or_default();
    let view = |row: &db::ReminderRow| {
        serde_json::json!({
            "id": row.id,
            "scope": row.scope,
            "target": row.target,
            "created_by": row.created_by,
            "content": row.content,
            "due_at": row.due_at,
            "repeat_cron": row.repeat_cron,
            "repeat": cron::repeat_of(&row.repeat_cron).label(),
            "created_at": row.created_at,
            "fired_at": row.fired_at,
        })
    };
    serde_json::json!({
        "pending": pending.iter().map(view).collect::<Vec<_>>(),
        "recent": recent.iter().map(view).collect::<Vec<_>>(),
        "counts": { "pending": pending.len() },
    })
}

// ── 时间解析（纯函数） ──────────────────────────────────────────

/// 把用户写的时间解析成 unix 时间戳
///
/// 支持的写法见 `USAGE`。全部按东八区解释，换算只经过 `util::time`
/// 的边界函数——这里不出现任何 `8 * 3600` 之类的偏移。
fn parse_due(raw: &str, now: u64) -> Result<u64, String> {
    let text = raw.trim();
    if let Some(rest) = text.strip_prefix('+') {
        return parse_relative(rest, now);
    }

    let parts: Vec<&str> = text.split_whitespace().collect();
    let (date_part, time_part) = match parts.as_slice() {
        [single] if single.contains(':') => (None, Some(*single)),
        [single] => (Some(*single), None),
        [date, time] => (Some(*date), Some(*time)),
        _ => return Err(USAGE.to_string()),
    };
    let (hour, minute) = match time_part {
        Some(time) => parse_hh_mm(time)?,
        None => (9, 0),
    };

    let today = util::day_index_cst(now);
    let Some(date) = date_part else {
        let at = util::cst_time_on_day(today, hour, minute);
        return Ok(if at > now { at } else { at + 86_400 });
    };

    let (day_index, roll_to_next_year) = parse_date(date, now)?;
    let mut due = util::cst_time_on_day(day_index, hour, minute);
    if let Some((year, month, day)) = roll_to_next_year
        && due <= now
    {
        due = util::cst_time_on_day(util::ymd_to_day_index(year + 1, month, day), hour, minute);
    }
    Ok(due)
}

/// `+30m` / `+2h` / `+3d`
fn parse_relative(rest: &str, now: u64) -> Result<u64, String> {
    let mut chars = rest.chars();
    let unit = chars.next_back().ok_or_else(|| USAGE.to_string())?;
    let value: u64 = chars
        .as_str()
        .parse()
        .map_err(|_| USAGE.to_string())?;
    if value == 0 {
        return Err(USAGE.to_string());
    }
    let secs = match unit {
        'm' | 'M' => value.checked_mul(60),
        'h' | 'H' => value.checked_mul(3_600),
        'd' | 'D' => value.checked_mul(86_400),
        _ => None,
    }
    .ok_or_else(|| USAGE.to_string())?;
    if secs > MAX_RELATIVE_SECS {
        return Err("一年以内的提醒吧，太远的交给日程更合适。".to_string());
    }
    Ok(now + secs)
}

/// `12-25` 或 `2026-12-25`；返回日序号与"是否需要在过了之后顺延到明年"
fn parse_date(date: &str, now: u64) -> Result<(u64, Option<(u64, u32, u32)>), String> {
    let fields: Vec<&str> = date.split('-').collect();
    let month_day_only = matches!(fields.as_slice(), [_, _]);
    let (year, month, day) = match fields.as_slice() {
        [month, day] => {
            let (year, _, _) = util::ts_to_ymd_cst(now);
            (year, parse_num(month)?, parse_num(day)?)
        }
        [year, month, day] => (parse_num(year)?, parse_num(month)?, parse_num(day)?),
        _ => return Err(USAGE.to_string()),
    };
    if !(1..=12).contains(&month) {
        return Err("月份要在 1 到 12 之间。".to_string());
    }
    if day < 1 || day > days_in_month(year, month as u32) {
        return Err("这个日期不存在，检查一下月份和日子。".to_string());
    }
    let month = month as u32;
    let day = day as u32;
    let index = util::ymd_to_day_index(year, month, day);
    // 只写月日时，"今年已经过去"就顺延到明年；跨年判断放在调用方做，
    // 因为还要把时刻算进去（今天 23:00 在上午写，仍算今天）
    let roll = month_day_only.then_some((year, month, day));
    Ok((index, roll))
}

fn parse_num(text: &str) -> Result<u64, String> {
    text.parse().map_err(|_| USAGE.to_string())
}

fn parse_hh_mm(text: &str) -> Result<(u32, u32), String> {
    let (hour, minute) = text.split_once(':').ok_or_else(|| USAGE.to_string())?;
    let hour: u32 = hour.parse().map_err(|_| USAGE.to_string())?;
    let minute: u32 = minute.parse().map_err(|_| USAGE.to_string())?;
    if hour > 23 || minute > 59 {
        return Err("时刻要写成 0:00 到 23:59 之间。".to_string());
    }
    Ok((hour, minute))
}

fn days_in_month(year: u64, month: u32) -> u64 {
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if util::is_leap_year(year) {
                29
            } else {
                28
            }
        }
    };
    days
}

/// 回复里给人看的时刻：`YYYY-MM-DD HH:MM`（东八区）
fn describe(due: u64) -> String {
    format!("{} {}", util::ts_to_date_str(due), util::hh_mm(due))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-01-01 00:00:00 UTC+8
    const NEW_YEAR_2026: u64 = 1_767_196_800;

    #[test]
    fn relative_units_are_converted() {
        assert_eq!(parse_due("+30m", NEW_YEAR_2026), Ok(NEW_YEAR_2026 + 1_800));
        assert_eq!(parse_due("+2h", NEW_YEAR_2026), Ok(NEW_YEAR_2026 + 7_200));
        assert_eq!(parse_due("+3d", NEW_YEAR_2026), Ok(NEW_YEAR_2026 + 259_200));
    }

    #[test]
    fn clock_time_rolls_to_tomorrow_when_passed() {
        // 00:00 写 09:00 是今天；00:00 写 00:00 已过，顺延到明天
        assert_eq!(
            parse_due("09:00", NEW_YEAR_2026),
            Ok(NEW_YEAR_2026 + 9 * 3_600)
        );
        assert_eq!(
            parse_due("00:00", NEW_YEAR_2026),
            Ok(NEW_YEAR_2026 + 86_400)
        );
    }

    #[test]
    fn month_day_without_time_defaults_to_nine() {
        let due = parse_due("12-25", NEW_YEAR_2026).expect("合法日期");
        assert_eq!(util::ts_to_date_str(due), "2026-12-25");
        assert_eq!(util::hh_mm(due), "09:00");
    }

    #[test]
    fn month_day_that_passed_rolls_to_next_year() {
        // 2026-01-01 写 12-25 是今年；2026-12-26 写 12-25 是明年
        let late = NEW_YEAR_2026 + 359 * 86_400;
        let due = parse_due("12-25 09:00", late).expect("合法日期");
        assert_eq!(util::ts_to_date_str(due), "2027-12-25");
    }

    #[test]
    fn explicit_year_stays_in_that_year() {
        let due = parse_due("2020-01-01 08:00", NEW_YEAR_2026).expect("合法日期");
        assert!(due < NEW_YEAR_2026, "显式年份不该被顺延");
        assert_eq!(util::ts_to_date_str(due), "2020-01-01");
    }

    #[test]
    fn impossible_dates_and_garbage_are_rejected() {
        assert!(parse_due("02-30", NEW_YEAR_2026).is_err());
        assert!(parse_due("13-01", NEW_YEAR_2026).is_err());
        assert!(parse_due("25:00", NEW_YEAR_2026).is_err());
        assert!(parse_due("+0m", NEW_YEAR_2026).is_err());
        assert!(parse_due("+2y", NEW_YEAR_2026).is_err());
        assert!(parse_due("明年", NEW_YEAR_2026).is_err());
        assert!(parse_due("", NEW_YEAR_2026).is_err());
    }

    /// 闰日只在该年真实存在时接受：2026 不闰，写 02-29 直接拒绝，
    /// 而不是悄悄挪到 3 月 1 日（那会是一次没人预期的提醒）
    #[test]
    fn leap_day_is_accepted_only_in_leap_years() {
        assert!(parse_due("02-29", NEW_YEAR_2026).is_err());
        assert!(parse_due("2025-02-29 09:00", NEW_YEAR_2026).is_err());
        assert!(parse_due("2028-02-29 09:00", NEW_YEAR_2026).is_ok());
    }
}

/// 频率防护的纯函数：不需要配置与状态库就能验证边界
#[cfg(test)]
mod guard_tests {
    use super::*;

    #[test]
    fn reminders_that_are_too_close_are_rejected() {
        let gap = 10 * 60;
        // 差 9 分 59 秒：太近
        assert_eq!(too_close(&[10_000], 10_000 + 599, gap), Some(10_000));
        // 早于已有提醒同样算近
        assert_eq!(too_close(&[10_000], 10_000 - 599, gap), Some(10_000));
        // 差整整 10 分钟：允许（边界以外）
        assert_eq!(too_close(&[10_000], 10_000 + 600, gap), None);
    }

    #[test]
    fn too_close_ignores_empty_pending() {
        assert_eq!(too_close(&[], 1_000, 600), None);
    }
}
