use super::working_memory::insert_working_memory;
use super::*;

/// schema 必须包含所有表。
///
/// 加这条是因为我确实在一次编辑里误删过 `api_usage_total`（改动落在
/// schema 字符串上，编译与其它测试都照常通过）。表名列表是显式的：
/// 新增表时刻意要来这里加一行，而不是让"少了一张表"悄悄发生。
#[test]
fn schema_contains_every_expected_table() {
    let db = Db::open_in_memory().expect("内存库");
    for table in [
        "activation",
        "blocklist",
        "admin_audit",
        "emotion",
        "working_memory",
        "api_usage",
        "api_usage_total",
        "api_usage_daily",
        "cognitive_biases",
        "attention_state",
        "quota_segment",
        "quota_meta",
        "person",
        "relationship",
        "reminder",
        "conversation_turn",
    ] {
        let found: i64 = db
            .with_conn(|conn| {
                let count: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    rusqlite::params![table],
                    |row| row.get(0),
                )?;
                Ok(count)
            })
            .expect("查询 sqlite_master");
        assert_eq!(found, 1, "schema 缺少表 {table}");
    }
}

#[test]
fn working_memory_group_queries_read_columns_in_the_expected_order() {
    let db = Db::open_in_memory().expect("内存库");
    db.with_conn(|conn| {
        insert_working_memory(conn, 20, 202, "expired", 10, false, 200)?;
        insert_working_memory(conn, 10, 101, "recent", 30, true, 200)?;
        Ok(())
    })
    .expect("写入工作记忆");

    let expired = db.working_memory_expired(20).expect("查询过期条目");
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].0, 20);
    assert!(expired[0].1.id > 0);
    assert_eq!(expired[0].1.user_id, 202);
    assert_eq!(expired[0].1.content, "expired");
    assert_eq!(expired[0].1.created_at, 10);
    assert!(!expired[0].1.bot_replied);

    let groups = db.working_memory_groups().expect("查询分组条目");
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].0, 10);
    assert_eq!(groups[0].1[0].user_id, 101);
    assert_eq!(groups[0].1[0].content, "recent");
    assert_eq!(groups[1].0, 20);
    assert_eq!(groups[1].1[0].user_id, 202);
    assert_eq!(groups[1].1[0].content, "expired");
}

/// 文件库路径必须可用，且**跨重开保持数据**。
///
/// 全局 `db()` 在测试构建里一律走内存库（见其文档），所以文件路径
/// 需要单独覆盖，否则 WAL 建库、写入、重开这一整条生产路径没有测试。
#[test]
fn opens_a_file_backed_db_and_persists_across_reopen() {
    let dir = std::env::temp_dir().join(format!(
        "ai_chat_db_test_{}_{}",
        std::process::id(),
        TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let path = dir.join("state.db");

    {
        let db = Db::open(&path).expect("打开文件库");
        db.set_activation(Scope::Group, 4242, true).expect("写入");
        db.set_emotion_state(7, r#"{"intensity":0.5}"#)
            .expect("写入");
    }

    // 重开：数据必须还在（WAL 已合并）
    let reopened = Db::open(&path).expect("重开文件库");
    assert!(
        reopened
            .activations(Scope::Group)
            .expect("查询")
            .contains(&4242)
    );
    assert_eq!(
        reopened.emotion_state(7).expect("查询").as_deref(),
        Some(r#"{"intensity":0.5}"#)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn activation_persists_and_reports_real_changes() {
    let db = Db::open_in_memory().expect("内存库");
    let scope = Scope::Group;
    let group = 12345;

    assert!(!db.activations(scope).expect("查询").contains(&group));
    assert!(db.set_activation(scope, group, true).expect("开启"));
    assert!(db.activations(scope).expect("查询").contains(&group));
    // 幂等：重复开启不再报告变化
    assert!(!db.set_activation(scope, group, true).expect("重复开启"));
    assert_eq!(db.activations(scope).expect("列表"), vec![group]);

    assert!(db.set_activation(scope, group, false).expect("关闭"));
    assert!(!db.activations(scope).expect("查询").contains(&group));
    assert!(!db.set_activation(scope, group, false).expect("重复关闭"));
    assert!(db.activations(scope).expect("列表").is_empty());
}

/// 作用域互不干扰：同一个 id 在私聊与群聊里是两件事
#[test]
fn scopes_do_not_leak_into_each_other() {
    let db = Db::open_in_memory().expect("内存库");
    let id = 777;

    db.set_activation(Scope::Private, id, true)
        .expect("私聊开启");
    assert!(db.activations(Scope::Private).expect("查询").contains(&id));
    assert!(
        !db.activations(Scope::Group).expect("查询").contains(&id),
        "私聊的开启不该让群聊也算开启"
    );
    assert!(db.activations(Scope::Group).expect("列群聊").is_empty());
}

#[test]
fn blocklist_add_is_idempotent_and_removal_is_explicit() {
    let db = Db::open_in_memory().expect("内存库");

    assert!(db.add_blocked(42, "注入").expect("拉黑"));
    assert!(!db.add_blocked(42, "另一个原因").expect("重复拉黑"));
    assert_eq!(db.blocked_users().expect("列表"), vec![42]);
    assert_eq!(db.blocked_count().expect("计数"), 1);

    assert!(db.remove_blocked(42).expect("解禁"));
    assert!(!db.remove_blocked(42).expect("重复解禁"));
    assert_eq!(db.blocked_count().expect("计数"), 0);
}

/// 两个子系统的单例状态互不覆盖。
///
/// 这是设计书 §6.2c 那个丢失更新的回归测试：它们曾经共用一个
/// `cognitive_state.json`，各自「读整份 → 改自己那一半 → 写回整份」，
/// 交错写入时后写的会把前一次改动整段抹掉。
#[test]
fn singleton_states_do_not_clobber_each_other() {
    let db = Db::open_in_memory().expect("内存库");

    db.set_singleton_state(SingletonState::CognitiveBiases, r#"{"recency":0.4}"#)
        .expect("写认知偏差");
    // 注意力随后写入：它不该带走认知偏差
    db.set_singleton_state(SingletonState::Attention, r#"{"focused_topic":"猫"}"#)
        .expect("写注意力");

    assert_eq!(
        db.singleton_state(SingletonState::CognitiveBiases)
            .expect("读认知偏差")
            .as_deref(),
        Some(r#"{"recency":0.4}"#),
        "写注意力不该抹掉认知偏差"
    );
    assert_eq!(
        db.singleton_state(SingletonState::Attention)
            .expect("读注意力")
            .as_deref(),
        Some(r#"{"focused_topic":"猫"}"#)
    );

    // 反向亦然：再写认知偏差不该动到注意力
    db.set_singleton_state(SingletonState::CognitiveBiases, r#"{"recency":0.9}"#)
        .expect("再写认知偏差");
    assert_eq!(
        db.singleton_state(SingletonState::Attention)
            .expect("读注意力")
            .as_deref(),
        Some(r#"{"focused_topic":"猫"}"#),
        "写认知偏差不该抹掉注意力"
    );
    assert_eq!(
        db.singleton_state(SingletonState::CognitiveBiases)
            .expect("读认知偏差")
            .as_deref(),
        Some(r#"{"recency":0.9}"#),
        "UPSERT 应当是覆盖而不是插入第二行"
    );
}

/// 没写过的子系统是 None（而不是空串或默认 JSON）
#[test]
fn missing_singleton_state_is_none() {
    let db = Db::open_in_memory().expect("内存库");
    assert!(
        db.singleton_state(SingletonState::Attention)
            .expect("读")
            .is_none()
    );
}

#[test]
fn audit_records_what_changed_and_is_readable_newest_first() {
    let db = Db::open_in_memory().expect("内存库");

    db.record_audit(Actor::Admin, "set_activation", "group=1 enabled=true")
        .expect("审计");
    db.record_audit(Actor::Command, "blocklist_add", "user=9")
        .expect("审计");

    let entries = db.recent_audit(10).expect("读取审计");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].command, "blocklist_add", "最新的排在最前");
    assert_eq!(entries[0].actor, "command");
    assert_eq!(entries[1].command, "set_activation");
    assert!(entries[1].created_at > 0, "审计必须带时间");
}

/// 情绪状态按用户一行：读一个用户不必碰其他用户的记录
#[test]
fn emotion_state_is_one_row_per_user() {
    let db = Db::open_in_memory().expect("内存库");

    assert!(db.emotion_state(1).expect("查询").is_none());
    assert_eq!(db.emotion_user_count().expect("计数"), 0);

    db.set_emotion_state(1, r#"{"intensity":0.5}"#)
        .expect("写入");
    assert_eq!(
        db.emotion_state(1).expect("查询").as_deref(),
        Some(r#"{"intensity":0.5}"#)
    );

    // UPSERT：同一用户再写是覆盖，不是插入第二行
    db.set_emotion_state(1, r#"{"intensity":0.9}"#)
        .expect("覆盖");
    assert_eq!(db.emotion_user_count().expect("计数"), 1);
    assert_eq!(
        db.emotion_state(1).expect("查询").as_deref(),
        Some(r#"{"intensity":0.9}"#)
    );

    // 另一个用户互不影响
    db.set_emotion_state(2, r#"{"intensity":0.1}"#)
        .expect("写入");
    assert_eq!(db.emotion_user_count().expect("计数"), 2);
    assert_eq!(
        db.emotion_state(1).expect("查询").as_deref(),
        Some(r#"{"intensity":0.9}"#),
        "写用户 2 不该动到用户 1 的那一行"
    );
}

/// 衰减批处理一次写入多个用户；空批次是无操作
#[test]
fn emotion_batch_write_covers_all_users() {
    let db = Db::open_in_memory().expect("内存库");
    db.set_emotion_state(1, "before").expect("写入");

    db.set_emotion_states(&[(1, "after".to_string()), (2, "new".to_string())])
        .expect("批量写入");

    assert_eq!(db.emotion_state(1).expect("查询").as_deref(), Some("after"));
    assert_eq!(db.emotion_state(2).expect("查询").as_deref(), Some("new"));
    assert_eq!(db.emotion_user_count().expect("计数"), 2);

    db.set_emotion_states(&[]).expect("空批次必须是无操作");
    assert_eq!(db.emotion_user_count().expect("计数"), 2);
}

/// 每人一行的状态必须能读写：两张表的载荷列名并不相同
/// （`person.profile` / `relationship.state`）。
///
/// 通用 SQL 曾经写死 `state`，于是人物档案在**新建库**上每次读写都报
/// `no such column`——而 `person_info` 与旧档案迁移都只 warn 兜底，
/// 于是"她认识谁"静默归零、迁移在第一个文件上就中断，测试却全绿。
/// 这里对两个变体各跑一遍读写列表计数，让列名跟错立刻变红。
#[test]
fn per_user_state_round_trips_on_both_tables() {
    let db = Db::open_in_memory().expect("内存库");

    for which in [PerUserState::Person, PerUserState::Relationship] {
        assert_eq!(
            db.per_user_state(which, 4242).expect("读"),
            None,
            "{which:?} 起初应当没有记录"
        );

        db.set_per_user_state(which, 4242, r#"{"user_id":4242}"#)
            .expect("写入");
        assert_eq!(
            db.per_user_state(which, 4242).expect("读").as_deref(),
            Some(r#"{"user_id":4242}"#),
            "{which:?} 写进去的必须读得回来"
        );

        // UPSERT：同人再写是覆盖，不是第二行
        db.set_per_user_state(which, 4242, "{}").expect("覆盖");
        assert_eq!(
            db.per_user_state(which, 4242).expect("读").as_deref(),
            Some("{}"),
            "{which:?} 覆盖失败"
        );
        assert_eq!(db.per_user_count(which).expect("计数"), 1);
        assert_eq!(
            db.all_per_user_states(which).expect("列表"),
            vec![(4242, "{}".to_string())]
        );
    }
}

/// 私聊历史必须能跨重启被读回来：写入即按窗口裁剪、按用户隔离、
/// 按时间窗过滤，遗忘后清干净。
///
/// 这四条正是 `conversation::history` 的四个边界：写窗口决定重启后
/// 装回来多少，时间窗决定"多久以前算过去"，清空决定"遗忘是不是真的"。
#[test]
fn private_conversation_turns_trim_isolate_and_clear() {
    let db = Db::open_in_memory().expect("内存库");

    for index in 0..5 {
        db.append_private_turn(7, "user", &format!("m{index}"), 3)
            .expect("写入");
    }
    db.append_private_turn(8, "user", "other", 10)
        .expect("写入");

    let turns = db.private_turns_since(0).expect("读取");
    let mine: Vec<&str> = turns
        .iter()
        .filter(|turn| turn.user_id == 7)
        .map(|turn| turn.content.as_str())
        .collect();
    assert_eq!(
        mine,
        vec!["m2", "m3", "m4"],
        "只留最近 keep 条，且保持旧 → 新"
    );
    assert!(
        turns
            .iter()
            .any(|turn| turn.user_id == 8 && turn.content == "other"),
        "用户之间必须隔离"
    );

    let future = crate::util::now_secs() as i64 + 60;
    assert!(
        db.private_turns_since(future).expect("读取").is_empty(),
        "时间窗外的历史不该被恢复"
    );

    assert!(
        db.latest_private_turn_at(7).expect("查询最近活动").is_some(),
        "有历史时应能读到最近活动时间"
    );
    assert!(
        db.latest_private_turn_at(99).expect("查询最近活动").is_none(),
        "没有历史时应返回 None"
    );
    assert_eq!(db.clear_private_turns(7).expect("清空"), 3);
    assert!(
        db.latest_private_turn_at(7).expect("查询最近活动").is_none(),
        "清空历史后不应再读到最近活动时间"
    );
    let left = db.private_turns_since(0).expect("读取");
    assert_eq!(left.len(), 1, "只该剩下另一个用户的那一条");
    assert!(left.iter().all(|turn| turn.user_id == 8));
}
/// 整库快照必须能覆盖回活着的连接
///
/// 恢复走 `ATTACH` + 逐表复制，而不是替换文件：连接还开着，
/// 文件级替换会让 WAL 与主库各自看到一半数据。
#[test]
fn snapshot_restores_over_a_live_db() {
    let dir = std::env::temp_dir().join(format!(
        "ai_chat_db_restore_{}_{}",
        std::process::id(),
        TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    let live = dir.join("state.db");
    let snapshot = dir.join("snap.db");

    let db = Db::open(&live).expect("打开文件库");
    db.set_emotion_state(9, r#"{"intensity":0.9}"#)
        .expect("写入初始状态");
    db.snapshot_into(&snapshot).expect("快照");

    // 快照之后再改一次：恢复必须把这次改动回滚掉
    db.set_emotion_state(9, r#"{"intensity":0.1}"#)
        .expect("写入新状态");
    db.restore_from_snapshot(&snapshot).expect("整库恢复");

    assert_eq!(
        db.emotion_state(9).expect("查询").as_deref(),
        Some(r#"{"intensity":0.9}"#)
    );

    let _ = std::fs::remove_dir_all(&dir);
}
