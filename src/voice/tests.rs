use super::*;
use super::guard::{clean_voice_reply, guard_voice_reply};

const TOOLS: &[&str] = &["query_memory", "send_sticker", "finish", "plan_next", "say"];

#[test]
fn strips_wrapping_quotes() {
    assert_eq!(clean_voice_reply("“你好呀”", "洛玖"), "你好呀");
    assert_eq!(clean_voice_reply("\"嗯\"", "洛玖"), "嗯");
}

#[test]
fn strips_name_prefix() {
    assert_eq!(clean_voice_reply("洛玖：来啦", "洛玖"), "来啦");
    assert_eq!(clean_voice_reply("来啦", "洛玖"), "来啦");
}

#[test]
fn keeps_inner_quotes() {
    assert_eq!(
        clean_voice_reply("他说“好”就“好”吧", "洛玖"),
        "他说“好”就“好”吧"
    );
}

#[test]
fn guard_blocks_leaked_finish() {
    // 真实泄漏案例：finish 被当文字输出
    assert_eq!(guard_voice_reply("finish", "洛玖", TOOLS), None);
    assert_eq!(
        guard_voice_reply(
            "finish(reason: 群里就是在玩表情和梗，我没啥要接的，不用凑上去）",
            "洛玖",
            TOOLS
        ),
        None
    );
    // 引号包裹的 finish：剥引号后暴露
    assert_eq!(guard_voice_reply("“finish”", "洛玖", TOOLS), None);
}

#[test]
fn guard_blocks_transcribed_echo() {
    assert_eq!(
        guard_voice_reply("土豆：[土豆 15:16] “finish”", "洛玖", TOOLS),
        None
    );
}

#[test]
fn guard_drops_only_the_echo_segment() {
    // 转写复读是分段污染：正常段保留，复读段剔掉
    let reply =
        "这你也学|^|土豆：[土豆 15:16] “finish”|^|你突然发个finish 干什么 我这不是才说过吗";
    assert_eq!(
        guard_voice_reply(reply, "洛玖", TOOLS),
        Some("这你也学|^|你突然发个finish 干什么 我这不是才说过吗".to_string())
    );
}

#[test]
fn guard_strips_raw_markup_and_blocks_tag_only_reply() {
    assert_eq!(
        guard_voice_reply(
            "<img src=\"https://api.silot.cn/api/qsign/image/other.php\" />",
            "洛玖",
            TOOLS
        ),
        None
    );
    assert_eq!(
        guard_voice_reply("看这个<img src=\"https://x/y.png\" />", "洛玖", TOOLS),
        Some("看这个".to_string())
    );
    assert_eq!(
        guard_voice_reply("[CQ:at,qq=all] 来", "洛玖", TOOLS),
        Some("来".to_string())
    );
}

#[test]
fn guard_keeps_normal_speech() {
    // "finish" 出现在句中是正常聊天，不拦
    assert_eq!(
        guard_voice_reply("你突然发个finish 干什么", "洛玖", TOOLS),
        Some("你突然发个finish 干什么".to_string())
    );
}

#[test]
fn wake_plain_text_is_not_sent_as_speech() {
    assert!(matches!(
        wake_action_from_decision(
            None,
            &Utterance::Say("今天你都没来找我".to_string()),
            "洛玖"
        ),
        WakeAction::Silent
    ));
}

#[test]
fn wake_leaked_tool_text_is_treated_as_silence() {
    let captured = Some(WakeAction::Speak {
        text: "finish".to_string(),
        reply_to: None,
    });
    assert!(matches!(
        wake_action_from_decision(
            captured,
            &Utterance::Silent(SilenceCause::Chose),
            "洛玖"
        ),
        WakeAction::Silent
    ));
}

#[test]
fn wake_say_tool_overrides_silent_result() {
    let captured = Some(WakeAction::Speak {
        text: "在呢".to_string(),
        reply_to: Some(42),
    });
    match wake_action_from_decision(
        captured,
        &Utterance::Silent(SilenceCause::Chose),
        "洛玖",
    ) {
        WakeAction::Speak { text, reply_to } => {
            assert_eq!(text, "在呢");
            assert_eq!(reply_to, Some(42));
        }
        WakeAction::Silent => panic!("say 工具捕获的发言不应丢失"),
    }
}

#[test]
fn guard_rejects_whole_turn_when_one_segment_leaks_a_tool_call() {
    // 真实泄漏案例（2026-09-17 11:13:20）：模型把 `say 内容` 当正文夹在中间。
    // 工具泄漏是整轮污染——不能只剔坏段，把剩下的半句内心独白发出去。
    let reply = "然后呢?你要干嘛|^|say 内容|^|那个人机的梗玩过好几轮了 我这回不想接";
    assert_eq!(guard_voice_reply(reply, "洛玖", TOOLS), None);

    // 真实泄漏案例（2026-09-16 08:41:27）：工具名后面直接粘中文
    assert_eq!(
        guard_voice_reply(
            "finish那个@的号不是我，神签的事跟我没关系，刚说过话就别急着插嘴了",
            "洛玖",
            TOOLS
        ),
        None
    );
}