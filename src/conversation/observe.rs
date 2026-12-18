//! 一条 QQ 消息 → 她读得懂的一段感知
//!
//! 图片交给视觉模型并把描述回写工作记忆，CQ 富文本交给
//! [`crate::conversation::perception`] 归一（@ 还原成人名、转义解码、markup 剥掉）。
//! 调度层只拿成品文本，不关心这些细节。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use tracing::debug;

use crate::config;
use crate::conversation::image_context::{self, Scope};

// ── 视觉感知 ────────────────────────────────────────────────────

/// 提取消息中的图片描述（表情包走持久化缓存路径）
///
/// 返回 (图片描述列表, 去除图片 CQ 码后的纯文本)
fn perceive_images(user_id: u64, message: &str) -> (Vec<String>, String) {
    let cfg = config::get();
    let vision_disabled = crate::anti_injection::is_vision_disabled(user_id);
    if !cfg.vision.enabled() || vision_disabled {
        return (Vec::new(), crate::vision::strip_image_cq(message));
    }

    let is_sticker_msg = crate::sticker::is_sticker_cq(message);
    let descriptions: Vec<String> = crate::vision::extract_image_urls(message)
        .iter()
        .filter_map(|url| {
            if is_sticker_msg {
                // 表情包走持久化缓存（下载→哈希→查 stickers.json→VLM）
                if let Some(desc) = crate::sticker::describe_sticker_cq(message) {
                    debug!("vision: got sticker description via hash cache");
                    return Some(desc);
                }
            }
            crate::vision::recognize_for_user(url, user_id)
        })
        .collect();

    (descriptions, crate::vision::strip_image_cq(message))
}

/// 把图片描述和文字组装成给她的感知内容
///
/// 图片描述来自 VLM，是对**不可信图片**的转述（表情包里可以写任何
/// 字样），因此与网页搜索结果同级：拼进感知之前先过滤壳，命中即替换成
/// 中性的 `[图片]` 并留一条安全日志。没有这道过滤，一张图片就能把指令
/// 送进她的 prompt——`check_input` 只看文本消息，看不到图像描述。
fn compose_perception(descriptions: &[String], text: &str) -> String {
    if descriptions.is_empty() {
        if text.is_empty() {
            "[图片]".to_string()
        } else {
            text.to_string()
        }
    } else {
        let img_ctx: Vec<String> = descriptions
            .iter()
            .enumerate()
            .map(|(i, d)| {
                if crate::anti_injection::check_memory_entry(d).passed {
                    format!("[图片{}: {}]", i + 1, d)
                } else {
                    crate::mind::security::log_event(0, "vision_perception", "rejected", d);
                    format!("[图片{}]", i + 1)
                }
            })
            .collect();
        if text.is_empty() {
            img_ctx.join("\n")
        } else {
            format!("{}\n{}", img_ctx.join("\n"), text)
        }
    }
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

/// 感知一条批次消息：图片描述回写工作记忆，返回组装好的感知文本
///
/// CQ 码在这里统一归一（见 [`crate::conversation::perception`]）：
/// `[CQ:markdown,…]` 这类富文本此前完全没被处理过，一坨几百字符的
/// 原始 markup（HTML 转义、`mqqapi://` 链接、图片链接、代码块）直接进了
/// 她的 prompt——她正是在这种消息里"看不清谁 @ 了谁"。
pub(crate) fn perceive_batch_message(group_id: u64, user_id: u64, message: &str, entry_ids: &[u64]) -> String {
    let (descriptions, text_only) = perceive_images(user_id, message);
    if !descriptions.is_empty() && group_id > 0 {
        // 用精确时间戳把工作记忆中的 [图片] 替换为实际描述
        crate::working_memory::update_image_content(group_id, user_id, &descriptions, entry_ids);
    }
    // 表情包是语气不是信息：只有普通图片才进台账、才沉淀记忆
    if !crate::sticker::is_sticker_cq(message) {
        // 识别失败的图也记（description 为空）：有人发过图本身就是上下文
        image_context::remember(
            Scope::Group(group_id),
            user_id,
            crate::vision::extract_image_urls(message).len(),
            &descriptions,
            crate::util::now_millis(),
        );
        remember_images(user_id, group_id, &descriptions);
    }
    // 归一富文本：@ 还原成人名，转义解码，markup 剥掉
    let normalized =
        crate::conversation::perception::normalize(&text_only, &|qq| resolve_name(qq, group_id));
    compose_perception(&descriptions, &normalized)
}

/// 私聊一条消息的感知：图片描述 → 归一文本 → 图片落记忆
///
/// 私聊没有批次概念，所以这里给调度层一个成品入口：它只需要拿到
/// "她读到的那句话"，不必知道图片与 CQ 码的存在。
pub(crate) fn perceive_private_message(user_id: u64, message: &str) -> String {
    let (descriptions, text_only) = perceive_images(user_id, message);
    // 私聊此前没走归一：markdown、@ 与消息段原样进了 prompt。群聊怎么读，私聊就怎么读。
    let normalized =
        crate::conversation::perception::normalize(&text_only, &|qq| resolve_name(qq, 0));
    let ai_message = compose_perception(&descriptions, &normalized);
    // 表情包是语气不是信息：只有普通图片才进台账、才沉淀记忆
    if !crate::sticker::is_sticker_cq(message) {
        // 识别失败的图也记（description 为空）：有人发过图本身就是上下文
        image_context::remember(
            Scope::Private(user_id),
            user_id,
            crate::vision::extract_image_urls(message).len(),
            &descriptions,
            crate::util::now_millis(),
        );
        remember_images(user_id, 0, &descriptions);
    }
    ai_message
}
