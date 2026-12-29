//! 洛玖表情包管理器
//!
//! 负责表情包的注册、选择和维护。
//! 使用视觉模型（VLM）进行表情包选择和描述生成。

use tracing::{debug, info, warn};

use super::store::*;

use super::vlm::{content_filtration, generate_description_with_vlm, select_with_vlm};

/// 表情包选择结果
pub(crate) struct StickerSelection {
    pub hash: String,
    pub path: String,
    pub description: String,
    pub reason: String,
}

// ── 注册 ────────────────────────────────────────────────────────

/// 注册表情包（从用户发送的图片）
///
/// 流程：哈希去重 → 保存文件 → VLM 生成描述 → 原子注册
pub(crate) fn register_sticker(image_bytes: &[u8], format: &str) -> Option<String> {
    let hash = compute_hash(image_bytes);

    // 去重检查（持锁）
    {
        let store = load_store();
        if store.stickers.iter().any(|e| e.hash == hash) {
            debug!(hash = %hash[..16.min(hash.len())], "sticker: already registered");
            return None;
        }
    }

    // 保存文件
    let dir = sticker_dir();
    std::fs::create_dir_all(&dir).ok();
    let filename = format!("{}.{}", hash, format);
    let path = dir.join(&filename);
    if let Err(error) = crate::util::atomic_write(&path, image_bytes) {
        tracing::warn!(error = %error, "写盘失败");
    }

    // 通过 VLM 生成描述和情绪标签
    let (description, emotions) = generate_description_with_vlm(&path);

    let now = crate::util::now_secs();
    let entry = StickerEntry {
        hash: hash.clone(),
        path: format!("sticker/{}", filename),
        description: description.clone(),
        emotions,
        vlm_description: None,
        query_count: 0,
        is_registered: true,
        is_banned: false,
        is_builtin: false,
        registered_at: now,
        last_used_at: now,
    };

    // 原子性添加到存储（防止并发竞态）
    if !add_entry_and_save(entry) {
        debug!(hash = %hash[..16.min(hash.len())], "sticker: concurrent duplicate registration");
        return None;
    }
    info!(hash = %hash[..16.min(hash.len())], description = %description, "sticker: registered");
    Some(hash)
}

/// 从 CQ 码中提取图片 URL 并注册（仅表情包，不注册普通图片）
///
/// 区分方式：
/// - sub_type=1 + summary=[动画表情] → 表情包，自动注册
/// - sub_type=0 → 普通图片，跳过
pub(crate) fn register_from_cq(cq_message: &str) -> Option<String> {
    // 只处理表情包，跳过普通图片
    if !is_sticker_cq(cq_message) {
        debug!("sticker: not an sticker CQ code, skipping registration");
        return None;
    }

    let urls = crate::vision::extract_image_urls(cq_message);
    for url in &urls {
        // 下载图片（超时由 util::http 统一强制，不在这里手工拼请求）
        if let Ok(bytes) = crate::vision::load_image_bytes(url) {
            let format = detect_format(&bytes);

            // 内容过滤
            if !content_filtration(&bytes, &format) {
                warn!("sticker: content filtration rejected");
                return None;
            }

            if let Some(hash) = register_sticker(&bytes, &format) {
                // 异步获取并持久化自然语言描述
                let hash_cp = hash.clone();
                let url_cp = url.clone();
                crate::logging::spawn(move || {
                    if let Some(nl_desc) = crate::vision::recognize(&url_cp) {
                        super::store::update_vlm_description(&hash_cp, &nl_desc);
                        debug!(hash = %hash_cp[..16.min(hash_cp.len())], "sticker: stored VLM description");
                    }
                });

                return Some(hash);
            }
        }
    }
    None
}

/// 获取表情包的 VLM 自然语言描述（下载→哈希→查持久化缓存→VLM）
///
/// 优先使用 stickers.json 中已持久化的描述，避免重复 VLM 调用。
/// 与 register_from_cq 不同，此函数不执行内容过滤和完整注册，
/// 仅用于 handler.rs 中为 AI 上下文提供图片描述。
pub(crate) fn describe_sticker_cq(cq_message: &str) -> Option<String> {
    let urls = crate::vision::extract_image_urls(cq_message);
    for url in &urls {
        // 1. 下载文件
        let Ok(bytes) = crate::vision::load_image_bytes(url) else {
            continue;
        };
        let hash = compute_hash(&bytes);

        // 2. 查持久化存储（按哈希）
        if let Some(entry) = super::store::find_entry_by_hash(&hash)
            && let Some(ref desc) = entry.vlm_description
        {
            debug!(hash = %hash[..16.min(hash.len())], "sticker: using stored VLM description");
            return Some(desc.clone());
        }

        // 3. 调用 VLM 获取自然语言描述
        let desc = crate::vision::recognize(url)?;

        // 4. 如果已注册（有 entry 但无 vlm_description），更新之
        if super::store::find_entry_by_hash(&hash).is_some() {
            super::store::update_vlm_description(&hash, &desc);
        }

        return Some(desc);
    }
    None
}

/// 判断 CQ 码是否为表情包（而非普通图片）
///
/// 表情包特征：sub_type=1，或 summary 包含 [动画表情]
pub(crate) fn is_sticker_cq(cq_message: &str) -> bool {
    // sub_type=1 表示表情包
    if cq_message.contains("sub_type=1") {
        return true;
    }
    // summary=[动画表情]（HTML 转义形式 &#91;动画表情&#93;）
    if cq_message.contains("&#91;动画表情&#93;") || cq_message.contains("[动画表情]") {
        return true;
    }
    false
}

// ── 选择 ────────────────────────────────────────────────────────

/// 使用 VLM 网格选择最合适的表情包
///
/// 1. 从候选中随机采样
/// 2. 加载图片
/// 3. 发送给 VLM 让它选择
/// 4. 解析选择结果
pub(crate) fn select_sticker_vlm(
    context: &str,
    exclude_hashes: &[String],
) -> Option<StickerSelection> {
    let store = load_store();
    let candidates: Vec<&StickerEntry> = store
        .stickers
        .iter()
        .filter(|e| e.is_registered && !e.is_banned)
        .filter(|e| !exclude_hashes.contains(&e.hash))
        .collect();

    if candidates.is_empty() {
        return None;
    }

    let sample_size = candidates.len().min(25);
    let sampled = weighted_sample(&candidates, sample_size);

    // 加载图片路径
    let data_dir = crate::config::data_dir();
    let image_paths: Vec<String> = sampled
        .iter()
        .map(|e| data_dir.join(&e.path).to_string_lossy().to_string())
        .collect();

    // 构建 VLM 请求：网格图 + 上下文选择 prompt
    let selection = select_with_vlm(&image_paths, context);

    match selection {
        Some((index, reason)) => {
            if index < sampled.len() {
                let selected = sampled[index];
                debug!(
                    hash = %selected.hash[..16.min(selected.hash.len())],
                    reason = %reason,
                    "sticker: vlm selected"
                );
                Some(StickerSelection {
                    hash: selected.hash.clone(),
                    path: selected.path.clone(),
                    description: selected.description.clone(),
                    reason,
                })
            } else {
                let selected = sampled[0];
                Some(StickerSelection {
                    hash: selected.hash.clone(),
                    path: selected.path.clone(),
                    description: selected.description.clone(),
                    reason: "VLM 索引越界，使用默认".to_string(),
                })
            }
        }
        None => {
            // VLM 失败，fallback 到随机选择
            let idx = (crate::util::now_millis() as usize) % sampled.len();
            let selected = sampled[idx];
            Some(StickerSelection {
                hash: selected.hash.clone(),
                path: selected.path.clone(),
                description: selected.description.clone(),
                reason: "VLM 选择失败，随机选取".to_string(),
            })
        }
    }
}

// ── 工具函数 ────────────────────────────────────────────────────

/// 更新表情包使用次数
pub(crate) fn update_usage(hash: &str) {
    let now = crate::util::now_secs();
    update_store(|store| {
        if let Some(entry) = store.stickers.iter_mut().find(|e| e.hash == hash) {
            entry.query_count += 1;
            entry.last_used_at = now;
        }
    });
}

/// 获取表情包统计
pub(crate) fn get_stats() -> (usize, usize) {
    let store = load_store();
    let total = store.stickers.len();
    let registered = store
        .stickers
        .iter()
        .filter(|e| e.is_registered && !e.is_banned)
        .count();
    (total, registered)
}

/// 维护：清理无效条目
pub(crate) fn maintenance() {
    let data_dir = crate::config::data_dir();
    let removed = update_store(|store| {
        let before = store.stickers.len();
        store.stickers.retain(|e| {
            let full_path = data_dir.join(&e.path);
            if e.is_registered && !full_path.exists() {
                warn!(hash = %e.hash[..16.min(e.hash.len())], "sticker: file missing, removing");
                false
            } else {
                true
            }
        });
        before - store.stickers.len()
    });

    if removed > 0 {
        info!(removed, "sticker: maintenance cleaned");
    }
}

/// 加权采样：使用次数高的更容易被选中
fn weighted_sample<'a>(candidates: &[&'a StickerEntry], n: usize) -> Vec<&'a StickerEntry> {
    if candidates.len() <= n {
        return candidates.to_vec();
    }

    // 简单实现：按使用次数加权随机选择
    let total_weight: f64 = candidates
        .iter()
        .map(|e| (e.query_count as f64 + 1.0).sqrt())
        .sum();
    let mut selected = Vec::new();
    let mut used = std::collections::HashSet::new();

    for _ in 0..n {
        let mut roll = (crate::util::now_millis() as f64 / 1000.0) % 1.0;
        // 简单的伪随机
        roll = (roll * 7919.0) % 1.0;
        let mut cumulative = 0.0;
        for (i, candidate) in candidates.iter().enumerate() {
            if used.contains(&i) {
                continue;
            }
            let weight = (candidate.query_count as f64 + 1.0).sqrt();
            cumulative += weight / total_weight;
            if roll < cumulative {
                selected.push(*candidate);
                used.insert(i);
                break;
            }
        }
    }

    // 如果没选够，补上未选的
    for (i, candidate) in candidates.iter().enumerate() {
        if selected.len() >= n {
            break;
        }
        if !used.contains(&i) {
            selected.push(*candidate);
        }
    }

    selected
}

fn compute_hash(data: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}_{:08x}", h, data.len())
}

/// 检测图片格式
fn detect_format(bytes: &[u8]) -> String {
    if bytes.len() >= 4 {
        if bytes[0] == 0x89 && bytes[1] == 0x50 {
            return "png".to_string();
        }
        if bytes[0] == 0xFF && bytes[1] == 0xD8 {
            return "jpg".to_string();
        }
    }
    "unknown".to_string()
}

// ── NeSticker 内置表情注册 ──────────────────────────────────────

/// 注册内置表情包（ne_sticker），跳过内容审查
///
/// 内置表情已经过用户人工筛选，不经过 VLM 内容过滤。
pub(crate) fn register_builtin_sticker(image_bytes: &[u8], format: &str) -> Option<String> {
    let hash = compute_hash(image_bytes);

    // 去重检查
    {
        let store = load_store();
        if store.stickers.iter().any(|e| e.hash == hash) {
            debug!(hash = %hash[..16.min(hash.len())], "builtin: already registered");
            return None;
        }
    }

    // 保存到内置目录
    let dir = super::store::builtin_sticker_dir();
    std::fs::create_dir_all(&dir).ok();
    let filename = format!("{}.{}", hash, format);
    let path = dir.join(&filename);
    if let Err(error) = crate::util::atomic_write(&path, image_bytes) {
        tracing::warn!(error = %error, "写盘失败");
    }

    let (description, emotions) = generate_description_with_vlm(&path);

    let now = crate::util::now_secs();
    let entry = StickerEntry {
        hash: hash.clone(),
        path: format!("ne_sticker/{}", filename),
        description: description.clone(),
        emotions,
        vlm_description: None,
        query_count: 0,
        is_registered: true,
        is_banned: false,
        is_builtin: true,
        registered_at: now,
        last_used_at: now,
    };

    if !add_entry_and_save(entry) {
        debug!(hash = %hash[..16.min(hash.len())], "builtin: concurrent duplicate registration");
        return None;
    }
    info!(hash = %hash[..16.min(hash.len())], description = %description, "builtin: registered");
    Some(hash)
}

/// 初始化内置表情包：只处理 ne_sticker/ 目录中新增的文件
///
/// 已注册过的文件通过路径比对跳过，不读文件、不计算哈希。
/// 在插件启动时自动调用。
pub(crate) fn init_ne_stickers() {
    let dir = super::store::builtin_sticker_dir();
    if !dir.exists() {
        std::fs::create_dir_all(&dir).ok();
        debug!("ne_sticker: created directory {:?}", dir);
        return;
    }

    // 从注册表中收集已记录的内置表情文件名
    let store = load_store();
    let known: std::collections::HashSet<String> = store
        .stickers
        .iter()
        .filter(|e| e.is_builtin)
        .filter_map(|e| e.path.strip_prefix("ne_sticker/").map(|s| s.to_string()))
        .collect();
    drop(store);

    // 收集待处理的文件列表
    let mut pending: Vec<std::path::PathBuf> = Vec::new();
    let mut skipped = 0;
    for entry in std::fs::read_dir(&dir).ok().into_iter().flatten() {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let filename = match path.file_name().and_then(|n| n.to_str()) {
            Some(f) => f.to_string(),
            None => continue,
        };
        if !known.contains(&filename) {
            pending.push(path);
        } else {
            skipped += 1;
        }
    }

    if pending.is_empty() {
        return;
    }

    let total = pending.len();
    info!(total, skipped, "ne_sticker: processing");

    let start = std::time::Instant::now();

    for (i, path) in pending.iter().enumerate() {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_string();
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(_) => {
                warn!(%filename, "ne_sticker: failed to read");
                continue;
            }
        };

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_lowercase();

        // 每张图都报告进度
        info!(i = i + 1, total, %filename, "ne_sticker: [{}/{}] {}", i + 1, total, filename);

        register_builtin_sticker(&bytes, &ext);
    }

    let elapsed = start.elapsed();
    info!(total, skipped, elapsed = %format!("{:.1}s", elapsed.as_secs_f64()), "ne_sticker: all done");
}

// ── Steal Emoji 自动收集 ────────────────────────────────────────

/// 扫描 sticker/ 目录，自动注册未入库的表情包（steal_emoji）
///
/// 只处理那些文件存在但尚未注册的表情包图片。
pub(crate) fn steal_emoji_scan() -> usize {
    let dir = super::store::sticker_dir();
    if !dir.exists() {
        return 0;
    }

    let store = load_store();
    let known_paths: std::collections::HashSet<String> = store
        .stickers
        .iter()
        .map(|e| {
            crate::config::data_dir()
                .join(&e.path)
                .to_string_lossy()
                .to_string()
        })
        .collect();

    let mut registered = 0;

    for entry in std::fs::read_dir(&dir).ok().into_iter().flatten() {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let path_str = path.to_string_lossy().to_string();
        if known_paths.contains(&path_str) {
            continue;
        }

        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(_) => continue,
        };

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_lowercase();

        // 走标准注册流程（含内容审查）
        let hash = compute_hash(&bytes);
        let store = load_store();
        if store.stickers.iter().any(|e| e.hash == hash) {
            continue;
        }

        if !content_filtration(&bytes, &ext) {
            warn!("steal_emoji: content filtration rejected {:?}", path);
            continue;
        }

        if register_sticker_from_path(&path, &ext, &bytes).is_some() {
            registered += 1;
        }
    }

    if registered > 0 {
        info!(registered, "steal_emoji: auto-registered");
    }
    registered
}

/// 从文件路径注册表情包（steal_emoji 内部使用）
fn register_sticker_from_path(
    path: &std::path::Path,
    format: &str,
    bytes: &[u8],
) -> Option<String> {
    let hash = compute_hash(bytes);
    let (description, emotions) = generate_description_with_vlm(path);

    let now = crate::util::now_secs();
    let filename = format!("{}.{}", hash, format);
    let relative = format!("sticker/{}", filename);

    // 如果文件已经在 sticker/ 目录下则不动，否则复制过去
    let dir = super::store::sticker_dir();
    let target = dir.join(&filename);
    if !target.exists() {
        std::fs::create_dir_all(&dir).ok();
        if let Err(error) = crate::util::atomic_write(&target, bytes) {
            tracing::warn!(error = %error, "写盘失败");
        }
    }

    let entry = StickerEntry {
        hash: hash.clone(),
        path: relative,
        description: description.clone(),
        emotions,
        vlm_description: None,
        query_count: 0,
        is_registered: true,
        is_banned: false,
        is_builtin: false,
        registered_at: now,
        last_used_at: now,
    };

    if !add_entry_and_save(entry) {
        debug!(hash = %hash[..16.min(hash.len())], "steal_emoji: concurrent duplicate registration");
        return None;
    }
    info!(hash = %hash[..16.min(hash.len())], "steal_emoji: registered");
    Some(hash)
}

/// 淘汰最不常用的非内置表情包（do_replace）
///
/// 当注册的非内置表情包超过 max_reg_num 时，
/// 按使用次数升序 + 最后使用时间升序排序，淘汰超额的条目。
pub(crate) fn do_replace_eviction(max_reg_num: usize) -> usize {
    let data_dir = crate::config::data_dir();
    let (evicted, removed_paths) = update_store(|store| {
        let non_builtin_count = store.stickers.iter().filter(|e| !e.is_builtin).count();
        if non_builtin_count <= max_reg_num {
            return (0, Vec::new());
        }

        let excess = non_builtin_count - max_reg_num;

        // 收集非内置表情索引，按 (query_count, last_used_at) 升序排序
        let mut candidates: Vec<usize> = store
            .stickers
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_builtin)
            .map(|(i, _)| i)
            .collect();

        candidates.sort_by(|&a, &b| {
            let entry_a = &store.stickers[a];
            let entry_b = &store.stickers[b];
            entry_a
                .query_count
                .cmp(&entry_b.query_count)
                .then(entry_a.last_used_at.cmp(&entry_b.last_used_at))
        });

        // 收集待移除的哈希
        let to_remove: std::collections::HashSet<String> = candidates
            .iter()
            .take(excess)
            .map(|&i| store.stickers[i].hash.clone())
            .collect();

        let mut removed_paths = Vec::new();
        let mut evicted = 0;
        store.stickers.retain(|e| {
            if to_remove.contains(&e.hash) {
                removed_paths.push(data_dir.join(&e.path));
                evicted += 1;
                false
            } else {
                true
            }
        });
        (evicted, removed_paths)
    });

    for path in removed_paths {
        if path.exists() {
            std::fs::remove_file(&path).ok();
        }
    }
    if evicted > 0 {
        info!(evicted, max_reg_num, "do_replace: eviction completed");
    }
    evicted
}
