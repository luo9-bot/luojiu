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

/// 引用里说话人最多展示的字符数
const QUOTE_SENDER_CHARS: usize = 24;

/// 引用里被引用正文最多展示的字符数
const QUOTE_TEXT_CHARS: usize = 60;

/// 被引用的那条消息：名字与正文已由调用方按当前会话解析好
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct QuotedMessage {
    pub(crate) sender: String,
    pub(crate) text: String,
}

/// 在调用方会话作用域里按消息号查被引用的消息
pub(crate) type QuoteLookup<'a> = &'a dyn Fn(i64) -> Option<QuotedMessage>;

/// 规范化引用里要展示的一段文本：折叠空白、换掉会打断占位符的方括号、限长
fn quote_field(raw: &str, max: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let bracketed = collapsed.replace('[', "［").replace(']', "］");
    crate::util::truncate_with_ellipsis(&bracketed, max)
}

/// 引用段的渲染：认得被引用消息就带上说话人和原文，否则保留形状
fn quoted_fact(id: i64, quotes: QuoteLookup<'_>) -> String {
    let Some(quoted) = quotes(id) else {
        return "[回复]".to_string();
    };
    let sender = quote_field(&quoted.sender, QUOTE_SENDER_CHARS);
    let text = quote_field(&quoted.text, QUOTE_TEXT_CHARS);
    if text.is_empty() {
        "[回复]".to_string()
    } else if sender.is_empty() {
        format!("[回复：{text}]")
    } else {
        format!("[回复 {sender}：{text}]")
    }
}

/// reply 段的 id 可能被适配器给成数字或字符串
fn reply_message_id(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|raw| raw.parse::<i64>().ok()))
}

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
/// 图片本身是对话内容（多模态模型直接阅读），不在这里当噪声剥掉。
const PLACEHOLDER_PREFIXES: &[&str] = &[
    "语音", "视频", "文件", "聊天记录", "卡片", "表情", "回复", "骰子", "猜拳", "戳一戳",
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
fn segment_fact(
    segment: &Segment,
    lookup: &dyn Fn(u64) -> Option<String>,
    quotes: QuoteLookup<'_>,
) -> String {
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
        "reply" => segment
            .data
            .get("id")
            .and_then(reply_message_id)
            .map(|id| quoted_fact(id, quotes))
            .unwrap_or_else(|| "[回复]".to_string()),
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
            render_segments(&from_cq(content), lookup, quotes)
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
        Some(name) => format!(
            "[文件「{}」]",
            crate::util::truncate_with_ellipsis(&name, FILE_NAME_CHARS)
        ),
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
fn render_segments(
    segments: &[Segment],
    lookup: &dyn Fn(u64) -> Option<String>,
    quotes: QuoteLookup<'_>,
) -> String {
    let mut out = String::new();
    for segment in segments {
        out.push_str(&segment_fact(segment, lookup, quotes));
    }
    out
}

/// 去掉非图片形状占位符后的正文
///
/// 纯语音、纯表情等只有形状没有正文的消息是社交出席，但不携带话题信息；
/// 图片本身是对话内容，保留 `[图片]` 参与话题与门控，由多模态模型直接阅读。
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
pub(crate) fn normalize(
    raw: &str,
    lookup: &dyn Fn(u64) -> Option<String>,
    quotes: QuoteLookup<'_>,
) -> String {
    perceive(raw, lookup, quotes)
}

/// 存储与统计用的简述：不查人名档案，`@` 只留号码
///
/// 工作记忆、留档、社会世界模型与回复效果观察拿到的都是这一份。这些调用点
/// 在 1ms 主循环里，查 `person_info` 是磁盘查询，不能在那一拍上做；所以把
/// "认不出是谁"写成 `@QQ号`，而不是 `@QQ号（你不认识这个人）`——后者一旦
/// 落进记忆，她认识了对方之后也还留着。
pub(crate) fn brief(raw: &str, quotes: QuoteLookup<'_>) -> String {
    perceive(raw, &|qq| Some(format!("QQ{qq}")), quotes)
}

/// 两条出口共用的转写流水线
fn perceive(
    raw: &str,
    lookup: &dyn Fn(u64) -> Option<String>,
    quotes: QuoteLookup<'_>,
) -> String {
    let segments = from_cq(&unwrap_markdown(raw));
    let rendered = render_segments(&segments, lookup, quotes);
    let plain = strip_markup(&rendered);
    // 压掉多余空白（markdown 换行很多，但一句话不需要那么多行）
    let collapsed: String = plain
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    crate::util::truncate_with_ellipsis(&collapsed, MAX_PERCEIVED_CHARS)
}

#[cfg(test)]
mod tests;
