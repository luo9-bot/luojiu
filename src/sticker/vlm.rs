//! VLM 层：内容过滤、描述生成、网格选择与合图
//!
//! 从 `manager.rs` 拆出的模型交互层。它只负责"问模型"和"把模型答案变成结构化
//! 结果"，注册、去重、维护与淘汰仍由 `manager` 负责。所有调用点都在模型不可用
//! 时降级（返回 `None` 或保守拒绝），从不向上抛错。

use std::sync::atomic::{AtomicU64, Ordering};

use tracing::{debug, info, warn};

/// 内容过滤临时文件的序号
///
/// 原先是纳秒时间戳：同一 tick 内的两次调用可能拿到同一个名字而互相覆盖，
/// 而且墙钟可被回拨。计数器不会重复，也不需要读时钟。
static FILTRATION_SEQ: AtomicU64 = AtomicU64::new(0);

// ── VLM 调用 ────────────────────────────────────────────────────

/// 通过 VLM 生成表情包描述和情绪标签
pub(super) fn generate_description_with_vlm(path: &std::path::Path) -> (String, Vec<String>) {
    let cfg = crate::config::get();
    if !cfg.vision.enabled() {
        return ("表情包".to_string(), vec!["未知".to_string()]);
    }

    let prompt = concat!(
        "这是一个表情包图片。请提取该表情主要表达的情绪、语气、神态、动作状态或网络用语梗，最多5个，用逗号分隔。",
        "标签可以选择性的覆盖以下维度：",
        "1. 惊讶类：惊讶、震惊、惊恐、傻眼、呆滞、蒙圈、愣住、一脸懵、难以置信、瞳孔地震、错愕、茫然、疑惑、不解、恍惚、大脑宕机、怀疑人生、三观震碎；",
        "2. 开心类：兴奋、元气、激动、开心、欢喜、得意、偷笑、坏笑、满足、窃喜、暗爽、憨笑、得瑟、大笑、狂笑、笑死、笑不活了、俏皮、调皮、搞怪、滑稽、叉腰、可把我牛逼坏了、爽、狂喜；",
        "3. 生气类：生气、红温、愠怒、暴怒、炸毛、咬牙切齿、无能狂怒、血压飙升、火大、怒极反笑、气抖冷、不服、哼、切；",
        "4. 嫌弃类：嫌弃、鄙夷、白眼、不屑、嘲讽、阴阳怪气、就这、你在教我做事、呵呵、冷漠、高冷、敷衍；",
        "5. 害羞类：害羞、窘迫、慌乱、难为情、紧张、脸红、社死、脚趾扣地、脚趾抠出三室一厅、腼腆、扭捏、娇羞、娇嗔、尴尬、汗、流汗、心虚；",
        "6. 伤心类：伤心、委屈、破防、崩溃、emo、心累、欲哭无泪、低落、沮丧、难过、想哭、无助、扎心、破大防、绷不住了、破防了家人们、心碎、泪崩；",
        "7. 无奈类：无奈、无语、勉强、不情愿、生无可恋、毁灭吧、累了、心好累、躺平、摆烂、佛了、随缘、啊对对对、顺从、你说的都对；",
        "8. 恐惧类：恐惧、害怕、吓尿、心态炸裂、当场去世、我人没了、灵魂出窍、瑟瑟发抖、你不要过来啊、救命；",
        "9. 萌系/撒娇类：可爱、萌、卖萌、撒娇、软萌、呆萌、亲昵、元气、迷糊、犯困、犯懒、蹭蹭、贴贴、要贴贴、傲娇、哼、人家才没有；",
        "10. 姿态/动作类：葛优躺、瘫、叉腰、暗中观察、竖大拇指、点赞、比心、捂脸、捂嘴、捂头、扶额、捶桌、掀桌、拍桌、递茶、吃瓜、前排吃瓜、记笔记、学习、打call、退退退；",
        "11. 敷衍/摆烂类：敷衍、糊弄、啊对对对、你说得对、划水、摸鱼、摆烂、躺平、开摆、佛系、随缘、无所谓、毁灭吧、累了、倦了、倦怠、慵懒；",
        "12. 正能量类：感动、泪目、暖到了、破防了、治愈、被暖到、磕到了、嗑死我了、大爱、点赞；",
        "13. 负能量类：emo、破防、崩溃、绷不住了、破大防、破防了家人们、裂开、玉玉、心态崩了、自闭、麻了、麻了麻了、毁灭吧赶紧的；",
        "14. 复合/矛盾类：又好笑又好哭、笑中带泪、哭笑不得、悲喜交加、酸了、慕了、羡慕嫉妒恨、嘴上说不要身体很诚实、真香；",
        "15. 倔强/不服类：不服、倔强、嘴硬、死鸭子嘴硬、打死不认、哼、切、就这、你算老几；",
        "16. 期待/渴求类：期待、望眼欲穿、星星眼、眼巴巴、求求了、求带、求翻牌、想被翻牌、渴求、讨饭、要饭；",
        "17. 社畜/生活类：不想上班、周一综合征、累成狗、穷、爆肝、肝、秃头、我太难了、中年危机、发际线保卫战、下班、放假。",
        "标签应精准且富有表现力。只返回标签，不要解释。"
    );

    match call_vlm_with_image(path, prompt, "sticker_describe") {
        Some(response) => {
            let emotions = parse_emotions(&response);
            let description = emotions.join(",");
            (description, emotions)
        }
        None => ("表情包".to_string(), vec!["未知".to_string()]),
    }
}

/// 内容过滤：通过 VLM 检查表情包是否合规
///
/// 1. 符合公序良俗
/// 2. 不能是色情、暴力等违法内容
/// 3. 不能是截图、聊天记录
/// 4. 不要出现 5 个以上文字
pub(super) fn content_filtration(image_bytes: &[u8], format: &str) -> bool {
    let cfg = crate::config::get();
    if !cfg.vision.enabled() {
        // 无 VLM 时跳过过滤
        return true;
    }

    // 保存临时文件（VLM 需要一个路径而不是字节）
    //
    // 目录必须来自 `config::data_dir()`：原先这里自己拼 `current_dir()/data/
    // plugin_ai_chat/temp`，等于绕开了数据目录的唯一来源——工作目录一变就写到
    // 别处，测试也会污染真实目录。
    let temp_dir = crate::config::data_dir().join("temp");
    if let Err(error) = std::fs::create_dir_all(&temp_dir) {
        warn!(error = %error, dir = ?temp_dir, "sticker: 临时目录创建失败，跳过内容过滤");
        return false;
    }

    let seq = FILTRATION_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = temp_dir.join(format!("sticker_filtration_{seq}.{format}"));
    debug!("文件写入路径: {:?}", tmp_path);

    // 写不进去就没法过滤。与"VLM 调用失败"同样按保守处理（拒绝），
    // 而不是带着一个不存在的路径继续往下走
    if let Err(error) = std::fs::write(&tmp_path, image_bytes) {
        warn!(error = %error, path = ?tmp_path, "sticker: 临时文件写入失败，跳过内容过滤");
        return false;
    }

    let prompt = if format == "gif" {
        format!(
            "这是一个动态图表情包，每一张图代表了动态图的一帧。{}",
            crate::prompt::PromptManager::get().raw("sticker_content_filtration")
        )
    } else {
        crate::prompt::PromptManager::get()
            .raw("sticker_content_filtration")
            .to_string()
    };

    let result = call_vlm_with_image(&tmp_path, &prompt, "sticker_filter");

    match result {
        Some(response) => {
            let trimmed = response.trim();
            // 只接受"是"作为通过
            let passed = trimmed.contains("是") && !trimmed.contains("否");
            if !passed {
                info!(response = %trimmed, "sticker: content filtration rejected");
            }
            std::fs::remove_file(&tmp_path).ok();
            passed
        }
        None => {
            // VLM 调用失败，保守起见拒绝
            warn!("sticker: content filtration VLM call failed, rejecting");
            std::fs::remove_file(&tmp_path).ok();
            false
        }
    }
}

/// 使用 VLM 从多个候选中选择最佳表情包
///
/// 使用 VLM 网格选择最合适的表情包
pub(super) fn select_with_vlm(image_paths: &[String], context: &str) -> Option<(usize, String)> {
    let cfg = crate::config::get();
    if !cfg.vision.enabled() || image_paths.is_empty() {
        return None;
    }

    let grid_bytes = match create_grid_image(image_paths) {
        Some(bytes) => bytes,
        None => {
            warn!("sticker: grid creation failed, falling back to single image");
            std::fs::read(&image_paths[0]).unwrap_or_default()
        }
    };

    // 构建 VLM 请求：单张网格图 + 选择 prompt
    let (cols, rows) = calculate_grid_shape(image_paths.len());
    let prompt = format!(
        "你是洛玖的临时表情包选择子代理。\n\n\
         当前对话上下文：\n{}\n\n\
         上面是 {} 个候选表情包，排列成 {}×{} 网格（按顺序编号 1-{}）。\n\
         请根据对话情境和语气，选择最合适的一个表情包。\n\
         只返回 JSON：{{\"index\": N, \"reason\": \"选择原因\"}}\n\
         N 为候选列表中的序号（从 1 开始）。",
        context,
        image_paths.len(),
        cols,
        rows,
        image_paths.len()
    );

    let image_url = crate::vision::image_data_url(&grid_bytes, cfg.vision.max_image_bytes).ok()?;
    let result = match crate::vision::call_vlm(&[&image_url], &prompt, 256, "sticker_select") {
        Ok(response) => Some(response),
        Err(error) => {
            debug!(%error, "sticker: VLM 选择调用失败");
            None
        }
    };

    match result {
        Some(response) => {
            if let Some(json_str) = crate::ai::extract_json(&response)
                && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&json_str)
            {
                let index = parsed
                    .get("index")
                    .and_then(|v| v.as_u64())
                    .map(|n| (n as usize).saturating_sub(1))
                    .unwrap_or(0);
                let reason = parsed
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                return Some((index, reason));
            }
            if let Some(n) = extract_number(&response) {
                return Some((n.saturating_sub(1), "从文本提取".to_string()));
            }
            None
        }
        None => None,
    }
}

/// 将多张图片拼成网格图
///
/// - 每张图缩放到 256x256 格子
/// - 格子之间 12px 间距
/// - 左上角绘制序号角标
fn create_grid_image(image_paths: &[String]) -> Option<Vec<u8>> {
    use image::{ImageBuffer, Rgb, RgbImage};

    let count = image_paths.len();
    if count == 0 {
        return None;
    }

    // 计算网格尺寸（接近正方形）
    let (cols, rows) = calculate_grid_shape(count);
    let tile_size: u32 = 256;
    let gap: u32 = 12;

    let canvas_w = cols * tile_size + (cols + 1) * gap;
    let canvas_h = rows * tile_size + (rows + 1) * gap;

    // 创建白色画布
    let mut canvas: RgbImage = ImageBuffer::from_pixel(canvas_w, canvas_h, Rgb([255u8, 255, 255]));

    for (i, path) in image_paths.iter().enumerate() {
        let col = (i as u32) % cols;
        let row = (i as u32) / cols;

        let x = gap + col * (tile_size + gap);
        let y = gap + row * (tile_size + gap);

        // 加载并缩放图片
        if let Ok(img) = image::open(path) {
            let resized =
                img.resize_exact(tile_size, tile_size, image::imageops::FilterType::Lanczos3);
            let rgb = resized.to_rgb8();

            // 复制到画布
            for py in 0..tile_size {
                for px in 0..tile_size {
                    let pixel = rgb.get_pixel(px, py);
                    canvas.put_pixel(x + px, y + py, *pixel);
                }
            }

            // 绘制序号角标（简单实现：左上角黑色方块 + 白色数字）
            draw_number_badge(&mut canvas, x + 14, y + 14, i + 1);
        }
    }

    // 编码为 PNG
    let mut buf = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut buf);
    image::ImageEncoder::write_image(
        encoder,
        canvas.as_raw(),
        canvas.width(),
        canvas.height(),
        image::ExtendedColorType::Rgb8,
    )
    .ok()?;
    Some(buf)
}

/// 计算网格形状（接近正方形）
fn calculate_grid_shape(count: usize) -> (u32, u32) {
    let n = count as u32;
    let sqrt = (n as f64).sqrt() as u32;
    for cols in (1..=sqrt + 1).rev() {
        let rows = n.div_ceil(cols);
        if cols * rows >= n && (cols as i32 - rows as i32).abs() <= 1 {
            return (cols, rows);
        }
    }
    (n.min(5), n.div_ceil(5))
}

/// 在画布上绘制数字角标（简化的像素字体）
fn draw_number_badge(canvas: &mut image::RgbImage, x: u32, y: u32, num: usize) {
    let badge_size = 28u32;
    // 黑色半透明背景
    for dy in 0..badge_size {
        for dx in 0..badge_size {
            if x + dx < canvas.width() && y + dy < canvas.height() {
                canvas.put_pixel(x + dx, y + dy, image::Rgb([40u8, 40, 40]));
            }
        }
    }
    // 白色数字（简化：用像素点绘制）
    let digits = format!("{}", num);
    let mut offset_x = 6u32;
    for ch in digits.chars() {
        draw_digit(canvas, x + offset_x, y + 6, ch);
        offset_x += 10;
    }
}

/// 绘制单个数字字符（5x7 像素字体）
fn draw_digit(canvas: &mut image::RgbImage, x: u32, y: u32, ch: char) {
    let patterns: &[u8] = match ch {
        '0' => &[0b111, 0b101, 0b101, 0b101, 0b101, 0b101, 0b111],
        '1' => &[0b010, 0b110, 0b010, 0b010, 0b010, 0b010, 0b111],
        '2' => &[0b111, 0b001, 0b001, 0b111, 0b100, 0b100, 0b111],
        '3' => &[0b111, 0b001, 0b001, 0b111, 0b001, 0b001, 0b111],
        '4' => &[0b101, 0b101, 0b101, 0b111, 0b001, 0b001, 0b001],
        '5' => &[0b111, 0b100, 0b100, 0b111, 0b001, 0b001, 0b111],
        '6' => &[0b111, 0b100, 0b100, 0b111, 0b101, 0b101, 0b111],
        '7' => &[0b111, 0b001, 0b001, 0b010, 0b010, 0b100, 0b100],
        '8' => &[0b111, 0b101, 0b101, 0b111, 0b101, 0b101, 0b111],
        '9' => &[0b111, 0b101, 0b101, 0b111, 0b001, 0b001, 0b111],
        _ => &[0b111, 0b101, 0b101, 0b101, 0b101, 0b101, 0b111],
    };

    for (dy, &row) in patterns.iter().enumerate() {
        for dx in 0..3 {
            if (row >> (2 - dx)) & 1 == 1 {
                let px = x + dx * 2;
                let py = y + dy as u32 * 2;
                if px + 1 < canvas.width() && py + 1 < canvas.height() {
                    canvas.put_pixel(px, py, image::Rgb([255u8, 255, 255]));
                    canvas.put_pixel(px + 1, py, image::Rgb([255u8, 255, 255]));
                    canvas.put_pixel(px, py + 1, image::Rgb([255u8, 255, 255]));
                    canvas.put_pixel(px + 1, py + 1, image::Rgb([255u8, 255, 255]));
                }
            }
        }
    }
}

fn call_vlm_with_image(
    image_path: &std::path::Path,
    prompt: &str,
    prompt_name: &str,
) -> Option<String> {
    let cfg = crate::config::get();
    if !cfg.vision.enabled() {
        return None;
    }
    let bytes = std::fs::read(image_path).ok()?;
    let image_url = crate::vision::image_data_url(&bytes, cfg.vision.max_image_bytes).ok()?;
    match crate::vision::call_vlm(&[&image_url], prompt, cfg.vision.max_tokens, prompt_name) {
        Ok(text) => Some(text),
        Err(error) => {
            debug!(%error, "sticker: VLM 描述调用失败");
            None
        }
    }
}

/// 从描述文本中解析情绪标签
fn parse_emotions(description: &str) -> Vec<String> {
    description
        .split([',', '，', '；', ';', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= 10)
        .collect()
}

/// 从文本中提取第一个数字
fn extract_number(text: &str) -> Option<usize> {
    let mut num = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else if !num.is_empty() {
            break;
        }
    }
    num.parse().ok()
}
