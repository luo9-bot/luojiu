//! 提醒的 cron 表达式：生成、校验与下一次触发
//!
//! 表达式沿用本仓 `cron/` 的七段写法（秒 分 时 日 月 星期 年），但它**只由本模块
//! 生成**，也只接受本模块会生成的那一档语法：每段是 `*` 或一个具体数字，
//! 秒固定为 0，时/分固定为具体值。
//!
//! 这样分工的理由：让模型"直接写 cron"很容易写错星期与闰日；模型擅长的是把
//! 「明天早上九点」理解成 2026-12-09 09:00，换算成 cron 是确定性工作，放在这里。
//! 语法收窄后，cron 的解析不需要为语法错误兜底，错误的表达式在生成时就被拒绝。
//!
//! 星期：0 = 周日 … 6 = 周六（`util::weekday_cst_at` 是 1=周一 … 7=周日，差一位）。
//!
//! 行尾：LF。

use crate::util;

/// 多久重复一次
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Repeat {
    None,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Repeat {
    /// 模型给的枚举值；认不出的按一次性处理（不猜）
    pub(crate) fn parse(text: &str) -> Self {
        match text.trim().to_ascii_lowercase().as_str() {
            "daily" => Self::Daily,
            "weekly" => Self::Weekly,
            "monthly" => Self::Monthly,
            "yearly" => Self::Yearly,
            _ => Self::None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::None => "一次",
            Self::Daily => "每天",
            Self::Weekly => "每周",
            Self::Monthly => "每月",
            Self::Yearly => "每年",
        }
    }
}

/// 用户/模型给的绝对时刻（东八区）
#[derive(Debug, Clone, Copy)]
pub(crate) struct When {
    pub year: u64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

impl When {
    /// 这个时刻对应的 unix 时间戳（东八区）
    pub(crate) fn due_at(&self) -> u64 {
        util::cst_time_on_day(
            util::ymd_to_day_index(self.year, self.month, self.day),
            self.hour,
            self.minute,
        )
    }

    fn validate(&self) -> Result<(), String> {
        if !(1970..=2100).contains(&self.year) {
            return Err("年份看起来不对，给我一个近几年的日期吧。".to_string());
        }
        if !(1..=12).contains(&self.month) {
            return Err("月份要在 1 到 12 之间。".to_string());
        }
        let days = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            _ => {
                if util::is_leap_year(self.year) {
                    29
                } else {
                    28
                }
            }
        };
        if self.day < 1 || self.day > days {
            return Err("这个日期不存在，检查一下月份和日子。".to_string());
        }
        if self.hour > 23 || self.minute > 59 {
            return Err("时刻要写成 0:00 到 23:59 之间。".to_string());
        }
        Ok(())
    }
}

/// 由绝对时刻与重复方式生成七段 cron 表达式
pub(crate) fn build(when: When, repeat: Repeat) -> Result<String, String> {
    when.validate()?;
    let (minute, hour) = (when.minute, when.hour);
    Ok(match repeat {
        // 一次性：把年月日都钉死，触发一次之后 next_after 自然返回 None
        Repeat::None => format!(
            "0 {minute} {hour} {} {} * {}",
            when.day, when.month, when.year
        ),
        Repeat::Daily => format!("0 {minute} {hour} * * * *"),
        // 从第一次触发的日期取星期，之后每周同一时刻
        Repeat::Weekly => {
            let weekday = util::weekday_cst_at(when.due_at()) % 7;
            format!("0 {minute} {hour} * * {weekday} *")
        }
        Repeat::Monthly => format!("0 {minute} {hour} {} * * *", when.day),
        Repeat::Yearly => format!("0 {minute} {hour} {} {} * *", when.day, when.month),
    })
}

/// 一次性提醒的 cron（命令入口 `提醒我:+30m ...` 用）
pub(crate) fn one_off(secs: u64) -> String {
    let (year, month, day) = util::ts_to_ymd_cst(secs);
    let of_day = util::secs_of_day_cst(secs);
    format!(
        "0 {} {} {day} {month} * {year}",
        (of_day % 3600) / 60,
        of_day / 3600
    )
}

/// 表达式表示的重复方式（用于回复里的「每天/每周…」）
pub(crate) fn repeat_of(expr: &str) -> Repeat {
    let Ok(parsed) = Parsed::parse(expr) else {
        return Repeat::None;
    };
    // 年钉死的是一次的排期（末尾那一段非 `*`），先于重复判定
    if parsed.year.is_some() {
        return Repeat::None;
    }
    match (parsed.day, parsed.month, parsed.weekday) {
        (None, None, Some(_)) => Repeat::Weekly,
        (None, None, None) => Repeat::Daily,
        (Some(_), None, _) => Repeat::Monthly,
        (Some(_), Some(_), _) => Repeat::Yearly,
        // 只钉月份不钉日子（本模块不会生成）按一次性处理，不猜
        _ => Repeat::None,
    }
}

/// 解析后的表达式。`None` 表示这一段是 `*`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parsed {
    minute: u64,
    hour: u64,
    day: Option<u64>,
    month: Option<u64>,
    weekday: Option<u64>,
    year: Option<u64>,
}

impl Parsed {
    fn parse(expr: &str) -> Result<Self, String> {
        let fields: Vec<&str> = expr.split_whitespace().collect();
        if fields.len() != 7 {
            return Err(format!("cron 需要七段（秒 分 时 日 月 星期 年），收到 {}", fields.len()));
        }
        let number = |text: &str, what: &str| -> Result<u64, String> {
            text.parse::<u64>()
                .map_err(|_| format!("cron 的{what}必须是一个数字：{text}"))
        };
        let optional = |text: &str, what: &str| -> Result<Option<u64>, String> {
            if text == "*" {
                Ok(None)
            } else {
                number(text, what).map(Some)
            }
        };
        let second = number(fields[0], "秒")?;
        if second != 0 {
            return Err("提醒只按分钟触发，cron 的秒必须为 0。".to_string());
        }
        let minute = number(fields[1], "分")?;
        let hour = number(fields[2], "时")?;
        if minute > 59 || hour > 23 {
            return Err("cron 的时分超出范围。".to_string());
        }
        let day = optional(fields[3], "日")?;
        let month = optional(fields[4], "月")?;
        let weekday = optional(fields[5], "星期")?;
        let year = optional(fields[6], "年")?;
        if day.is_some_and(|v| !(1..=31).contains(&v))
            || month.is_some_and(|v| !(1..=12).contains(&v))
            || weekday.is_some_and(|v| v > 6)
            || year.is_some_and(|v| !(1970..=2100).contains(&v))
        {
            return Err("cron 的日月/星期/年超出范围。".to_string());
        }
        Ok(Self { minute, hour, day, month, weekday, year })
    }
}

/// `after` 之后的下一次触发时刻；没有下一次（一次性已过）返回 `None`
///
/// 按天推进而不是按分钟：表达式里时分是固定值，每天只看一个候选时刻，
/// 最多扫五年（覆盖闰日那一类跨四年的重复）。
pub(crate) fn next_after(expr: &str, after: u64) -> Result<Option<u64>, String> {
    let parsed = Parsed::parse(expr)?;
    const MAX_DAYS: u64 = 366 * 5;
    let start = util::day_index_cst(after);
    for offset in 0..=MAX_DAYS {
        let day_index = start + offset;
        let (year, month, day) = util::epoch_days_to_ymd(day_index);
        if parsed.year.is_some_and(|v| v != year)
            || parsed.month.is_some_and(|v| v != u64::from(month))
            || parsed.day.is_some_and(|v| v != u64::from(day))
            || parsed
                .weekday
                .is_some_and(|v| v != u64::from(util::weekday_of_day_index(day_index) % 7))
        {
            continue;
        }
        let at = util::cst_time_on_day(day_index, parsed.hour as u32, parsed.minute as u32);
        if at > after {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-01-01 00:00:00 UTC+8
    const NEW_YEAR_2026: u64 = 1_767_196_800;

    fn when(year: u64, month: u32, day: u32, hour: u32, minute: u32) -> When {
        When { year, month, day, hour, minute }
    }

    #[test]
    fn one_off_pins_the_date_and_stops_after_firing() {
        let expr = build(when(2026, 12, 25, 9, 0), Repeat::None).expect("生成");
        assert_eq!(expr, "0 0 9 25 12 * 2026");
        let due = when(2026, 12, 25, 9, 0).due_at();
        assert_eq!(next_after(&expr, NEW_YEAR_2026).expect("求值"), Some(due));
        // 触发之后没有下一次
        assert_eq!(next_after(&expr, due).expect("求值"), None);
    }

    #[test]
    fn daily_repeats_on_the_next_day() {
        let expr = build(when(2026, 12, 8, 9, 0), Repeat::Daily).expect("生成");
        assert_eq!(expr, "0 0 9 * * * *");
        let first = next_after(&expr, NEW_YEAR_2026).expect("求值").expect("有下一次");
        assert_eq!(util::hh_mm(first), "09:00");
        let second = next_after(&expr, first).expect("求值").expect("有下一次");
        assert_eq!(second - first, 86_400);
    }

    #[test]
    fn weekly_uses_the_weekday_of_the_first_occurrence() {
        // 2026-12-08 是周二
        let expr = build(when(2026, 12, 8, 21, 30), Repeat::Weekly).expect("生成");
        assert_eq!(expr, "0 30 21 * * 2 *");
        let first = next_after(&expr, NEW_YEAR_2026).expect("求值").expect("有下一次");
        assert_eq!(util::weekday_cst_at(first), 2);
        let second = next_after(&expr, first).expect("求值").expect("有下一次");
        assert_eq!(second - first, 7 * 86_400);
    }

    #[test]
    fn monthly_and_yearly_roll_over_calendar_boundaries() {
        // 规则是"每月 31 号"：从年初算起，下一次就是 1 月 31 日；
        // 2 月没有 31 号，所以再下一次直接跳到 3 月 31 日（不补 2 月末）
        let monthly = build(when(2026, 12, 31, 8, 0), Repeat::Monthly).expect("生成");
        let first = next_after(&monthly, NEW_YEAR_2026).expect("求值").expect("有下一次");
        assert_eq!(util::ts_to_date_str(first), "2026-01-31");
        let second = next_after(&monthly, first).expect("求值").expect("有下一次");
        assert_eq!(util::ts_to_date_str(second), "2026-03-31");

        let yearly = build(when(2026, 12, 8, 8, 0), Repeat::Yearly).expect("生成");
        let first = next_after(&yearly, NEW_YEAR_2026).expect("求值").expect("有下一次");
        let second = next_after(&yearly, first).expect("求值").expect("有下一次");
        assert_eq!(util::ts_to_date_str(second), "2027-12-08");
    }

    #[test]
    fn repeat_label_is_derived_from_the_expression() {
        assert_eq!(repeat_of("0 0 9 25 12 * 2026"), Repeat::None);
        assert_eq!(repeat_of("0 0 9 * * * *"), Repeat::Daily);
        assert_eq!(repeat_of("0 30 21 * * 2 *"), Repeat::Weekly);
        assert_eq!(repeat_of("0 0 8 31 * * *"), Repeat::Monthly);
        assert_eq!(repeat_of("0 0 8 8 12 * *"), Repeat::Yearly);
    }

    #[test]
    fn invalid_expressions_are_rejected_instead_of_guessed() {
        assert!(next_after("0 0 9", NEW_YEAR_2026).is_err());
        assert!(next_after("5 0 9 * * * *", NEW_YEAR_2026).is_err());
        assert!(next_after("0 0 9 * * 9 *", NEW_YEAR_2026).is_err());
        assert!(next_after("0 0 9 32 * * 2026", NEW_YEAR_2026).is_err());
        assert!(build(when(2026, 2, 30, 9, 0), Repeat::None).is_err());
        assert!(build(when(2026, 13, 1, 9, 0), Repeat::None).is_err());
    }

    #[test]
    fn one_off_helper_matches_the_given_instant() {
        let expr = one_off(NEW_YEAR_2026 + 21 * 3_600 + 30 * 60);
        assert_eq!(expr, "0 30 21 1 1 * 2026");
        assert_eq!(
            next_after(&expr, NEW_YEAR_2026).expect("求值"),
            Some(NEW_YEAR_2026 + 21 * 3_600 + 1_800)
        );
    }
}
