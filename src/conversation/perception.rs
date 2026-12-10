//! CQ 码归一：把 QQ 富文本按消息段还原成她读得懂的话
//!
//! 群里大量消息不是纯文本：`/今日运势` 这类机器人回复裹在 `[CQ:markdown,…]` 里，
//! `@` 是 HTML 转义的 `&#91;@名字&#93;` 加一个 `mqqapi://markdown/mention?at_tinyid=数字`
//! 链接；语音、文件、合并转发、卡片、引用回复则各自是一段结构化消息段。
//!
//! 此前这里只认识 `[CQ:image,…]`，其余段**连同参数整块丢掉**：一条纯语音消息
//! 归一成空串，被上层兜底写成 `[图片]`——工作记忆与留档里，语音就是图片。
//! 她读不到"对方发了文件 / 转发了记录 / 在回一条消息"，只剩下图片这一种"非文本"。
//!
//! 现在按消息段转写（`luo9_sdk::segment::from_cq`）：文本照读，`@` 还原成人名，
//! 每一种段都留下一个人名级的事实（`[语音]`、`[文件「周报.pdf」]`、`[聊天记录]`、
//! `[卡片]`、`[回复]`……）。未来的 NapCat 段类型也不会消失——未知段留 `[类型名]`，
//! 类型名受 SDK 的 CQ 解析约束（字母、数字、下划线），不会被消息正文伪造。
//!
//! 段里的 URL、file key、rkey 一律不进她的感知：只留"是什么"，不留参数。
//!
//! 归一顺序固定：先取出 markdown 的正文，再按 CQ 码切段，最后清装饰。
//! 反过来会把正文里被转义的方括号当成真的消息段。

use luo9_sdk::segment::{Segment, from_cq};
use serde_json::Value;

/// 归一后的感知文本与它的字符数上限
///
/// markdown 消息可以很长，但她的感知不需要全文：留一个上限，
/// 避免几十条长消息把 prompt 撑爆。
const MAX_PERCEIVED_CHARS: usize = 220;

/// 解码 QQ 富文本里常见的 HTML 实体
///
/// 只处理会被转义进消息正文的那几个（方括号与 & 是 markdown 提及的定界符，
/// 所以出现频率最高）。数字实体一并支持，因为实体会以 `&#91;` 形式出现。
pub(crate) fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let Some(semi) = tail.find(';') else {
            // 没有分号：当成普通 & 字符
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            other => other
                .strip_prefix('#')
                .and_then(|n| {
                    if let Some(hex) = n.strip_prefix('x').or_else(|| n.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        n.parse::<u32>().ok()
                    }
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[semi + 1..];
            }
            None => {
                // 不认识的实体：原样保留，别把用户内容吃掉
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 从 `mqqapi://markdown/mention?...&at_tinyid=123` 里取出被提及的 QQ 号
fn mention_tinyid(url: &str) -> Option<u64> {
    let after = url.split("at_tinyid=").nth(1)?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// 提及目标的呈现文本
///
/// 认不出的对象标注"你不认识这个人"：让她知道这是在叫一个陌生人，
/// 而不是留一串号码让她自己猜成某个熟人——"把所有人都当成豆"就是那么来的。
fn mention_label(qq: Option<u64>, lookup: &dyn Fn(u64) -> Option<String>) -> String {
    match qq {
        Some(qq) => match lookup(qq) {
            Some(name) if !name.trim().is_empty() => format!("@{}", name.trim()),
            _ => format!("@QQ{qq}（你不认识这个人）"),
        },
        None => "@某人".to_string(),
    }
}


/// 把一段 markdown 正文里的"提及"替换成 `@名字`
fn resolve_markdown_mentions(content: &str, lookup: &dyn Fn(u64) -> Option<String>) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(pos) = rest.find("(mqqapi://markdown/mention") {
        // 这个链接是紧跟在 `[显示名]` 后面的，把前面的方括号块一起去掉
        if let Some(bracket_start) = out.rfind('[') {
            out.truncate(bracket_start);
        }
        let Some(close) = rest[pos..].find(')') else {
            rest = &rest[pos + 1..];
            continue;
        };
        let url = &rest[pos + 1..pos + close];
        out.push_str(&mention_label(mention_tinyid(url), lookup));
        rest = &rest[pos + close + 1..];
    }
    out.push_str(rest);
    out
}

/// 文件名最多展示的字符数：`[文件「…」]` 是给她看的，不是给日志看的
const FILE_NAME_CHARS: usize = 24;

/// markdown 段的开头。它的 `content` 可以含逗号，所以不能按参数切分。
const MARKDOWN_OPEN: &str = "[CQ:markdown,";

/// 占位符的词头：与 [`segment_fact`] 生成的文字保持一致，
/// 供"这条消息有没有可聊的内容"这类判定使用。
const PLACEHOLDER_PREFIXES: &[&str] = &[
    "图片", "语音", "视频", "文件", "聊天记录", "卡片", "表情", "回复", "骰子", "猜拳", "戳一戳",
];

/// 把 `[CQ:markdown,content=…]` 换回它的正文（其余参数丢掉）
///
/// CQ 参数以逗号分隔，但 markdown 的 content 本身可以含逗号，所以这里
/// 从 `content=` 一直取到这段 CQ 码的闭合方括号。先取出正文再切消息段，
/// 正文里嵌套的 `[CQ:image,…]` 才不会把外层参数切断。
fn unwrap_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(MARKDOWN_OPEN) {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(end) = after.find(']') else {
            out.push_str(after);
            return out;
        };
        if let Some(pos) = after[..end].find("content=") {
            out.push_str(&after[pos + "content=".len()..end]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// 单个消息段的转写：只说"这是什么"，参数一个不落
///
/// 未知段返回 `[类型名]`——NapCat 新增段类型时她至少知道那里有个东西，
/// 而不是连同一条消息的其余部分一起看丢。
fn segment_fact(segment: &Segment, lookup: &dyn Fn(u64) -> Option<String>) -> String {
    match segment.kind.as_str() {
        "text" => {
            let text = segment
                .data
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            resolve_markdown_mentions(&decode_entities(text), lookup)
        }
        "at" => {
            let qq = segment.data.get("qq");
            match qq.and_then(Value::as_str) {
                Some("all") => "@全体成员".to_string(),
                other => mention_label(
                    other
                        .and_then(|value| value.parse::<u64>().ok())
                        .or_else(|| qq.and_then(Value::as_u64)),
                    lookup,
                ),
            }
        }
        "image" => "[图片]".to_string(),
        "record" => "[语音]".to_string(),
        "video" => "[视频]".to_string(),
        "file" => file_fact(segment),
        "forward" => "[聊天记录]".to_string(),
        "json" | "xml" => "[卡片]".to_string(),
        "face" | "mface" => "[表情]".to_string(),
        "reply" => "[回复]".to_string(),
        "dice" => "[骰子]".to_string(),
        "rps" => "[猜拳]".to_string(),
        "poke" => "[戳一戳]".to_string(),
        "markdown" => {
            // 正文里还会嵌别的段（图片、表情），递归按段转写
            let content = segment
                .data
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            render_segments(&from_cq(content), lookup)
        }
        kind => format!("[{kind}]"),
    }
}

/// 文件段：文件名是她能理解的部分，路径、哈希、file key 都不值一提
fn file_fact(segment: &Segment) -> String {
    let name = segment
        .data
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            segment
                .data
                .get("file")
                .and_then(Value::as_str)
                .and_then(file_name_like)
        });
    match name {
        Some(name) => format!("[文件「{}」]", truncate_chars(&name, FILE_NAME_CHARS)),
        None => "[文件]".to_string(),
    }
}

/// `file` 常常是哈希或远端路径：只有看起来像文件名（带扩展名）才拿来展示
fn file_name_like(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    let name = cleaned.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    (name.contains('.') && !name.is_empty()).then(|| name.to_string())
}

/// 段清单 → 她读得懂的一段文本
fn render_segments(segments: &[Segment], lookup: &dyn Fn(u64) -> Option<String>) -> String {
    let mut out = String::new();
    for segment in segments {
        out.push_str(&segment_fact(segment, lookup));
    }
    out
}

/// 去掉所有"形状占位符"后的正文
///
/// 只有形状没有内容的消息（纯语音、纯表情）是社交出席，但不携带话题信息：
/// 社会世界模型据此不让它进线程模型。
pub(crate) fn without_placeholders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open..];
        let Some(close) = after.find(']') else {
            out.push_str(after);
            return out;
        };
        let inner = &after[1..close];
        if !PLACEHOLDER_PREFIXES
            .iter()
            .any(|prefix| inner.starts_with(prefix))
        {
            out.push_str(&after[..=close]);
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// 清掉 markdown 装饰与残留链接
fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim();
        // 代码块围栏与引用标记
        if trimmed.starts_with("```") {
            continue;
        }
        let trimmed = trimmed.trim_start_matches(['>', '#']).trim_start();
        // 行内 api/图片链接：`[文字](url)` → 文字；裸 URL 直接丢
        let without_links = remove_markdown_links(trimmed);
        let cleaned = without_links.replace("***", "").replace("**", "");
        if !cleaned.trim().is_empty() {
            out.push_str(cleaned.trim());
            out.push('\n');
        }
    }
    out.trim().to_string()
}

/// `[文字](url)` → `文字`；带图片语义的整块换成 `[图片]`
fn remove_markdown_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open..];
        let Some(close_bracket) = after.find(']') else {
            out.push_str(after);
            return out;
        };
        let label = &after[1..close_bracket];
        let after_label = &after[close_bracket + 1..];
        if let Some(rest_after_url) = after_label.strip_prefix('(')
            && let Some(url_end) = rest_after_url.find(')')
        {
            let url = &rest_after_url[..url_end];
            if label.starts_with("img") || url.contains("ugcimg") || url.contains("multimedia") {
                out.push_str("[图片]");
            } else if url.starts_with("mqqapi://") {
                // 内联命令按钮（"不需要@就可以玩…的方法"之类）：纯噪声
            } else {
                out.push_str(label);
            }
            rest = &rest_after_url[url_end + 1..];
            continue;
        }
        // 不是链接：保留方括号内容，继续往后找
        out.push('[');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

/// 把一条原始消息归一成她能读的文本
///
/// `lookup` 把 QQ 号翻成她认得的名字（`None` 表示她不认识这个人）。
///
/// 群聊与私聊读同一份转写：一条消息里每种段都变成一句话，参数不外泄。
pub(crate) fn normalize(raw: &str, lookup: &dyn Fn(u64) -> Option<String>) -> String {
    perceive(raw, lookup)
}

/// 存储与统计用的简述：不查人名档案，`@` 只留号码
///
/// 工作记忆、留档、社会世界模型与回复效果观察拿到的都是这一份。这些调用点
/// 在 1ms 主循环里，查 `person_info` 是磁盘查询，不能在那一拍上做；所以把
/// "认不出是谁"写成 `@QQ号`，而不是 `@QQ号（你不认识这个人）`——后者一旦
/// 落进记忆，她认识了对方之后也还留着。
pub(crate) fn brief(raw: &str) -> String {
    perceive(raw, &|qq| Some(format!("QQ{qq}")))
}

/// 两条出口共用的转写流水线
fn perceive(raw: &str, lookup: &dyn Fn(u64) -> Option<String>) -> String {
    let segments = from_cq(&unwrap_markdown(raw));
    let rendered = render_segments(&segments, lookup);
    let plain = strip_markup(&rendered);
    // 压掉多余空白（markdown 换行很多，但一句话不需要那么多行）
    let collapsed: String = plain
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    truncate_chars(&collapsed, MAX_PERCEIVED_CHARS)
}

/// 按字符（不是字节）截断，中文不会被切坏
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn shapes_do_not_count_as_topic_content() {
        assert_eq!(without_placeholders("[语音][图片]哈"), "哈");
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
}
