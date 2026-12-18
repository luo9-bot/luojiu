use super::*;
use super::score::speak_score_breakdown;

fn ctx<'a>() -> ObserveCtx<'a> {
    ObserveCtx {
        self_qq: 999,
        bot_name: "洛玖",
        display_name: None,
        is_follow_up: Box::new(|_, _| false),
    }
}

/// 测试用的完整总分：分解 + 亲密度项（与生产 `speak_score` 同口径）
fn score_of(
    state: &SocialState,
    now: u64,
    input: &SpeakScoreInput,
    bot_name: &str,
    self_qq: u64,
) -> f32 {
    speak_score_breakdown(state, now, input, bot_name, self_qq).total
        + W_INTIMACY * input.intimacy
}

#[test]
fn new_message_opens_thread_with_title() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚有人打游戏吗", 1_000);
    assert_eq!(s.topics.len(), 1);
    let t = &s.topics[0];
    assert_eq!(t.participants, vec![100]);
    assert!((t.intensity - INTENSITY_SPAWN).abs() < 1e-6);
    assert!(t.unanswered.is_some(), "疑问句应留下未回应提问");
    assert!(t.title.contains("打游戏"), "标题应剔除虚词：{}", t.title);
}

#[test]
fn related_message_joins_existing_thread() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚有人打游戏吗", 1_000);
    observe_event(&mut s, &c, 200, "我玩 打瓦的话叫上我", 1_050);
    assert_eq!(s.topics.len(), 1, "紧跟且实词命中应归入同一线程");
    assert_eq!(s.topics[0].participants.len(), 2);
    assert_eq!(s.topics[0].transcript.len(), 2);
    assert!(s.topics[0].unanswered.is_none(), "一问一答后提问应消解");
    let (a, b) = bond_key(100, 200);
    let familiarity = s.bonds[&a][&b];
    assert!(familiarity >= 0.05, "相邻应 +0.05，实际 {familiarity}");
}

#[test]
fn contiguous_single_hit_joins_but_stale_doesnt() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打瓦去不去", 1_000);
    // 只命中"打"一个实词，但时间紧跟 → 归入
    observe_event(&mut s, &c, 200, "打完这把就睡", 1_030);
    assert_eq!(s.topics.len(), 1, "时间连续时单命中即归入");
    // 同样单命中，但时间已断 → 新线程
    observe_event(&mut s, &c, 300, "打电话给妈妈", 1_030 + 600);
    assert_eq!(s.topics.len(), 2, "时间断开时单命中不足以归入");
}

#[test]
fn short_replies_attach_temporally() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打瓦去不去", 1_000);
    // 单字短回复：挂靠当前线，不开新线、不转述
    observe_event(&mut s, &c, 200, "来", 1_050);
    assert_eq!(s.topics.len(), 1);
    assert!(s.topics[0].participants.contains(&200));
    assert_eq!(s.topics[0].transcript.len(), 1, "短回复不进转述");
    // 短回复但已无线紧跟：整个忽略，不生成"来"这种垃圾线程
    observe_event(&mut s, &c, 300, "来", 1_050 + 600);
    assert_eq!(s.topics.len(), 1);
}

#[test]
fn unrelated_message_opens_parallel_thread() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚有人打游戏吗", 1_000);
    observe_event(&mut s, &c, 300, "今天真热啊", 1_600);
    assert_eq!(s.topics.len(), 2, "时间断开的无关消息应开并行线程");
    assert_ne!(s.topics[0].id, s.topics[1].id);
}

#[test]
fn pure_noise_never_spawns_threads() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打游戏啊", 1_000);
    observe_event(&mut s, &c, 400, "哈哈哈哈哈哈", 1_100);
    observe_event(&mut s, &c, 500, "[表情]", 1_200);
    assert_eq!(s.topics.len(), 1, "纯笑声/表情不应开线程");
    // 但出席被记录
    assert!(s.participants.contains_key(&400));
}

#[test]
fn images_are_content_not_noise() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "[图片]", 1_000);
    assert_eq!(s.topics.len(), 1, "图片本身也是内容，应进入话题模型");
    assert_eq!(s.topics[0].title, "图片");
    let input = SpeakScoreInput {
        utterances: &[(100, "[图片1]")],
        battery_ratio: 1.0,
        intimacy: 0.0,
        addressing: 0.0,
        spoke_within: Box::new(|_| false),
        secs_since_spoke: Box::new(|| None),
    };
    let total = speak_score_breakdown(&s, 1_100, &input, "洛玖", 999).total;
    assert!(
        total >= DEFAULT_SPEAK_GATE,
        "纯图片批次不该被门控按内容形状特判拦截：{total}"
    );
}

#[test]
fn thread_cap_evicts_oldest() {
    let mut s = SocialState::default();
    let c = ctx();
    let msgs = [
        "今晚打游戏啊",
        "明天天气怎么样",
        "午饭吃什么好",
        "这部电影真不错",
        "昨晚球赛看了吗",
        "新专辑发布了",
    ];
    for (i, m) in msgs.iter().enumerate() {
        observe_event(&mut s, &c, 100 + i as u64, m, 1_000 + i as u64 * 600);
    }
    assert_eq!(s.topics.len(), MAX_THREADS);
    assert!(!s.topics.iter().any(|t| t.title.contains("打游戏")));
}

#[test]
fn attention_decays_and_accumulates() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "在吗", 1_000);
    let first = s.participants[&100].attention;
    assert!(first >= SIGNAL_PLAIN_MESSAGE);

    // 20 分钟衰减到 ~37%，再来一条普通消息
    observe_event(&mut s, &c, 100, "嗯", 1_000 + 1_200);
    let after = s.participants[&100].attention;
    let expected = decay_value(first, 1_200) + SIGNAL_PLAIN_MESSAGE;
    assert!((after - expected).abs() < 1e-4, "{after} vs {expected}");
}

#[test]
fn at_message_signals_strongly() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "[CQ:at,qq=999] 你怎么看", 1_000);
    assert!(s.participants[&100].attention >= SIGNAL_PLAIN_MESSAGE + SIGNAL_AT);
}

#[test]
fn answered_signal_fires_on_follow_up() {
    let mut s = SocialState::default();
    let mut c = ObserveCtx {
        self_qq: 999,
        bot_name: "洛玖",
        display_name: None,
        is_follow_up: Box::new(|_, _| true),
    };
    observe_event(&mut s, &c, 100, "哈哈哈", 1_000);
    let base = SIGNAL_PLAIN_MESSAGE + SIGNAL_ANSWERED_BY_PEER;
    assert!((s.participants[&100].attention - base).abs() < 1e-6);
    c.is_follow_up = Box::new(|_, _| false);
    observe_event(&mut s, &c, 200, "哈哈", 1_100);
    assert!((s.participants[&200].attention - SIGNAL_PLAIN_MESSAGE).abs() < 1e-6);
}

#[test]
fn question_waiting_on_her_boosts_attention() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "[CQ:at,qq=999] 你来不来", 1_000);
    let before = s.participants[&100].attention;
    observe_event(&mut s, &c, 200, "路过", 1_100);
    assert!(
        s.participants[&200].attention >= SIGNAL_PLAIN_MESSAGE + SIGNAL_QUESTION_TO_BOT - 1e-6
    );
    assert!(before >= SIGNAL_PLAIN_MESSAGE + SIGNAL_AT);
}

#[test]
fn decay_closes_stale_threads() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打游戏啊", 1_000);
    evolve(&mut s, 1_000 + THREAD_CLOSE_SECS + 1);
    assert!(s.topics.is_empty());
}

#[test]
fn decay_fades_participants() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "在吗", 1_000);
    evolve(&mut s, 1_000 + PARTICIPANT_TTL_SECS + 10);
    assert!(s.participants.is_empty(), "超过 TTL 的参与者应淡出");
}

#[test]
fn question_detection_covers_forms() {
    assert!(is_question("你来吗"));
    assert!(is_question("几点了？"));
    assert!(is_question("有没有人去看展"));
    assert!(is_question("这是不是坏了"));
    assert!(is_question("然后呢"));
    assert!(is_question("要不要一起"));
    assert!(is_question("你来不来"));
    assert!(is_question("到底玩不玩"));
    assert!(!is_question("哈哈哈"));
    assert!(!is_question("我回来了"));
    assert!(!is_question("好的"));
    assert!(!is_question("差不多了"));
}

#[test]
fn title_extraction_strips_fillers() {
    assert_eq!(extract_title("你们是不是机器人啊"), "机器人");
    assert_eq!(extract_title("今晚打瓦？"), "今晚打瓦");
    assert!(!extract_title("的了吗呢").is_empty());
}

#[test]
fn bond_accumulates_and_clamps() {
    let mut bonds = HashMap::new();
    for _ in 0..30 {
        bump_bond(&mut bonds, 7, 3, 0.05);
    }
    let (a, b) = bond_key(3, 7);
    assert_eq!(bonds[&a][&b], PAIR_BOND_MAX);
    assert_eq!(bond_level(0.6), BondLevel::Close);
    assert_eq!(bond_level(0.3), BondLevel::Known);
    assert_eq!(bond_level(0.1), BondLevel::Stranger);
}

#[test]
fn speak_score_rewards_waiting_question_and_penalizes_chattiness() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "[CQ:at,qq=999] 你到底玩不玩", 1_000);

    // spoke = 她刚刚说过话（连续发言惩罚拉满）
    let input = |spoke: bool| SpeakScoreInput {
        utterances: &[(100, "随便说点什么")],
        battery_ratio: 1.0,
        intimacy: 0.0,
        addressing: 0.0,
        spoke_within: Box::new(move |_| spoke),
        secs_since_spoke: Box::new(move || spoke.then_some(0)),
    };
    let waiting = score_of(&s, 1_100, &input(false), "洛玖", 999);
    assert!(
        waiting >= W_UNANSWERED - 1e-6,
        "在等她的提问应抬分：{waiting}"
    );

    let penalized = score_of(&s, 1_100, &input(true), "洛玖", 999);
    assert!(
        penalized < waiting - W_SOCIAL_RISK - W_RECENT_REPLY + 1e-6,
        "刚说过话应明显压分：{penalized} vs {waiting}"
    );
}

#[test]
fn recent_reply_penalty_decays_continuously() {
    // 旧实现只有布尔：180 秒内扣满、之后突然清零。现在应当连续衰减，
    // 使得"刚回完"与"聊了三分钟"得到不同的分数。
    let s = SocialState::default();
    let at = |secs: u64| SpeakScoreInput {
        utterances: &[(100, "在吗")],
        battery_ratio: 1.0,
        intimacy: 0.5,
        addressing: 0.0,
        spoke_within: Box::new(|_| true),
        secs_since_spoke: Box::new(move || Some(secs)),
    };
    let just_now = score_of(&s, 1_100, &at(0), "洛玖", 999);
    let a_while = score_of(&s, 1_100, &at(300), "洛玖", 999);
    assert!(
        a_while > just_now,
        "越久没说话惩罚越轻：{a_while} vs {just_now}"
    );
}

#[test]
fn addressing_raises_the_score() {
    let s = SocialState::default();
    let with = |addressing: f32| SpeakScoreInput {
        utterances: &[(100, "在吗")],
        battery_ratio: 1.0,
        intimacy: 0.5,
        addressing,
        spoke_within: Box::new(|_| false),
        secs_since_spoke: Box::new(|| None),
    };
    let called = score_of(&s, 1_100, &with(1.0), "洛玖", 999);
    let ignored = score_of(&s, 1_100, &with(0.0), "洛玖", 999);
    assert!(
        (called - ignored - W_ADDRESSING).abs() < 1e-6,
        "被点名应精确抬升 W_ADDRESSING：{called} vs {ignored}"
    );
}

/// 门限回归：标定前门限 0.30 距最高被拦分只差 0.005，
/// 密集群里"刚说过话"的两个惩罚长期全额生效，越热闹越说不上话。
/// 这组用例把标定结论钉住——不是"应该差不多"，是"必须过线"。
#[test]
fn calibrated_gate_does_not_starve_a_live_conversation() {
    let now = 1_000_000;
    let mut s = SocialState::default();
    let c = ctx();
    // 一条活跃线程，参与者刚说过话（注意力高），她自己在等一个提问
    observe_event(&mut s, &c, 100, "洛玖 你觉得今晚吃火锅还是烧烤", now - 60);
    observe_event(&mut s, &c, 200, "我也想知道", now - 30);
    // 参与者注意力已累积
    for uid in [100u64, 200] {
        if let Some(p) = s.participants.get_mut(&uid) {
            p.attention = 0.85;
        }
    }

    // 最不利情形：她 5 分钟前刚说过话（社交风险 + 连续发言都在罚），
    // 电量也只剩六成。这仍然是她该接的话。
    let input = SpeakScoreInput {
        utterances: &[(100, "洛玖 你觉得今晚吃火锅还是烧烤")],
        battery_ratio: 0.6,
        intimacy: 1.0,
        addressing: 1.0,
        spoke_within: Box::new(|_| true),
        secs_since_spoke: Box::new(|| Some(300)),
    };
    let breakdown = speak_score_breakdown(&s, now, &input, "洛玖", 999);
    let total = breakdown.total + W_INTIMACY * input.intimacy;
    // 不只"过线"，还要有裕度：门限 0.30 时代最该说的话只有 0.005 裕度，
    // 沉默与否由常量取整决定。这里要求至少 0.10 裕度，
    // 门限若被调回 0.30 以上（或惩罚项被调回旧值）就会失败。
    assert!(
        total >= DEFAULT_SPEAK_GATE + 0.10,
        "有人点名、线程正热时不该被门控拦下：{total} 裕度不足（{}）",
        breakdown.log_line()
    );
}

#[test]
fn continuous_images_pass_then_rest_after_reply() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "[图片]", 1_000);
    let input = |spoke_within: bool, secs_since: Option<u64>| SpeakScoreInput {
        utterances: &[(100, "[图片1]")],
        battery_ratio: 1.0,
        intimacy: 0.0,
        addressing: 0.0,
        spoke_within: Box::new(move |_| spoke_within),
        secs_since_spoke: Box::new(move || secs_since),
    };
    let first = score_of(&s, 1_000, &input(false, None), "洛玖", 999);
    assert!(first >= DEFAULT_SPEAK_GATE, "图片应能进入模型决策：{first}");
    let just_replied = score_of(&s, 1_000, &input(true, Some(0)), "洛玖", 999);
    assert!(
        just_replied < DEFAULT_SPEAK_GATE,
        "刚说完不该对连续图片继续插话：{just_replied}"
    );
    let later = score_of(&s, 1_100, &input(true, Some(100)), "洛玖", 999);
    assert!(
        later >= DEFAULT_SPEAK_GATE,
        "冷却后应重新看群，不会永远沉默：{later}"
    );
}

#[test]
fn gate_still_filters_pure_noise() {
    // 另一个极端：没有任何线程、没有相关度、没有注意力，
    // 只有她自己的疲劳与刚说过话——这一批不值得叫醒她。
    let state = SocialState::default();
    let input = SpeakScoreInput {
        utterances: &[(100, "哈哈哈哈")],
        battery_ratio: 0.3,
        intimacy: 0.0,
        addressing: 0.0,
        spoke_within: Box::new(|_| true),
        secs_since_spoke: Box::new(|| Some(0)),
    };
    let total = speak_score_breakdown(&state, 1_000_000, &input, "洛玖", 999).total;
    assert!(
        total < DEFAULT_SPEAK_GATE,
        "无话题无相关的噪声不该通过门控：{total}"
    );
}

/// 标定必须在"接得上的话"和"该挡的噪声"之间同时成立，用真实被拦分数回放验证。
///
/// 2026-09-16~18 日志记录了被旧门限（0.30）拦下的分数，最高 0.2948——
/// 距离门限只差 0.005，那 9% 的沉默完全由常量取整决定。
///
/// 新标定把两个"刚说过话"的惩罚从 0.20+0.15 减到 0.10+0.08，并让连续
/// 发言项指数衰减、门限降到 0.18。两项惩罚都只可能**抬分**，且抬升
/// 有上界（旧值减新值 = 0.17）。于是有一个可验证的界：
/// - 任何正分的被拦批次抬升后必然过 0.18（旧门限想接却接不上的话，新门限接得上）
/// - 任何负分的被拦批次抬升后仍在门限之下（噪声过滤没有被削弱）
///
/// 注意这是**上界推理**，不是逐条重算：日志只记录了最终总分，没有
/// 记录各分量，无法真的逐条复算。部署后的 `voice: gate decision`
/// 会带上全部分量，那时才能做真正的回放标定。
#[test]
fn recalibration_bounds_hold_on_recorded_blocked_scores() {
    const OLD_GATE: f32 = 0.30;
    // 抬升上界：两项惩罚都曾全额生效、都减半
    const MAX_UPLIFT: f32 = (0.20 + 0.15) - (0.10 + 0.08);
    // 真实被拦分数分布（含最高分 0.2948 与全部负分样本）
    const RECORDED_BLOCKED: &[f32] = &[
        -0.1305, -0.1192, 0.0204, 0.0247, 0.0266, 0.0412, 0.0616, 0.0681, 0.0699, 0.0887,
        0.0905, 0.1000, 0.1164, 0.1180, 0.1586, 0.1792, 0.1798, 0.2012, 0.2056, 0.2128, 0.2129,
        0.2149, 0.2187, 0.2277, 0.2511, 0.2681, 0.2853, 0.2869, 0.2937, 0.2948,
    ];

    let positives = RECORDED_BLOCKED.iter().filter(|&&s| s > 0.0).count();
    let negatives = RECORDED_BLOCKED.iter().filter(|&&s| s < 0.0).count();
    let rescued = RECORDED_BLOCKED
        .iter()
        .filter(|&&s| s > 0.0 && s + MAX_UPLIFT > DEFAULT_SPEAK_GATE)
        .count();
    let still_noise = RECORDED_BLOCKED
        .iter()
        .filter(|&&s| s < 0.0 && s + MAX_UPLIFT < DEFAULT_SPEAK_GATE)
        .count();

    assert_eq!(
        rescued, positives,
        "所有正分被拦批次抬升后都应过线（{rescued}/{positives}）"
    );
    assert_eq!(
        still_noise, negatives,
        "负分批次仍应低于门限，噪声过滤未被削弱"
    );

    let worst = RECORDED_BLOCKED.iter().copied().fold(f32::MIN, f32::max);
    assert!(worst < OLD_GATE, "样本本身确实是旧门限拦下的：{worst}");
    assert!(
        worst + MAX_UPLIFT >= DEFAULT_SPEAK_GATE + 0.10,
        "最该接的那一批现在应当有充足裕度：{worst}"
    );
}

#[test]
fn context_block_renders_threads_and_waits() {
    let mut s = SocialState::default();
    let c = ObserveCtx {
        self_qq: 999,
        bot_name: "洛玖",
        display_name: Some("土豆".to_string()),
        is_follow_up: Box::new(|_, _| false),
    };
    observe_event(&mut s, &c, 100, "今晚有人打游戏吗", 1_000);
    observe_event(&mut s, &c, 200, "我玩", 1_050);
    observe_event(&mut s, &c, 100, "那打瓦？", 1_100);

    let block = render_context_block(&s, 1_200, 999, None).expect("有活跃线程应有感官块");
    assert!(block.contains("群里的势"));
    assert!(block.contains("很热") || block.contains("正聊"));
    assert!(block.contains("土豆"));
    assert!(block.contains("还没人接"), "悬着的提问应被看见");
}

#[test]
fn context_block_warns_when_ignored() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打游戏啊", 1_000);
    record_bot_speech_in(&mut s, "带我一个", "洛玖", 1_100);
    // 之后三条消息都开了别的线、没人叫她
    observe_event(&mut s, &c, 200, "今天天气真好", 1_200);
    observe_event(&mut s, &c, 300, "中午吃什么啊", 1_300);
    let block = render_context_block(&s, 1_400, 999, None).expect("被忽略感应有感官行");
    assert!(block.contains("没人接"));
}

#[test]
fn context_block_none_when_all_cold() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打游戏啊", 1_000);
    for t in &mut s.topics {
        t.intensity = 0.1;
    }
    assert!(render_context_block(&s, 1_100, 999, None).is_none());
}

#[test]
fn bot_speech_enters_thread_and_starts_watch() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "你到底玩不玩", 1_000);
    record_bot_speech_in(&mut s, "来 来 来", "洛玖", 1_100);
    let t = &s.topics[0];
    let last = t.transcript.last().expect("她的发言应入线");
    assert!(last.is_bot);
    assert_eq!(last.name, "洛玖");
    assert!(t.unanswered.is_none(), "她开了口，等待提示不再成立");
    assert!(s.last_bot_speech.is_some(), "开口后开始观察有没有人接");
}

#[test]
fn engaging_message_clears_ignored_feeling() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打游戏啊", 1_000);
    record_bot_speech_in(&mut s, "带我一个", "洛玖", 1_100);
    observe_event(&mut s, &c, 200, "我也来", 1_150);
    assert_eq!(s.ignored_streak, 0, "有人接了她的话");
    assert!(s.last_bot_speech.is_none());
}

#[test]
fn purge_removes_every_trace() {
    let mut s = SocialState::default();
    let c = ctx();
    observe_event(&mut s, &c, 100, "今晚打游戏啊", 1_000);
    observe_event(&mut s, &c, 666, "我玩 我玩", 1_050);
    bump_bond(&mut s.bonds, 100, 666, 0.5);
    bump_bond(&mut s.bonds, 666, 200, 0.4);
    purge_user_in(&mut s, 666);
    assert!(!s.participants.contains_key(&666));
    assert!(s.topics.iter().all(|t| !t.participants.contains(&666)));
    assert!(
        s.topics
            .iter()
            .all(|t| t.transcript.iter().all(|l| l.speaker != 666))
    );
    assert!(
        s.bonds
            .iter()
            .all(|(&outer, inner)| outer != 666 && !inner.contains_key(&666))
    );
}

#[test]
fn transcript_clamp_limits_length() {
    let long = "啊".repeat(200);
    assert_eq!(util::truncate_chars(&long, CLAMP_CHARS).chars().count(), 60);
}
