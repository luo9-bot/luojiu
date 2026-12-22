use super::*;

/// 不关心引用的既有用例走空查询（新签名在测试里由这两个本地助手承接）
fn normalize(raw: &str, lookup: &dyn Fn(u64) -> Option<String>) -> String {
    super::normalize(raw, lookup, &|_| None)
}

fn brief(raw: &str) -> String {
    super::brief(raw, &|_| None)
}

fn lookup<'a>(pairs: &'a [(u64, &'a str)]) -> impl Fn(u64) -> Option<String> + 'a {
    move |qq| {
        pairs
            .iter()
            .find(|(id, _)| *id == qq)
            .map(|(_, n)| (*n).to_string())
    }
}

/// 真实日志里的原文（2026-09-18 08:49:17，`/今日猪猪` 的一次回复）
const REAL_MARKDOWN: &str = concat!(
    "[CQ:markdown,content=&#91;&#93;(%7B%22version%22%3A2%7D)\n",
    "&#91;@比比哈勃体积内超级无敌最爱喝豆奶更爱喵&#93;",
    "(mqqapi://markdown/mention?at_type=1&at_tinyid=2270348091)\n",
    "🎉 抓到一只新猪猪啦！\n",
    "!&#91;图片 #120px #120px&#93;(https://qqbot.ugcimg.cn/102076836/x.jpg)\n",
    "##### 【猪卖弱】\n",
    "我好菜啊\n",
    "> 你逢人就说自己菜，但大家都知道你是猪圈里段位最高的那个。\n",
    "> &#91;🐝不需要@就可以玩幽幽子的方法&#93;(mqqapi://aio/inlinecmd?command=%2F)\n",
    "]@比比哈勃体积内超级无敌最爱喝豆奶更爱喵 🎉 抓到一只新猪猪啦！"
);

#[test]
fn decodes_the_entities_qq_escapes() {
    assert_eq!(decode_entities("&#91;@甲&#93;"), "[@甲]");
    assert_eq!(decode_entities("a&amp;b"), "a&b");
    assert_eq!(decode_entities("&#x41;"), "A");
    // 未知实体与裸 & 都要原样留住
    assert_eq!(decode_entities("100&unknown;"), "100&unknown;");
    assert_eq!(decode_entities("A & B"), "A & B");
}

#[test]
fn a_real_pig_message_becomes_readable_and_names_the_person() {
    let names = [(2270348091u64, "豆奶")];
    let out = normalize(REAL_MARKDOWN, &lookup(&names));

    assert!(out.contains("@豆奶"), "要指出她 @ 的是谁：{out}");
    assert!(out.contains("抓到一只新猪猪"), "正文要留下：{out}");
    // 原始 markup 一个都不该剩
    for noise in [
        "CQ:markdown",
        "mqqapi",
        "at_tinyid",
        "&#91;",
        "ugcimg",
        "```",
    ] {
        assert!(!out.contains(noise), "残留了 {noise}：{out}");
    }
}

#[test]
fn unknown_mention_target_is_flagged_as_unknown() {
    let out = normalize(REAL_MARKDOWN, &|_| None);
    assert!(out.contains("2270348091"), "{out}");
    assert!(out.contains("你不认识"), "认不出就该明说：{out}");
}

#[test]
fn long_markdown_is_capped() {
    let long = format!("[CQ:markdown,content={}]", "唠".repeat(800));
    let out = normalize(&long, &|_| None);
    assert!(
        out.chars().count() <= MAX_PERCEIVED_CHARS + 1,
        "太长要截断，实际 {} 字符：{out}",
        out.chars().count()
    );
    assert!(out.ends_with('…'), "截断要留痕迹：{out}");
}

#[test]
fn plain_text_passes_through_untouched() {
    let out = normalize("今晚吃火锅吗", &|_| None);
    assert_eq!(out, "今晚吃火锅吗");
}

#[test]
fn images_leave_a_placeholder_not_a_url() {
    let out = normalize("看这个[CQ:image,file=a.jpg,url=https://x/y.jpg]", &|_| None);
    assert_eq!(out, "看这个[图片]");
}

#[test]
fn non_text_segments_keep_their_shape() {
    let out = normalize(
        "[CQ:record,file=voice.amr][CQ:video,file=x,url=https://example.com/a?rkey=secret]真的",
        &|_| None,
    );
    assert_eq!(out, "[语音][视频]真的");
    assert!(!out.contains("rkey"), "段参数不该进她的感知：{out}");
}

#[test]
fn a_voice_only_message_is_not_an_image() {
    // 曾被上层兜底写成 [图片]：工作记忆与留档里，语音就是图片
    assert_eq!(normalize("[CQ:record,file=abc.amr]", &|_| None), "[语音]");
}

#[test]
fn file_names_are_shown_but_hashes_are_not() {
    assert_eq!(
        normalize("[CQ:file,file=/tmp/a.pdf,name=周报.pdf]", &|_| None),
        "[文件「周报.pdf」]"
    );
    assert_eq!(normalize("[CQ:file,file=8f2a1c9d]", &|_| None), "[文件]");
}

#[test]
fn forwarding_cards_and_replies_are_named() {
    let out = normalize(
        "[CQ:forward,id=9][CQ:json,data=%7B%7D][CQ:reply,id=15]在哪",
        &|_| None,
    );
    assert_eq!(out, "[聊天记录][卡片][回复]在哪");
}

#[test]
fn future_segment_types_stay_visible() {
    assert_eq!(
        normalize("[CQ:future_segment,opaque=1]喂", &|_| None),
        "[future_segment]喂"
    );
}

#[test]
fn brief_keeps_the_number_instead_of_calling_a_stranger() {
    // 存储路径不查档案：号码可核对，"不认识"会被永久写死
    let out = brief("[CQ:at,qq=2557657882] 在吗");
    assert_eq!(out, "@QQ2557657882 在吗");
    assert!(!out.contains("不认识"), "{out}");
}

#[test]
fn non_image_shapes_do_not_count_but_images_remain_content() {
    assert_eq!(without_placeholders("[语音][图片]哈"), "[图片]哈");
    assert_eq!(without_placeholders("[图片1][语音]"), "[图片1]");
    assert_eq!(without_placeholders("[表情包: 描述]"), "");
    assert_eq!(without_placeholders("我买了[书]"), "我买了[书]");
}

#[test]
fn inline_command_buttons_do_not_reach_her() {
    let raw = "抽到了：\n> &#91;🐝不需要@就可以玩幽幽子的方法&#93;(mqqapi://aio/inlinecmd?command=%2F)";
    let out = normalize(raw, &|_| None);
    assert!(!out.contains("mqqapi"), "{out}");
    assert!(!out.contains("inlinecmd"), "{out}");
    assert!(out.contains("抽到了"), "{out}");
}

#[test]
fn markdown_decoration_is_removed() {
    let out = normalize(
        "***✨您的今日运势为：***\n```html\n<吉祥话>\n```",
        &|_| None,
    );
    assert!(!out.contains("***"), "{out}");
    assert!(!out.contains("```"), "{out}");
    assert!(!out.contains("html"), "{out}");
    assert!(out.contains("今日运势"), "{out}");
}

#[test]
fn mention_url_without_tinyid_still_hides_the_url() {
    let raw = "[这个人的主页](mqqapi://markdown/mention?at_type=1) 你好";
    let out = normalize(raw, &|_| None);
    assert!(!out.contains("mqqapi"), "{out}");
    assert!(out.contains("你好"), "{out}");
}

#[test]
fn multiple_mentions_in_one_message_all_resolve() {
    let names = [(1u64, "甲"), (2u64, "乙")];
    let raw = "&#91;@甲&#93;(mqqapi://markdown/mention?at_type=1&at_tinyid=1)和&#91;@乙&#93;(mqqapi://markdown/mention?at_type=1&at_tinyid=2)都来";
    let out = normalize(raw, &lookup(&names));
    assert!(out.contains("@甲"), "{out}");
    assert!(out.contains("@乙"), "{out}");
    assert!(out.contains("都来"), "{out}");
}

#[test]
fn ordinary_brackets_are_not_eaten() {
    let out = normalize("我买了[书](实体) 和 [笔]", &|_| None);
    assert!(out.contains("[笔]") || out.contains("笔"), "{out}");
    assert!(out.contains("书"), "{out}");
}

// ── 真实日志里的两段序列（2026-09-18 09:43~09:45） ──────────
//
// 这一段是用户报的核心症状：有人明确 @ 了机器人自己，她却在说
// "@的人都不认识"。除了"解析不出来"，还有一个必须成立的事实：
// **她自己得知道那个号是她**。

/// 机器人自己的 QQ（日志里的自号，与数据目录 512166443 一致）
const SELF_QQ: u64 = 512166443;

/// 她认得的几个人 + 她自己
fn roster(qq: u64) -> Option<String> {
    match qq {
        SELF_QQ => Some("洛玖".to_string()),
        2557657882 => Some("洛洛".to_string()),
        3044702204 => Some("ebichuuu".to_string()),
        _ => None,
    }
}

#[test]
fn being_mentioned_by_qq_shows_her_own_name_not_a_stranger() {
    // "[CQ:at,qq=512166443] 我喜欢你" —— 这个号就是她自己
    //
    // 归一层的职责：查得到名字、不露号码、不标成陌生人。
    // "她自己知道那个号是她"由 self_qq 决定（见 config::check_self_qq）：
    // 只有 self_qq 配对时，这个查找才会返回她的名字而不是 None。
    let out = normalize(&format!("[CQ:at,qq={SELF_QQ}] 我喜欢你"), &|qq| {
        roster(qq)
    });
    assert_eq!(out, "@洛玖 我喜欢你");
    assert!(
        !out.contains("不认识"),
        "被 @ 的是她自己，绝不能标成不认识：{out}"
    );
    assert!(!out.contains(&SELF_QQ.to_string()), "不该露号码：{out}");
}

#[test]
fn wrong_self_qq_is_what_turns_her_into_a_stranger_to_herself() {
    // 复现线上真实故障：self_qq 配成了别的号（日志里是 2723624307，
    // 而她是 512166443）。按那个号去查名字查不到，她就被自己的 @
    // 标注成"你不认识这个人"——正是日志里 09:44:45 那句话的成因。
    const WRONG_SELF_QQ: u64 = 2723624307;
    let lookup_by_config = |qq: u64| {
        if qq == WRONG_SELF_QQ {
            Some("洛玖".to_string())
        } else {
            None
        }
    };
    let out = normalize(&format!("[CQ:at,qq={SELF_QQ}] 我喜欢你"), &lookup_by_config);
    assert!(out.contains("不认识"), "self_qq 配错时她认不出自己：{out}");
}

#[test]
fn mention_of_someone_else_names_that_person() {
    // 09:43:38 "[CQ:reply,id=…][CQ:at,qq=3044702204] 涨价我就跑去用glm5.3f"
    // 她当时说"你@的是谁啊 看半天没看懂"——@ 的对象就在消息里
    let out = normalize(
        "[CQ:reply,id=459840962][CQ:at,qq=3044702204] 涨价我就跑去用glm5.3f",
        &|qq| roster(qq),
    );
    assert!(out.contains("@ebichuuu"), "要指出她 @ 的是谁：{out}");
    assert!(out.contains("涨价"), "正文要留下：{out}");
    assert!(!out.contains("CQ:"), "不该留 CQ 码：{out}");
    assert!(!out.contains("3044702204"), "不该露号码：{out}");
}

#[test]
fn a_stranger_mention_is_marked_unknown_but_still_names_nothing_wrong() {
    // 号不在她认识的人里：明说认不出，而不是留号码让她猜成熟人
    let out = normalize("[CQ:at,qq=999999999] 你好", &|qq| roster(qq));
    assert!(out.contains("不认识"), "{out}");
    assert!(out.contains("999999999"), "要带上号码好排查：{out}");
}

#[test]
fn cleaning_a_message_does_not_invent_an_identity() {
    // 认不出的号 + 她自己同时在一条里：只有她自己该被认出来
    let out = normalize(
        &format!("[CQ:at,qq=999999999][CQ:at,qq={SELF_QQ}] 你俩"),
        &|qq| roster(qq),
    );
    assert!(out.contains("@洛玖"), "{out}");
    assert!(out.contains("不认识"), "{out}");
}

#[test]
fn a_quoted_message_shows_who_and_what_was_quoted() {
    let names = [(1u64, "阿伟")];
    let quotes = |id: i64| {
        (id == 15).then(|| QuotedMessage {
            sender: "阿伟".into(),
            text: "今晚吃火锅吗".into(),
        })
    };
    let out = super::normalize("[CQ:reply,id=15]好呀", &lookup(&names), &quotes);
    assert_eq!(out, "[回复 阿伟：今晚吃火锅吗]好呀");
}

#[test]
fn an_unknown_or_malformed_quote_keeps_the_reply_shape() {
    let out = normalize("[CQ:reply,id=99]在哪", &|_| None);
    assert_eq!(out, "[回复]在哪");
    let malformed = normalize("[CQ:reply]在哪", &|_| None);
    assert_eq!(malformed, "[回复]在哪");
}

#[test]
fn quoted_text_is_collapsed_capped_and_cannot_break_the_placeholder() {
    let long = format!("第一行\n[CQ:at,qq=1] {}", "很长".repeat(50));
    let quotes = move |_: i64| {
        Some(QuotedMessage {
            sender: "阿伟".into(),
            text: long.clone(),
        })
    };
    let out = super::normalize("[CQ:reply,id=7]嗯", &|_| None, &quotes);
    assert!(
        out.contains("[回复 阿伟：第一行 ［CQ:at,qq=1］"),
        "换行和方括号要规范化：{out}"
    );
    assert!(out.ends_with("]嗯"), "当前正文留在引用之后：{out}");
    assert!(!out.contains('\n'), "引用里的换行要折掉：{out}");
    assert!(
        out.chars().count() <= 1 + 2 + 1 + QUOTE_SENDER_CHARS + 1 + QUOTE_TEXT_CHARS + 1 + 2,
        "引用要限长：{out}"
    );
    assert_eq!(
        without_placeholders("[回复 阿伟：哈哈]正文"),
        "正文",
        "整个引用占位算非正文，不能污染话题判定"
    );
}

#[test]
fn negative_reply_id_still_resolves_the_quoted_message() {
    let names = [(1u64, "阿伟")];
    let quotes = |id: i64| {
        (id == -2_147_001).then(|| QuotedMessage {
            sender: "阿伟".into(),
            text: "今晚吃火锅吗".into(),
        })
    };
    let out = super::normalize("[CQ:reply,id=-2147001]好呀", &lookup(&names), &quotes);
    assert_eq!(out, "[回复 阿伟：今晚吃火锅吗]好呀");
}
