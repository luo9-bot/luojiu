//! 一条 QQ 消息 → 她读得懂的一段感知
//!
//! 普通图片以多模态分段直传对话主模型，提示里只留下 `[图片1]` 占位；
//! 表情包仍沿用缓存里的文字描述。CQ 富文本交给
//! [`crate::conversation::perception`] 归一（@ 还原成人名、转义解码、markup 剥掉）。
//! 调度层只拿成品文本与当前轮图片源，不关心这些细节。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use tracing::debug;

use crate::config;
use crate::conversation::image_context::{self, Scope};

/// 一条消息的感知成品：文本给提示，图片源随主模型消息一起发送
pub(crate) struct PerceivedMessage {
    pub(crate) text: String,
    pub(crate) images: Vec<String>,
}

struct PerceivedImages {
    labels: Vec<String>,
    images: Vec<String>,
    text: String,
    had_image: bool,
    sticker: bool,
}

// ── 视觉感知 ────────────────────────────────────────────────────

/// 拆出一条消息里的图片：普通图片保留源给主模型，表情包走缓存描述
fn perceive_images(user_id: u64, message: &str) -> PerceivedImages {
    let cfg = config::get();
    let vision_disabled = crate::anti_injection::is_vision_disabled(user_id);
    let urls = crate::vision::extract_image_urls(message);
    let had_image = !urls.is_empty();
    let sticker = crate::sticker::is_sticker_cq(message);
    let stripped = crate::vision::strip_image_cq(message);
    if !cfg.vision.enabled() || vision_disabled {
        return PerceivedImages {
            labels: Vec::new(),
            images: Vec::new(),
            text: stripped,
            had_image,
            sticker,
        };
    }

    if sticker {
        let mut labels = Vec::new();
        for _ in &urls {
            match crate::sticker::describe_sticker_cq(message) {
                Some(description)
                    if crate::anti_injection::check_memory_entry(&description).passed =>
                {
                    debug!("vision: got sticker description via hash cache");
                    labels.push(format!("[表情包: {}]", description));
                }
                Some(description) => {
                    crate::mind::security::log_event(
                        0,
                        "vision_perception",
                        "rejected",
                        &description,
                    );
                    labels.push("[表情包]".to_string());
                }
                None => labels.push("[表情包]".to_string()),
            }
        }
        return PerceivedImages {
            labels,
            images: Vec::new(),
            text: stripped,
            had_image,
            sticker,
        };
    }

    let labels = (1..=urls.len())
        .map(|index| format!("[图片{}]", index))
        .collect();
    PerceivedImages {
        labels,
        images: urls,
        text: stripped,
        had_image,
        sticker,
    }
}

/// 把图片占位和文字组装成给她的感知内容
///
/// 普通图片这里只留 `[图片N]` 占位，真正的图在请求里作为多模态分段直传；
/// 表情包是另一种消息类型，写成 `[表情包: 描述]`，描述来自不可信图片，
/// 拼进感知前先过滤壳，命中即替换成中性 `[表情包]`。
fn compose_perception(labels: &[String], text: &str) -> String {
    if labels.is_empty() {
        if text.is_empty() {
            "[图片]".to_string()
        } else {
            text.to_string()
        }
    } else if text.is_empty() {
        labels.join("\n")
    } else {
        format!("{}\n{}", labels.join("\n"), text)
    }
}

/// 后台异步沉淀图片描述，只用于长期记忆与工作记忆回填，不阻塞本轮对话。
fn spawn_memory_caption(user_id: u64, group_id: u64, sources: Vec<String>, entry_ids: Vec<u64>) {
    if sources.is_empty() {
        return;
    }
    let cfg = config::get();
    if group_id == 0 && !cfg.vision.memory_images {
        return;
    }
    crate::logging::spawn(move || {
        let descriptions: Vec<String> = sources
            .iter()
            .filter_map(|source| crate::vision::recognize_for_user(source, user_id))
            .collect();
        if group_id > 0 && !descriptions.is_empty() {
            crate::working_memory::update_image_content(
                group_id,
                user_id,
                &descriptions,
                &entry_ids,
            );
        }
        remember_images(user_id, group_id, &descriptions);
    });
}

// ── 多模态统一记忆 ──────────────────────────────────────────────

/// 每个用户两次图片记忆之间的最小间隔（防刷屏，不防真心分享）
const IMAGE_MEMORY_COOLDOWN_SECS: u64 = 3600;
/// 描述短于这个长度的不值得记（VLM 兜话或没识别出内容）
const IMAGE_MEMORY_MIN_DESC_CHARS: usize = 12;

static LAST_IMAGE_MEMORY: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();

/// 把图片描述沉淀为文本记忆，与文字记忆进同一个向量空间
///
/// 图片是不可信输入：描述先过与搜索结果同源的防注入检测，命中即丢弃。
/// 表情包是语气不是信息，由调用方负责不送进来。
fn remember_images(user_id: u64, group_id: u64, descriptions: &[String]) {
    if !config::get().vision.memory_images || descriptions.is_empty() {
        return;
    }
    // 每人冷却：主线程轻查，写入在后台
    let now = crate::util::now_secs();
    let last = LAST_IMAGE_MEMORY
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .ok()
        .and_then(|m| m.get(&user_id).copied())
        .unwrap_or(0);
    if now.saturating_sub(last) < IMAGE_MEMORY_COOLDOWN_SECS {
        return;
    }

    let usable: Vec<String> = descriptions
        .iter()
        .filter(|d| d.chars().count() >= IMAGE_MEMORY_MIN_DESC_CHARS)
        .filter(|d| crate::anti_injection::check_memory_entry(d).passed)
        .cloned()
        .collect();
    if usable.is_empty() {
        return;
    }
    if let Ok(mut m) = LAST_IMAGE_MEMORY
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
    {
        m.insert(user_id, now);
    }

    let name = crate::person_info::get_display_name(user_id, group_id)
        .unwrap_or_else(|| "有人".to_string());
    crate::logging::spawn(move || {
        for desc in usable {
            let content = format!("（{name}给我看过一张图：{desc}）");
            crate::memory::add(
                user_id,
                group_id,
                &content,
                crate::memory::Importance::Normal,
            );
        }
        debug!(user_id, group_id, "vision: 图片描述沉淀为记忆");
    });
}

/// 把 QQ 号翻成她认得的名字；她自己一定认得
///
/// 她本人不一定在 `person_info` 里有档案（那是给"别人"建的），
/// 所以对自己单独兜底：否则"别人 @ 她"会被标成"你不认识这个人"。
fn resolve_name(qq: u64, group_id: u64) -> Option<String> {
    let cfg = config::get();
    if qq == cfg.self_qq && cfg.self_qq > 0 {
        return Some(cfg.bot_name);
    }
    crate::person_info::get_display_name(qq, group_id)
}

/// 感知一条批次消息：文本占位回写工作记忆，返回感知文本与待附图片源
///
/// CQ 码在这里统一归一（见 [`crate::conversation::perception`]）：
/// `[CQ:markdown,…]` 这类富文本此前完全没被处理过，一坨几百字符的
/// 原始 markup（HTML 转义、`mqqapi://` 链接、图片链接、代码块）直接进了
/// 她的 prompt——她正是在这种消息里"看不清谁 @ 了谁"。
pub(crate) fn perceive_batch_message(
    group_id: u64,
    user_id: u64,
    message: &str,
    entry_ids: &[u64],
) -> PerceivedMessage {
    let read = perceive_images(user_id, message);
    // 表情包是语气不是信息：只有普通图片才进台账、才沉淀记忆
    if !read.sticker && read.had_image {
        image_context::remember(
            Scope::Group(group_id),
            user_id,
            &read.images,
            crate::util::now_millis(),
        );
        spawn_memory_caption(user_id, group_id, read.images.clone(), entry_ids.to_vec());
    }
    // 归一富文本：@ 还原成人名，转义解码，markup 剥掉；引用回复接回本群那一条
    let quoted = |id: i64| {
        let (owner, text) =
            crate::recall::quoted(crate::recall::MessageRef::group(group_id, id))?;
        Some(crate::conversation::perception::QuotedMessage {
            sender: resolve_name(owner, group_id).unwrap_or_else(|| format!("QQ{owner}")),
            text,
        })
    };
    let normalized = crate::conversation::perception::normalize(
        &read.text,
        &|qq| resolve_name(qq, group_id),
        &quoted,
    );
    PerceivedMessage {
        text: compose_perception(&read.labels, &normalized),
        images: read.images,
    }
}

/// 私聊一条消息的感知：图片源直传主模型 → 归一文本 → 记账
///
/// 私聊没有批次概念，所以这里给调度层一个成品入口：它只需要拿到
/// "她读到的那句话" 与当前轮图片源，不必知道图片与 CQ 码的存在。
pub(crate) fn perceive_private_message(user_id: u64, message: &str) -> PerceivedMessage {
    let read = perceive_images(user_id, message);
    if !read.sticker && read.had_image {
        image_context::remember(
            Scope::Private(user_id),
            user_id,
            &read.images,
            crate::util::now_millis(),
        );
        spawn_memory_caption(user_id, 0, read.images.clone(), Vec::new());
    }
    // 私聊此前没走归一：markdown、@ 与消息段原样进了 prompt。群聊怎么读，私聊就怎么读。
    let quoted = |id: i64| {
        let (owner, text) = crate::recall::quoted(crate::recall::MessageRef::private(id))?;
        Some(crate::conversation::perception::QuotedMessage {
            sender: resolve_name(owner, 0).unwrap_or_else(|| format!("QQ{owner}")),
            text,
        })
    };
    let normalized = crate::conversation::perception::normalize(
        &read.text,
        &|qq| resolve_name(qq, 0),
        &quoted,
    );
    PerceivedMessage {
        text: compose_perception(&read.labels, &normalized),
        images: read.images,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_keeps_image_placeholders_before_text() {
        let labels = vec!["[图片1]".to_string(), "[图片2]".to_string()];
        assert_eq!(
            compose_perception(&labels, "看这个"),
            "[图片1]\n[图片2]\n看这个"
        );
        assert_eq!(compose_perception(&[], ""), "[图片]");
        assert_eq!(compose_perception(&[], "你好"), "你好");
    }
}
