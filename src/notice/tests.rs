use super::*;
const SELF: u64 = 123_456_789;
const GROUP: u64 = 20_001;
fn notice_of(json: &str) -> NoticePayload {
    match BusPayload::parse(json) {
        Some(BusPayload::Notice(notice)) => notice,
        _ => panic!("测试载荷必须是通知：{json}"),
    }
}
/// 测试里的称呼表：固定的，用来逐字比对文案
fn name_of(user_id: u64, _group_id: u64) -> String {
    match user_id {
        SELF => "洛玖".to_string(),
        10_001 => "阿伟".to_string(),
        10_002 => "管理员".to_string(),
        other => format!("QQ{other}"),
    }
}
fn person(user_id: u64, group_id: u64) -> Person {
    Person { user_id, group_id }
}
#[test]
fn poke_at_her_is_recognised() {
    let notice = notice_of(
        r#"{"Notice":{"notice_type":"poke","sub_type":"poke","user_id":10001,
            "target_id":123456789,"group_id":20001,"time":1704067200}}"#,
    );
    assert_eq!(
        interpret(&notice, SELF),
        Some(Event::Poked {
            who: person(10_001, GROUP)
        })
    );
}
#[test]
fn private_poke_has_no_group() {
    let notice = notice_of(
        r#"{"Notice":{"notice_type":"poke","sub_type":"poke","user_id":10001,
            "target_id":123456789,"time":1704067200}}"#,
    );
    assert_eq!(
        interpret(&notice, SELF),
        Some(Event::Poked {
            who: person(10_001, 0)
        })
    );
}
#[test]
fn poke_between_others_is_not_hers() {
    let notice = notice_of(
        r#"{"Notice":{"notice_type":"poke","user_id":10001,"target_id":10002,"group_id":20001}}"#,
    );
    assert_eq!(interpret(&notice, SELF), None);
}
#[test]
fn her_own_poke_is_not_a_sensation() {
    let notice = notice_of(
        r#"{"Notice":{"notice_type":"poke","user_id":123456789,"target_id":123456789,"group_id":20001}}"#,
    );
    assert_eq!(interpret(&notice, SELF), None);
}
#[test]
fn recall_separates_the_author_from_the_operator() {
    let notice = notice_of(
        r#"{"Notice":{"notice_type":"group_recall","user_id":10001,
            "operator_id":10002,"group_id":20001,"message_id":7}}"#,
    );
    assert_eq!(
        interpret(&notice, SELF),
        Some(Event::Recalled {
            who: person(10_002, GROUP),
            author: 10_001,
            message_id: 7,
        })
    );
    // 自己撤回自己的：操作者缺省，就是作者本人
    let own = notice_of(
        r#"{"Notice":{"notice_type":"group_recall","user_id":10001,"group_id":20001,"message_id":7}}"#,
    );
    assert_eq!(
        interpret(&own, SELF),
        Some(Event::Recalled {
            who: person(10_001, GROUP),
            author: 10_001,
            message_id: 7,
        })
    );
}
#[test]
fn private_recall_is_about_the_other_side() {
    let notice = notice_of(r#"{"Notice":{"notice_type":"friend_recall","user_id":10001,"message_id":7}}"#);
    assert_eq!(
        interpret(&notice, SELF),
        Some(Event::Recalled {
            who: person(10_001, 0),
            author: 10_001,
            message_id: 7,
        })
    );
}
#[test]
fn member_events_keep_who_and_who_did_it() {
    let joined = notice_of(
        r#"{"Notice":{"notice_type":"group_increase","user_id":10001,"operator_id":10002,"group_id":20001}}"#,
    );
    assert_eq!(
        interpret(&joined, SELF),
        Some(Event::Joined {
            who: person(10_001, GROUP),
            inviter: 10_002,
        })
    );
    let kicked = notice_of(
        r#"{"Notice":{"notice_type":"group_decrease","sub_type":"kick","user_id":10001,
            "operator_id":10002,"group_id":20001}}"#,
    );
    assert_eq!(
        interpret(&kicked, SELF),
        Some(Event::Left {
            who: person(10_001, GROUP),
            kicker: 10_002,
        })
    );
    let left_alone = notice_of(
        r#"{"Notice":{"notice_type":"group_decrease","sub_type":"leave","user_id":10001,"group_id":20001}}"#,
    );
    assert_eq!(
        interpret(&left_alone, SELF),
        Some(Event::Left {
            who: person(10_001, GROUP),
            kicker: 0,
        })
    );
}
#[test]
fn being_kicked_herself_is_about_her() {
    let notice = notice_of(
        r#"{"Notice":{"notice_type":"group_decrease","sub_type":"kick_me","user_id":123456789,
            "operator_id":10002,"group_id":20001}}"#,
    );
    let event = interpret(&notice, SELF).expect("她自己被踢必须感觉得到");
    assert_eq!(
        event,
        Event::KickedOut {
            group_id: GROUP,
            operator: 10_002,
        }
    );
    assert!(event.is_about_her(SELF));
}
#[test]
fn ban_and_lift_are_told_apart() {
    let banned = notice_of(
        r#"{"Notice":{"notice_type":"group_ban","sub_type":"ban","user_id":123456789,
            "operator_id":10002,"group_id":20001,"duration":600}}"#,
    );
    let event = interpret(&banned, SELF).expect("她自己被禁言必须感觉得到");
    assert_eq!(
        event,
        Event::Muted {
            who: person(SELF, GROUP),
            operator: 10_002,
            secs: 600,
        }
    );
    assert!(event.is_about_her(SELF));
    let lifted = notice_of(
        r#"{"Notice":{"notice_type":"group_ban","sub_type":"lift_ban","user_id":123456789,
            "operator_id":10002,"group_id":20001,"duration":0}}"#,
    );
    assert_eq!(
        interpret(&lifted, SELF),
        Some(Event::Unmuted {
            who: person(SELF, GROUP),
            operator: 10_002,
        })
    );
}
#[test]
fn unheard_types_stay_unheard() {
    let notice = notice_of(r#"{"Notice":{"notice_type":"honor","user_id":10001,"group_id":20001}}"#);
    assert_eq!(interpret(&notice, SELF), None);
}
#[test]
fn feeling_lines_are_mechanical_facts() {
    let at = 1_704_067_200; // 东八区 2023-12-31 08:00
    let cases = [
        (
            Event::Poked {
                who: person(10_001, GROUP),
            },
            "[QQ:10001|阿伟 08:00] 在群 20001 戳了你一下",
        ),
        (
            Event::Recalled {
                who: person(10_001, GROUP),
                author: 10_001,
                message_id: 0,
            },
            "[QQ:10001|阿伟 08:00] 在群 20001 撤回了自己的一条消息",
        ),
        (
            Event::Recalled {
                who: person(10_002, GROUP),
                author: 10_001,
                message_id: 0,
            },
            "[QQ:10002|管理员 08:00] 在群 20001 撤回了 阿伟 的一条消息",
        ),
        (
            Event::Joined {
                who: person(10_001, GROUP),
                inviter: 10_002,
            },
            "[QQ:10001|阿伟 08:00] 被 管理员 拉进了群 20001",
        ),
        (
            Event::Joined {
                who: person(10_001, GROUP),
                inviter: 0,
            },
            "[QQ:10001|阿伟 08:00] 进了群 20001",
        ),
        (
            Event::Left {
                who: person(10_001, GROUP),
                kicker: 10_002,
            },
            "[QQ:10001|阿伟 08:00] 被 管理员 移出了群 20001",
        ),
        (
            Event::Muted {
                who: person(SELF, GROUP),
                operator: 10_002,
                secs: 600,
            },
            "[QQ:123456789|洛玖 08:00] 你被 管理员 禁言 10 分钟",
        ),
        (
            Event::Muted {
                who: person(10_001, GROUP),
                operator: 0,
                secs: 0,
            },
            "[QQ:10001|阿伟 08:00] 被 群管理员 禁言",
        ),
        (
            Event::Unmuted {
                who: person(SELF, GROUP),
                operator: 10_002,
            },
            "[QQ:123456789|洛玖 08:00] 你的禁言被 管理员 解除了",
        ),
        (
            Event::KickedOut {
                group_id: GROUP,
                operator: 10_002,
            },
            "[QQ:123456789|洛玖 08:00] 你被 管理员 移出了群 20001",
        ),
    ];
    for (event, expected) in cases {
        assert_eq!(feeling(&event, SELF, name_of, at), expected, "{event:?}");
    }
}
#[test]
fn poke_back_waits_for_the_cooldown() {
    let who = person(910_001, 910_002);
    assert!(allow_poke_back(30, who, 1_000));
    assert!(!allow_poke_back(30, who, 20_000), "窗口内不该再戳一次");
    assert!(allow_poke_back(30, who, 31_000), "窗口过了可以再戳");
    // 冷却按对话流算：同一个人在另一个群是另一条流
    assert!(allow_poke_back(30, person(910_001, 910_003), 32_000));
}

#[test]
fn negative_recall_id_comes_from_the_raw_event() {
    let numeric = r#"{"Notice":{"notice_type":"group_recall","user_id":10001,"group_id":20001,"message_id":null,"raw_event":{"message_id":-7}}}"#;
    assert_eq!(signed_notice_id(numeric), Some(-7));
    let text = r#"{"Notice":{"raw_event":{"message_id":"-2147001"}}}"#;
    assert_eq!(signed_notice_id(text), Some(-2_147_001));
    assert_eq!(signed_notice_id(r#"{"Notice":{"message_id":7}}"#), None);
    assert_eq!(unsigned_to_signed(None), 0);
    assert_eq!(unsigned_to_signed(Some(7)), 7);
}
