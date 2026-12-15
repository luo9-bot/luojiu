use super::*;
use crate::util::MutexExt;

/// 落盘路径的测试共用同一个 `data_dir`（进程内只有一个），必须串行。
///
/// 这两个测试都会调 `config::init()` 并写真实的计划文件；并发跑会互相
/// 覆盖，表现为偶发失败（实测约每十几次一次）。这不是实现的问题，
/// 但偶发红灯会让人不再相信红灯，所以在这里显式串行。
static DISK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// ── 纯函数部分：不碰文件系统 ──────────────────────────────

fn item(id: &str, content: &str, timeframe: Timeframe) -> PlanItem {
    PlanItem {
        id: id.to_string(),
        content: content.to_string(),
        timeframe,
        completed: false,
        completed_at: 0,
        progress: Vec::new(),
        completion_note: String::new(),
        target_day: None,
        created_at: 0,
    }
}

#[test]
fn render_line_shows_id_and_progress() {
    let mut it = item("d2", "整理书架", Timeframe::Day);
    it.progress.push("先收拾了上层".to_string());
    let line = it.render_line();
    assert!(line.contains("[d2]"), "要带 id 供她指认：{line}");
    assert!(line.contains("整理书架"));
    assert!(line.contains("先收拾了上层"));
}

#[test]
fn completed_item_renders_a_check() {
    let mut it = item("w1", "给豆发消息", Timeframe::Week);
    it.completed = true;
    it.completion_note = "发过了".to_string();
    let line = it.render_line();
    assert!(line.starts_with('✓'), "{line}");
    assert!(line.contains("发过了"));
}

#[test]
fn timeframes_have_distinct_id_prefixes() {
    // 前缀区分跨度，避免她指认 d1 时歧义到 w1
    assert_eq!(Timeframe::Day.id_prefix(), "d");
    assert_eq!(Timeframe::Week.id_prefix(), "w");
    assert_eq!(Timeframe::Month.id_prefix(), "m");
}

#[test]
fn missing_optional_fields_still_load() {
    // 落盘的旧文件里没有 progress / completion_note / target_day，
    // 反序列化不能因此整份失败
    let raw = r#"{
        "period": "2026-05-28",
        "items": [
            {"id": "d1", "content": "整理书架", "timeframe": "day", "completed": false}
        ]
    }"#;
    let plan: Plan = serde_json::from_str(raw).expect("缺省字段应当有默认值");
    assert_eq!(plan.items.len(), 1);
    assert!(plan.items[0].progress.is_empty());
    assert!(plan.items[0].completion_note.is_empty());
    assert!(plan.items[0].target_day.is_none());
    assert!(plan.reflection.is_empty());
}

// ── 落盘路径：一个顺序场景 ────────────────────────────────
//
// 存储层写的是同一个 data_dir（生产里本来就只有一份计划），
// 所以这些步骤必须在同一个测试里顺序执行：拆成多个 #[test]
// 会并发写同一批文件，互相覆盖——那是测试的问题，不是实现的。
//
// 这条场景正是原来坏掉的地方：勾选从来不会发生，也不会存活。

/// 把某个跨度重置成一份确定的计划
fn seed(timeframe: Timeframe, contents: &[&str]) {
    replace_items(
        timeframe,
        contents
            .iter()
            .map(|c| GeneratedItem {
                content: (*c).to_string(),
                target_day: None,
            })
            .collect(),
    );
}

#[test]
fn plan_lifecycle_end_to_end() {
    let _serial = DISK_LOCK.lock_recover();
    crate::config::init();

    // ── 生成：替换而不是追加，空/超长条目被丢掉 ──
    seed(Timeframe::Day, &["第一版"]);
    seed(
        Timeframe::Day,
        &[
            "整理书架",
            "   ",
            &"长".repeat(MAX_CONTENT_CHARS + 1),
            "泡一壶新茶",
        ],
    );
    let day_items = plan_of(Timeframe::Day).items;
    assert_eq!(day_items.len(), 2, "重复生成不该堆旧目标，空/超长要丢掉");
    assert_eq!(day_items[0].content, "整理书架");
    assert_eq!(day_items[0].id, "d1");

    // ── 生成时机：当前周期有条目就不重开，跨周期才重开 ──
    assert!(!ensure_plan(Timeframe::Day), "当前周期且有条目，不该重开");
    // 生成失败（条目为空）后短期内不重试，避免每分钟调一次模型
    replace_items(Timeframe::Day, Vec::new());
    assert!(
        !ensure_plan(Timeframe::Day),
        "刚试过生成且为空，应当等重试间隔而不是立刻再调模型"
    );
    seed(Timeframe::Day, &["整理书架", "泡一壶新茶"]);

    // ── 勾选：跨调用存活，并且离开未完成清单 ──
    let target = open_items(Timeframe::Day)[0].id.clone();
    assert!(matches!(
        set_status(&target, Some(true), "收拾完了", ""),
        SetStatusOutcome::Applied {
            completed: true,
            ..
        }
    ));
    let after = open_items(Timeframe::Day);
    assert_eq!(after.len(), 1, "勾掉的那条不该还留在未完成里");
    assert!(after.iter().all(|i| i.id != target));

    let done = plan_of(Timeframe::Day)
        .items
        .into_iter()
        .find(|i| i.id == target)
        .expect("完成记录必须留在计划文件里");
    assert!(done.completed);
    assert_eq!(done.completion_note, "收拾完了");
    assert!(done.completed_at > 0);

    // ── 取消勾选：回到未完成，且清掉完成痕迹 ──
    assert!(matches!(
        set_status(&target, Some(false), "", ""),
        SetStatusOutcome::Applied {
            completed: false,
            ..
        }
    ));
    assert!(
        open_items(Timeframe::Day).iter().any(|i| i.id == target),
        "取消勾选后应回到未完成"
    );
    let back = plan_of(Timeframe::Day)
        .items
        .into_iter()
        .find(|i| i.id == target)
        .unwrap();
    assert_eq!(back.completed_at, 0, "取消勾选要清掉完成时间");
    assert!(back.completion_note.is_empty(), "取消勾选要清掉完成备注");

    // ── 记进展：不动完成状态 ──
    set_status(&target, None, "", "练了半小时音阶");
    let progressed = plan_of(Timeframe::Day)
        .items
        .into_iter()
        .find(|i| i.id == target)
        .unwrap();
    assert!(!progressed.completed, "记进展不该顺手把事勾掉");
    assert_eq!(progressed.progress, vec!["练了半小时音阶".to_string()]);

    // ── 未知 id 要被报出来，不能静默当作成功 ──
    assert_eq!(
        set_status("d99", Some(true), "", ""),
        SetStatusOutcome::UnknownId
    );
    assert_eq!(
        set_status("", Some(true), "", ""),
        SetStatusOutcome::UnknownId
    );

    // ── 她自己加事：落在今日，重复/空白/超长都拒绝 ──
    let added = add_own_item("临时想起来的事").expect("应当能加进今日清单");
    assert_eq!(added.timeframe, Timeframe::Day);
    assert!(!added.completed);
    assert!(add_own_item("临时想起来的事").is_none(), "重复内容不再加");
    assert!(add_own_item("   ").is_none());
    assert!(add_own_item(&"长".repeat(MAX_CONTENT_CHARS + 1)).is_none());

    // ── 跨跨度：三个跨度各有独立编号 ──
    seed(Timeframe::Week, &["本周的事"]);
    seed(Timeframe::Month, &["本月的事"]);
    assert_eq!(open_items(Timeframe::Week)[0].id, "w1");
    assert_eq!(open_items(Timeframe::Month)[0].id, "m1");

    // ── 递给她看的清单：覆盖三个跨度、带标签、受上限约束 ──
    let rendered = render_open_items(20).expect("有未完成事项就该渲染出清单");
    for needle in ["[d", "[w1]", "[m1]", "今日", "本周", "本月"] {
        assert!(rendered.contains(needle), "清单缺少 {needle}：\n{rendered}");
    }
    assert_eq!(
        render_open_items(1).unwrap().lines().count(),
        1,
        "上限要生效"
    );

    // ── 全部做完时不该再催她 ──
    for tf in Timeframe::ALL {
        for id in open_items(tf).into_iter().map(|i| i.id) {
            set_status(&id, Some(true), "", "");
        }
    }
    assert!(
        render_open_items(20).is_none(),
        "没有未完成事项时不该渲染出清单"
    );
}

#[test]
fn stale_period_is_discarded_on_regeneration() {
    let _serial = DISK_LOCK.lock_recover();
    crate::config::init();
    seed(Timeframe::Week, &["上周的事"]);
    let mut stale = Plan {
        period: "1999-01-04".to_string(),
        ..plan_of(Timeframe::Week)
    };
    stale.items = plan_of(Timeframe::Week).items;
    save(Timeframe::Week, &stale).expect("测试计划应能写盘");

    assert!(ensure_plan(Timeframe::Week), "跨周期需要重新生成");
    assert!(
        plan_of(Timeframe::Week).items.is_empty(),
        "跨周期后不该留着上一周期的条目"
    );
    assert_eq!(
        plan_of(Timeframe::Week).period,
        current_period(Timeframe::Week)
    );
}
