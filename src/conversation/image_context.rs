//! 最近看过的图：把“我发的那张图”接到眼前这一张
//!
//! 图片描述只在它到达的那一轮最清楚：批次里的 `[图片: …]` 是当前消息，
//! 群历史只留最近 10 行，旧图很快滑出窗口。有人过一会儿说“我发的那张图”，
//! 模型手里没有“那张”的锚点，就可能从长期记忆里抓一张无关的图来顶替。
//!
//! 这里给每个会话留一小份最近图片台账（只在内存、最多 8 条、30 分钟过期）。
//! 当本轮有人用指代说法提到图时，在她的提示里补一行第二人称体验：
//! 那指的是谁在多久前发的哪张图；最近真的没有图时，也明确说没有。
//! 不调用模型、不写盘、不碰 1ms 主循环。

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

use crate::util::MutexExt;

/// 一张图在“最近”里的有效期
pub(crate) const IMAGE_CONTEXT_TTL_MS: u64 = 30 * 60 * 1000;
/// 每个会话最多记几张
const MAX_IMAGES_PER_SCOPE: usize = 8;
/// 5 秒内同一个人同一描述只记一次（巡检与正常批次可能重复感知）
const DEDUP_WINDOW_MS: u64 = 5_000;

/// 指代图片的说法
const IMAGE_REFERENCES: &[&str] = &[
    "这张图",
    "那张图",
    "这个图",
    "那个图",
    "这图片",
    "那图片",
    "这照片",
    "那照片",
    "这截图",
    "那截图",
    "我发的",
    "图里",
    "图上",
    "图片里",
    "照片里",
    "截图里",
    "看图",
    "分析图",
];

/// 把“图”说成自己发的那张的说法
const FIRST_PERSON_MARKERS: &[&str] = &[
    "我发",
    "我那张",
    "我这张",
    "我的图",
];

/// 台账按会话隔离：群聊是一群人共享的，私聊是一对一的
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Scope {
    Group(u64),
    Private(u64),
}

impl Scope {
    fn where_text(self) -> &'static str {
        match self {
            Self::Group(_) => "这个群",
            Self::Private(_) => "你们的私聊",
        }
    }

    fn group_id(self) -> u64 {
        match self {
            Self::Group(group_id) => group_id,
            Self::Private(_) => 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct RecentImage {
    sender: u64,
    at_ms: u64,
    /// 防注入过滤后的描述；没识别出来时为 None
    description: Option<String>,
}

static RECENT_IMAGES: OnceLock<Mutex<HashMap<Scope, VecDeque<RecentImage>>>> = OnceLock::new();

fn store() -> &'static Mutex<HashMap<Scope, VecDeque<RecentImage>>> {
    RECENT_IMAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 记下一批刚到的图片。`image_count` 来自原始消息，识别失败的图也要占位——
/// “有人发过图”本身就是上下文，不能因为没看清就当没发生。
pub(crate) fn remember(
    scope: Scope,
    sender: u64,
    image_count: usize,
    descriptions: &[String],
    at_ms: u64,
) {
    if image_count == 0 {
        return;
    }
    let mut slots: Vec<Option<String>> = descriptions
        .iter()
        .map(|desc| safe_description(desc))
        .collect();
    slots.truncate(image_count);
    slots.resize(image_count, None);

    let mut map = store().lock_recover();
    let entries = map.entry(scope).or_default();
    while entries
        .front()
        .is_some_and(|old| at_ms.saturating_sub(old.at_ms) > IMAGE_CONTEXT_TTL_MS)
    {
        entries.pop_front();
    }
    for description in slots {
        let duplicate = entries.back().is_some_and(|last| {
            last.sender == sender
                && last.description == description
                && at_ms.saturating_sub(last.at_ms) <= DEDUP_WINDOW_MS
        });
        if duplicate {
            continue;
        }
        entries.push_back(RecentImage {
            sender,
            at_ms,
            description,
        });
    }
    while entries.len() > MAX_IMAGES_PER_SCOPE {
        entries.pop_front();
    }
}

fn safe_description(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if crate::anti_injection::check_memory_entry(trimmed).passed {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

/// 本轮消息如果提到“图”，返回一行可以塞进提示的上下文；没提到就不出现。
///
/// `asker` 是这句话的发送者：说“我发的”时只看他自己发的图。
pub(crate) fn context_block(scope: Scope, asker: u64, message: &str, at_ms: u64) -> Option<String> {
    // 只看她自己说的话：VLM 描述里常出现「图里 / 图上」，不能当成有人在指代
    let spoken = strip_image_markers(message);
    if !mentions_image(&spoken) {
        return None;
    }
    let first_person = mentions_own_image(&spoken);
    let mut map = store().lock_recover();
    let entries = map.entry(scope).or_default();
    while entries
        .front()
        .is_some_and(|old| at_ms.saturating_sub(old.at_ms) > IMAGE_CONTEXT_TTL_MS)
    {
        entries.pop_front();
    }
    let picked = pick(entries, asker, first_person, at_ms).cloned();
    if entries.is_empty() {
        map.remove(&scope);
    }

    Some(match picked {
        Some(image) => {
            let name = sender_name(image.sender, scope);
            render(scope, &image, asker, &name, at_ms)
        }
        None if first_person => format!(
            "（关于图：{} 最近半小时没在{}发过图；别把别人的图或更早的记忆当成对方发的）",
            sender_name(asker, scope),
            scope.where_text()
        ),
        None => format!(
            "（关于图：这轮提到了图，但最近半小时{}没有图；别拿更早的记忆顶替）",
            scope.where_text()
        ),
    })
}

/// 去掉 `[图片1: 描述]` / `[图片]` 这类占位，保留发送者真正的文字。
/// 描述里会嵌套 `[照片]` / `[表情包]` 前缀，所以按方括号深度配对。
fn strip_image_markers(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(start) = rest.find("[图片") {
        out.push_str(&rest[..start]);
        let mut depth = 0usize;
        let mut end = None;
        for (idx, ch) in rest[start..].char_indices() {
            match ch {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(idx);
                        break;
                    }
                }
                _ => {}
            }
        }
        match end {
            Some(idx) => rest = &rest[start + idx + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn sender_name(sender: u64, scope: Scope) -> String {
    crate::person_info::get_display_name(sender, scope.group_id())
        .unwrap_or_else(|| "有人".to_string())
}

fn mentions_image(message: &str) -> bool {
    IMAGE_REFERENCES.iter().any(|word| message.contains(*word))
}

fn mentions_own_image(message: &str) -> bool {
    FIRST_PERSON_MARKERS.iter().any(|word| message.contains(*word))
}

fn fresh(image: &RecentImage, at_ms: u64) -> bool {
    at_ms.saturating_sub(image.at_ms) <= IMAGE_CONTEXT_TTL_MS
}

fn pick(
    entries: &VecDeque<RecentImage>,
    asker: u64,
    first_person: bool,
    at_ms: u64,
) -> Option<&RecentImage> {
    if first_person {
        entries
            .iter()
            .rev()
            .find(|image| image.sender == asker && fresh(*image, at_ms))
    } else {
        entries.iter().rev().find(|image| fresh(*image, at_ms))
    }
}

fn render(scope: Scope, image: &RecentImage, asker: u64, sender_name: &str, at_ms: u64) -> String {
    let secs = at_ms.saturating_sub(image.at_ms) / 1000;
    let who = if image.sender == asker {
        "你自己".to_string()
    } else {
        sender_name.to_string()
    };
    let who = if secs < 60 {
        format!("{who}刚刚")
    } else {
        format!("{who} {} 分钟前", secs / 60)
    };
    match &image.description {
        Some(desc) => format!(
            "（关于图：{who}在{}发过一张图——{desc}。这轮说的“图”就是这张）",
            scope.where_text()
        ),
        None => format!(
            "（关于图：{who}在{}发过一张图，但当时没看清内容；别拿更早的记忆当成这张）",
            scope.where_text()
        ),
    }
}

/// 她看到的那一行由调用方拼进 user 提示；这里只给内容，不做发送。
#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sender: u64, at_ms: u64, description: Option<&str>) -> RecentImage {
        RecentImage {
            sender,
            at_ms,
            description: description.map(str::to_owned),
        }
    }

    #[test]
    fn recognises_deictic_references_but_not_image_descriptions() {
        assert!(mentions_image("02你帮我分析一下我发的那张图是什么原因"));
        assert!(mentions_image("图片里那个人是谁"));
        assert!(!mentions_image("我去图书馆了"));
        assert!(!mentions_image("发个表情包"));
        assert!(mentions_own_image("我发的那张图是什么原因"));
        assert!(!mentions_own_image("这张图是什么"));
        let described = "[图片1: [照片] 一张截图，图上写着 steamui.dll，图片里还有按钮]\n02你帮我分析一下我发的那张图是什么原因";
        let spoken = strip_image_markers(described);
        assert!(!spoken.contains("steamui"));
        assert!(mentions_image(&spoken));
        let only_description = "[图片1: [照片] 图上有一只猫，图片里很亮]";
        assert!(!mentions_image(&strip_image_markers(only_description)));
    }

    #[test]
    fn picks_recent_image_and_drops_expired_ones() {
        let now = 10_000_000;
        let entries = VecDeque::from([
            entry(1, now - IMAGE_CONTEXT_TTL_MS - 1, Some("过期")),
            entry(1, now - 60_000, Some("阿伟的图")),
            entry(2, now - 10_000, Some("小明的图")),
        ]);
        let picked = pick(&entries, 1, true, now).expect("应该选中阿伟自己的图");
        assert_eq!(picked.description.as_deref(), Some("阿伟的图"));
        assert!(pick(&entries, 3, true, now).is_none());
        let latest = pick(&entries, 1, false, now).expect("应该选中最新一张");
        assert_eq!(latest.description.as_deref(), Some("小明的图"));
    }

    #[test]
    fn renders_sender_age_and_unrecognised_content() {
        let now = 10_000_000;
        let line = render(
            Scope::Group(42),
            &entry(1, now - 180_000, Some("Steam 弹窗")),
            1,
            "阿伟",
            now,
        );
        assert!(line.contains("你自己 3 分钟前"));
        assert!(line.contains("Steam 弹窗"));
        assert!(line.contains("这个群"));
        let unseen = render(Scope::Group(42), &entry(1, now - 5_000, None), 2, "阿伟", now);
        assert!(unseen.contains("没看清"));
        assert!(unseen.contains("阿伟刚刚"));
    }

    #[test]
    fn remember_dedupes_within_window() {
        let scope = Scope::Group(9_999_991);
        remember(scope, 7, 1, &["一张截图".to_string()], 1_000_000);
        remember(scope, 7, 1, &["一张截图".to_string()], 1_001_000);
        assert_eq!(store().lock_recover().get(&scope).map(VecDeque::len), Some(1));
        store().lock_recover().remove(&scope);
    }
}
