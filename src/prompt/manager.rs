//! Prompt 管理器：从 .prompt 文件加载模板，支持 {placeholder} 替换

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use tracing::{debug, warn};

use crate::util::{RwLockReadExt, RwLockWriteExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffKind {
    Same,
    Added,
    Removed,
}

pub(crate) struct DiffLine {
    pub(crate) kind: DiffKind,
    pub(crate) text: String,
}

pub(crate) struct MergePreview {
    pub(crate) content: String,
    pub(crate) conflicts: usize,
}

/// 全局 PromptManager 单例
static PROMPTS: OnceLock<PromptManager> = OnceLock::new();

pub(crate) struct PromptManager {
    templates: RwLock<HashMap<String, String>>,
    data_dir: PathBuf,
}

impl PromptManager {
    /// 初始化：扫描 prompts/ 目录，加载所有 .prompt 和 .txt 文件
    pub(crate) fn init(data_dir: &Path) {
        let manager = PROMPTS.get_or_init(|| PromptManager {
            templates: RwLock::new(HashMap::new()),
            data_dir: data_dir.to_path_buf(),
        });
        if let Err(error) = manager.reload() {
            warn!(%error, "prompt: 初始化失败");
        }
    }

    /// 获取全局实例
    ///
    /// 未初始化时惰性建一个空管理器，而不是 panic：prompt 缺失应当表现为
    /// "这一层没有内容"，不该让整条回复路径消失。
    pub(crate) fn get() -> &'static PromptManager {
        PROMPTS.get_or_init(|| {
            tracing::warn!("prompt: 未初始化即被访问，使用空管理器（prompt 内容为空）");
            PromptManager {
                templates: RwLock::new(HashMap::new()),
                data_dir: PathBuf::new(),
            }
        })
    }

    /// 从磁盘重新加载所有模板，并让新内容立即用于后续请求。
    pub(crate) fn reload(&self) -> Result<(), String> {
        if self.data_dir.as_os_str().is_empty() {
            return Err("prompt manager 尚未初始化".to_string());
        }
        let prompts_dir = self.data_dir.join("prompts");
        std::fs::create_dir_all(&prompts_dir)
            .map_err(|error| format!("创建 prompt 目录失败：{error}"))?;
        let mut templates = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(&prompts_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let ext = path.extension().and_then(|e| e.to_str());
                if ext == Some("prompt") || ext == Some("txt") {
                    let name = path
                        .file_stem()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        debug!(name = %name, bytes = content.len(), "prompt: loaded");
                        templates.insert(name, content);
                    }
                }
            }
        }
        Self::ensure_defaults(&self.data_dir, &prompts_dir, &mut templates);
        let count = templates.len();
        *self.templates.write_recover() = templates;
        debug!(count, "prompt: reloaded");
        Ok(())
    }

    /// 获取 prompt 模板并替换占位符
    ///
    /// 占位符格式：`{key}`，从 `vars` 映射中查找替换。
    /// 无匹配的占位符保持原样。
    pub(crate) fn render(&self, name: &str, vars: &HashMap<&str, &str>) -> String {
        let templates = self.templates.read_recover();
        let template = match templates.get(name) {
            Some(t) => t.as_str(),
            None => {
                warn!(name, "prompt: template not found");
                return String::new();
            }
        };
        let mut result = template.to_string();
        for (key, value) in vars {
            result = result.replace(&format!("{{{}}}", key), value);
        }
        result
    }

    /// 获取原始模板（不替换占位符）
    pub(crate) fn raw(&self, name: &str) -> String {
        self.templates
            .read_recover()
            .get(name)
            .cloned()
            .unwrap_or_else(|| {
                warn!(name, "prompt: template not found for raw()");
                String::new()
            })
    }

    /// 列出 WebUI 可管理的内置模板。
    pub(crate) fn list_builtin() -> Vec<PromptInfo> {
        let manager = Self::get();
        let templates = manager.templates.read_recover();
        defaults()
            .into_iter()
            .map(|(name, builtin, _)| {
                let path = manager
                    .data_dir
                    .join("prompts")
                    .join(format!("{name}.prompt"));
                let disk = std::fs::read_to_string(path).ok();
                PromptInfo {
                    name: name.to_string(),
                    builtin: builtin.to_string(),
                    effective: templates.get(name).cloned().unwrap_or_default(),
                    customized: disk.as_deref().is_some_and(|value| value != builtin),
                }
            })
            .collect()
    }

    /// 保存用户自定义模板，并立即热加载。
    pub(crate) fn save_custom(name: &str, content: &str) -> Result<(), String> {
        if !defaults().iter().any(|(entry, _, _)| *entry == name) {
            return Err(format!("未知的内置 prompt：{name}"));
        }
        if content.len() > 512 * 1024 {
            return Err("prompt 内容不能超过 512KB".to_string());
        }
        let manager = Self::get();
        let path = manager
            .data_dir
            .join("prompts")
            .join(format!("{name}.prompt"));
        crate::util::atomic_write(&path, content)
            .map_err(|error| format!("写入 prompt 失败：{error}"))?;
        manager.reload()
    }

    /// 恢复为当前插件内置模板，并立即热加载。
    pub(crate) fn reset_to_builtin(name: &str) -> Result<(), String> {
        let builtin = defaults()
            .into_iter()
            .find(|(entry, _, _)| *entry == name)
            .map(|(_, content, _)| content)
            .ok_or_else(|| format!("未知的内置 prompt：{name}"))?;
        Self::save_custom(name, builtin)
    }

    /// 内置默认 prompt 同步
    ///
    /// 插件升级通常只替换编译产物，数据目录里的 *.prompt 不会自动变化，
    /// 因此每次加载都要把新内置模板同步过去：
    /// - 缺失的内置文件直接补齐
    /// - 本地在上次同步后没改过 → 整体升级到当前内置版本
    /// - 本地有修改 → 只把新版内置中干净的增删合并进来，冲突处保留本地
    /// - 从内置清单消失且本地没改过的模板 → 清理
    ///
    /// 上次同步的内置版本记在 data_dir/prompt_sync.json，不依赖手工维护
    /// 历史版本清单；老实例第一次运行时用 legacy 文本识别仍未改动的旧内置。
    fn ensure_defaults(
        data_dir: &std::path::Path,
        dir: &std::path::Path,
        templates: &mut HashMap<String, String>,
    ) {
        let manifest_path = data_dir.join("prompt_sync.json");
        let mut baselines: HashMap<String, String> =
            crate::util::load_at(&manifest_path, "prompt_sync");
        let mut manifest_changed = false;
        let mut builtin_names: HashSet<String> = HashSet::new();

        for (name, current, previous) in defaults() {
            builtin_names.insert(name.to_string());
            let path = dir.join(format!("{name}.prompt"));
            let Some(content) = std::fs::read_to_string(&path).ok() else {
                if let Err(error) = crate::util::atomic_write(&path, current) {
                    tracing::warn!(name, %error, "prompt: 写入缺失的内置模板失败");
                }
                templates.insert(name.to_string(), current.to_string());
                if baselines.get(name).map(String::as_str) != Some(current) {
                    baselines.insert(name.to_string(), current.to_string());
                    manifest_changed = true;
                }
                continue;
            };

            let decision = sync_existing(
                &content,
                baselines.get(name).map(String::as_str),
                current,
                &previous,
            );
            if decision.skipped > 0 {
                tracing::warn!(
                    name,
                    skipped = decision.skipped,
                    "prompt: 本地修改与新版内置模板冲突，冲突处保留本地内容"
                );
            }
            if decision.write {
                match crate::util::atomic_write(&path, &decision.content) {
                    Ok(()) => {
                        tracing::info!(
                            name,
                            applied = decision.applied,
                            "prompt: 已同步内置模板更新"
                        );
                        templates.insert(name.to_string(), decision.content);
                    }
                    Err(error) => {
                        tracing::warn!(name, %error, "prompt: 写入同步结果失败，保留磁盘原内容");
                        templates.insert(name.to_string(), content);
                        continue;
                    }
                }
            } else {
                templates.insert(name.to_string(), decision.content);
            }
            if baselines.get(name).map(String::as_str) != Some(decision.baseline.as_str()) {
                baselines.insert(name.to_string(), decision.baseline);
                manifest_changed = true;
            }
        }

        let removed: Vec<String> = baselines
            .keys()
            .filter(|name| !builtin_names.contains(*name))
            .cloned()
            .collect();
        for name in removed {
            let base = baselines.remove(&name).unwrap_or_default();
            let path = dir.join(format!("{name}.prompt"));
            match std::fs::read_to_string(&path) {
                Ok(content) if content_equivalent(&content, &base) => {
                    match std::fs::remove_file(&path) {
                        Ok(()) => {
                            templates.remove(&name);
                            tracing::info!(name, "prompt: 已移除不再内置的模板");
                        }
                        Err(error) => tracing::warn!(name, %error, "prompt: 移除旧模板失败"),
                    }
                }
                Ok(_) => {
                    tracing::debug!(name, "prompt: 模板已不再内置，但本地有修改，保留");
                }
                Err(_) => {
                    templates.remove(&name);
                }
            }
            manifest_changed = true;
        }

        if manifest_changed {
            crate::util::save_at(&manifest_path, "prompt_sync", &baselines);
        }
    }
}

pub(crate) struct PromptInfo {
    pub(crate) name: String,
    pub(crate) builtin: String,
    pub(crate) effective: String,
    pub(crate) customized: bool,
}

/// 生成逐行差异。`left` 是当前生效内容，`right` 是插件内置内容。
pub(crate) fn diff_lines(left: &str, right: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = left.lines().collect();
    let b: Vec<&str> = right.lines().collect();
    if a.len() > 2000 || b.len() > 2000 {
        return vec![DiffLine {
            kind: DiffKind::Same,
            text: "…内容过长，逐行 Diff 已跳过…".to_string(),
        }];
    }
    let lcs = lcs_table(&a, &b);
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push(DiffLine {
                kind: DiffKind::Same,
                text: a[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
            out.push(DiffLine {
                kind: DiffKind::Added,
                text: b[j].to_string(),
            });
            j += 1;
        } else if i < a.len() {
            out.push(DiffLine {
                kind: DiffKind::Removed,
                text: a[i].to_string(),
            });
            i += 1;
        }
        if out.len() >= 4000 {
            out.push(DiffLine {
                kind: DiffKind::Same,
                text: "…差异过多，已截断…".to_string(),
            });
            break;
        }
    }
    out
}

/// 生成合并草稿：保留本地修改；同一位置双方都有修改时写入冲突标记。
pub(crate) fn merge_keep_local(local: &str, builtin: &str) -> MergePreview {
    if local == builtin {
        return MergePreview {
            content: local.to_string(),
            conflicts: 0,
        };
    }
    let a: Vec<&str> = local.lines().collect();
    let b: Vec<&str> = builtin.lines().collect();
    if a.len() > 2000 || b.len() > 2000 {
        return MergePreview {
            content: format!(
                "<<<<<<< 本地修改\n{local}\n=======\n{builtin}\n>>>>>>> 插件内置新版\n"
            ),
            conflicts: 1,
        };
    }
    let lcs = lcs_table(&a, &b);
    let mut anchors = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            anchors.push((i, j));
            i += 1;
            j += 1;
        } else if lcs[i][j + 1] >= lcs[i + 1][j] {
            j += 1;
        } else {
            i += 1;
        }
    }
    let mut merged = Vec::new();
    let mut conflicts = 0;
    let (mut ai, mut bi) = (0, 0);
    for (anchor_i, anchor_j) in anchors
        .into_iter()
        .chain(std::iter::once((a.len(), b.len())))
    {
        let local_part = &a[ai..anchor_i];
        let builtin_part = &b[bi..anchor_j];
        if !local_part.is_empty() && !builtin_part.is_empty() {
            conflicts += 1;
            merged.push("<<<<<<< 本地修改".to_string());
            merged.extend(local_part.iter().map(|line| (*line).to_string()));
            merged.push("=======".to_string());
            merged.extend(builtin_part.iter().map(|line| (*line).to_string()));
            merged.push(">>>>>>> 插件内置新版".to_string());
        } else if !local_part.is_empty() {
            merged.extend(local_part.iter().map(|line| (*line).to_string()));
        } else {
            merged.extend(builtin_part.iter().map(|line| (*line).to_string()));
        }
        if anchor_i < a.len() {
            merged.push(a[anchor_i].to_string());
        }
        ai = anchor_i + usize::from(anchor_i < a.len());
        bi = anchor_j + usize::from(anchor_j < b.len());
    }
    let mut content = merged.join("\n");
    if local.ends_with('\n') || builtin.ends_with('\n') {
        content.push('\n');
    }
    MergePreview { content, conflicts }
}

fn lcs_table(a: &[&str], b: &[&str]) -> Vec<Vec<usize>> {
    let mut table = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if a[i] == b[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    table
}

/// 忽略换行符差异后两段文本是否内容一致
fn content_equivalent(left: &str, right: &str) -> bool {
    left.lines().eq(right.lines())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MergeOutcome {
    content: String,
    applied: usize,
    skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyncDecision {
    content: String,
    write: bool,
    baseline: String,
    applied: usize,
    skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    base_start: usize,
    base_end: usize,
    new_lines: Vec<String>,
}

/// 计算 base → other 的行级差异块，连续的增删合并为同一个块
fn diff_hunks(base: &[&str], other: &[&str]) -> Vec<Hunk> {
    let lcs = lcs_table(base, other);
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut current: Option<(usize, Vec<String>)> = None;

    while i < base.len() || j < other.len() {
        if i < base.len() && j < other.len() && base[i] == other[j] {
            if let Some((start, lines)) = current.take() {
                hunks.push(Hunk {
                    base_start: start,
                    base_end: i,
                    new_lines: lines,
                });
            }
            i += 1;
            j += 1;
        } else {
            let (_, lines) = current.get_or_insert_with(|| (i, Vec::new()));
            if j < other.len() && (i == base.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
                lines.push(other[j].to_string());
                j += 1;
            } else {
                i += 1;
            }
        }
    }
    if let Some((start, lines)) = current {
        hunks.push(Hunk {
            base_start: start,
            base_end: i,
            new_lines: lines,
        });
    }
    hunks
}

/// 找出 base 每行在 local 中的对应行号；被本地删改的行映射为 None
fn base_alignment(base: &[&str], local: &[&str]) -> Vec<Option<usize>> {
    let lcs = lcs_table(base, local);
    let mut map = vec![None; base.len()];
    let (mut i, mut j) = (0, 0);
    while i < base.len() && j < local.len() {
        if base[i] == local[j] {
            map[i] = Some(j);
            i += 1;
            j += 1;
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    map
}

/// 把内置模板从 base 到 builtin 的变化合并进本地模板
///
/// 只替换本地没改过的整段（或干净的增删）：某个差异块只要碰到本地修改
/// 就整块跳过，本地内容原样保留，绝不写入冲突标记。
fn merge_builtin_changes(local: &str, base: &str, builtin: &str) -> MergeOutcome {
    let base_lines: Vec<&str> = base.lines().collect();
    let builtin_lines: Vec<&str> = builtin.lines().collect();
    let local_lines: Vec<&str> = local.lines().collect();
    if base_lines.len() > 2000 || builtin_lines.len() > 2000 || local_lines.len() > 2000 {
        return MergeOutcome {
            content: local.to_string(),
            applied: 0,
            skipped: 1,
        };
    }
    let base_to_local = base_alignment(&base_lines, &local_lines);
    let hunks = diff_hunks(&base_lines, &builtin_lines);
    let mut lines: Vec<String> = local_lines.iter().map(|line| (*line).to_string()).collect();
    let original_local_len = lines.len();
    let mut applied = 0usize;
    let mut skipped = 0usize;

    for hunk in hunks.into_iter().rev() {
        if hunk.base_start == hunk.base_end {
            let p = hunk.base_start;
            let position = if base_lines.is_empty() {
                (original_local_len == 0).then_some(0usize)
            } else if p == 0 {
                (base_to_local[0] == Some(0)).then_some(0usize)
            } else if p == base_lines.len() {
                (original_local_len > 0 && base_to_local[p - 1] == Some(original_local_len - 1))
                    .then_some(lines.len())
            } else {
                match (base_to_local[p - 1], base_to_local[p]) {
                    (Some(left), Some(right)) if right == left + 1 => Some(right),
                    _ => None,
                }
            };
            match position {
                Some(index) => {
                    lines.splice(index..index, hunk.new_lines);
                    applied += 1;
                }
                None => skipped += 1,
            }
            continue;
        }

        let Some(first) = base_to_local.get(hunk.base_start).copied().flatten() else {
            skipped += 1;
            continue;
        };
        let length = hunk.base_end - hunk.base_start;
        let aligned = (0..length)
            .all(|offset| base_to_local[hunk.base_start + offset] == Some(first + offset));
        if !aligned || first + length > lines.len() {
            skipped += 1;
            continue;
        }
        lines.splice(first..first + length, hunk.new_lines);
        applied += 1;
    }

    if applied == 0 {
        return MergeOutcome {
            content: local.to_string(),
            applied,
            skipped,
        };
    }
    let eol = if local.contains("\r\n") { "\r\n" } else { "\n" };
    let mut content = lines.join(eol);
    if local.ends_with('\n') {
        content.push_str(eol);
    }
    MergeOutcome {
        content,
        applied,
        skipped,
    }
}

/// 决定一个已有内置模板文件本轮同步要做什么
///
/// 纯函数：不进行文件读写，便于覆盖升级、保留修改与三方合并各分支。
fn sync_existing(
    local: &str,
    stored_baseline: Option<&str>,
    current: &str,
    previous: &[&str],
) -> SyncDecision {
    if content_equivalent(local, current) {
        return SyncDecision {
            content: local.to_string(),
            write: false,
            baseline: current.to_string(),
            applied: 0,
            skipped: 0,
        };
    }
    let Some(base) = stored_baseline else {
        if previous.iter().any(|old| content_equivalent(local, old)) {
            return SyncDecision {
                content: current.to_string(),
                write: true,
                baseline: current.to_string(),
                applied: 1,
                skipped: 0,
            };
        }
        return SyncDecision {
            content: local.to_string(),
            write: false,
            baseline: current.to_string(),
            applied: 0,
            skipped: 0,
        };
    };
    if content_equivalent(local, base) {
        return SyncDecision {
            content: current.to_string(),
            write: true,
            baseline: current.to_string(),
            applied: 1,
            skipped: 0,
        };
    }
    if content_equivalent(base, current) {
        return SyncDecision {
            content: local.to_string(),
            write: false,
            baseline: base.to_string(),
            applied: 0,
            skipped: 0,
        };
    }
    let merged = merge_builtin_changes(local, base, current);
    let write = !content_equivalent(&merged.content, local);
    SyncDecision {
        content: if write {
            merged.content
        } else {
            local.to_string()
        },
        write,
        baseline: current.to_string(),
        applied: merged.applied,
        skipped: merged.skipped,
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    #[test]
    fn diff_marks_local_removal_and_builtin_addition() {
        let diff = diff_lines("a\nlocal\nc", "a\nnew\nc");
        assert!(
            diff.iter()
                .any(|line| line.kind == DiffKind::Removed && line.text == "local")
        );
        assert!(
            diff.iter()
                .any(|line| line.kind == DiffKind::Added && line.text == "new")
        );
    }

    #[test]
    fn merge_keeps_disjoint_local_and_builtin_lines() {
        let merged = merge_keep_local("a\nlocal\nc", "a\nnew\nc");
        assert_eq!(merged.conflicts, 1);
        assert!(merged.content.contains("local"));
        assert!(merged.content.contains("new"));
    }

    #[test]
    fn merge_without_conflict_applies_new_builtin_lines() {
        let merged = merge_keep_local("a\nc", "a\nb\nc");
        assert_eq!(merged.conflicts, 0);
        assert_eq!(merged.content, "a\nb\nc");
    }
}

/// 内置模板清单：`(名字, 当前内容, 历史版本内容)`
///
/// 新增加固时，把被替换掉的旧文本追加进历史版本列表——这样从
/// 上一版升级上来的实例能自动迁移，而用户改过的模板不会被覆盖。
#[allow(clippy::type_complexity)]
fn defaults() -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    macro_rules! tpl {
        ($name:literal, $file:literal) => {
            ($name, include_str!($file), vec![])
        };
        ($name:literal, $file:literal, $($old:expr),+ $(,)?) => {
            ($name, include_str!($file), vec![$($old),+])
        };
    }
    vec![
        tpl!(
            "core_rules",
            "../../defaults/core_rules.prompt",
            PREV_CORE_RULES_BEFORE_ACTIVITY
        ),
        tpl!(
            "voice",
            "../../defaults/voice.prompt",
            PREV_VOICE_BEFORE_SPEAK_GATE,
            PREV_VOICE_BEFORE_BATCH_DECISION,
            PREV_VOICE_BEFORE_HAND_FEEL,
            PREV_VOICE_BEFORE_PLAN_COMPLETION
        ),
        tpl!(
            "task_progress",
            "../../defaults/task_progress.prompt",
            PREV_TASK_PROGRESS_BEFORE_SELF_LOOP_FIX
        ),
        tpl!("crisis_ai_detect", "../../defaults/crisis_ai_detect.prompt"),
        tpl!("memory_review", "../../defaults/memory_review.prompt"),
        tpl!("memory_extract", "../../defaults/memory_extract.prompt"),
        tpl!("memory_summarize", "../../defaults/memory_summarize.prompt"),
        tpl!("vision_describe", "../../defaults/vision_describe.prompt"),
        tpl!("daily_plan", "../../defaults/daily_plan.prompt"),
        tpl!("weekly_plan", "../../defaults/weekly_plan.prompt"),
        tpl!("monthly_plan", "../../defaults/monthly_plan.prompt"),
        tpl!("learn_style", "../../defaults/learn_style.prompt"),
        tpl!(
            "sticker_content_filtration",
            "../../defaults/sticker_content_filtration.prompt"
        ),
        tpl!(
            "history_attention",
            "../../defaults/history_attention.prompt"
        ),
        tpl!("attention_drift", "../../defaults/attention_drift.prompt"),
        tpl!(
            "reply_effect_judge",
            "../../defaults/reply_effect_judge.prompt"
        ),
        tpl!(
            "self_review",
            "../../defaults/self_review.prompt",
            PREV_SELF_REVIEW_BEFORE_TEXT_COVERAGE,
            PREV_SELF_REVIEW_BEFORE_THOUGHT_LEAK
        ),
    ]
}

/// 活动与真实世界规则加入前的内置版本。
const PREV_CORE_RULES_BEFORE_ACTIVITY: &str =
    include_str!("../../defaults/legacy/core_rules.pre-activity.prompt");

/// 上一版内置 `voice.prompt`（"发言守门"加固之前）
///
/// 用于识别"用户没动过的旧内置模板"并自动升级。用户自定义过的
/// prompt 内容不会等于这段文本，因此不会被覆盖。
const PREV_VOICE_BEFORE_SPEAK_GATE: &str =
    include_str!("../../defaults/legacy/voice.pre-speak-gate.prompt");

/// 上一版内置 `voice.prompt`（接话手感加固之前）
const PREV_VOICE_BEFORE_HAND_FEEL: &str =
    include_str!("../../defaults/legacy/voice.pre-hand-feel.prompt");

/// 上一版内置 `task_progress.prompt`（自我强化环修复之前）
const PREV_TASK_PROGRESS_BEFORE_SELF_LOOP_FIX: &str =
    include_str!("../../defaults/legacy/task_progress.pre-self-loop-fix.prompt");

/// 上一版内置 `voice.prompt`（"一批消息是一段话"之前）
const PREV_VOICE_BEFORE_BATCH_DECISION: &str =
    include_str!("../../defaults/legacy/voice.pre-batch-decision.prompt");

/// 上一版内置 voice.prompt（强化计划完成工具提示之前）
const PREV_VOICE_BEFORE_PLAN_COMPLETION: &str =
    include_str!("../../defaults/legacy/voice.pre-plan-completion.prompt");

/// 上一版内置 `self_review.prompt`（补充纯文本回复审阅说明之前）
const PREV_SELF_REVIEW_BEFORE_TEXT_COVERAGE: &str =
    include_str!("../../defaults/legacy/self_review.pre-text-coverage.prompt");

/// 上一版内置 self_review.prompt（补充“内心活动不是发言”之前）
const PREV_SELF_REVIEW_BEFORE_THOUGHT_LEAK: &str =
    include_str!("../../defaults/legacy/self_review.pre-thought-leak.prompt");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_content_needs_no_write() {
        let decision = sync_existing("当前\n", Some("当前\n"), "当前\n", &[]);
        assert!(!decision.write);
        assert_eq!(decision.content, "当前\n");
        assert_eq!(decision.baseline, "当前\n");
    }

    #[test]
    fn untouched_prompt_is_upgraded() {
        let decision = sync_existing("旧版\n", Some("旧版\n"), "新版\n", &[]);
        assert!(decision.write);
        assert_eq!(decision.content, "新版\n");
        assert_eq!(decision.baseline, "新版\n");
    }

    #[test]
    fn first_sync_upgrades_untouched_legacy_without_baseline() {
        let decision = sync_existing("旧版\n", None, "新版\n", &["旧版\n"]);
        assert!(decision.write);
        assert_eq!(decision.content, "新版\n");
        assert_eq!(decision.baseline, "新版\n");
    }

    #[test]
    fn first_sync_preserves_modified_prompt_without_baseline() {
        let decision = sync_existing("我的修改\n", None, "新版\n", &["旧版\n"]);
        assert!(!decision.write);
        assert_eq!(decision.content, "我的修改\n");
        assert_eq!(decision.baseline, "新版\n");
    }

    #[test]
    fn locally_modified_prompt_is_kept_when_builtin_unchanged() {
        let decision = sync_existing("我的修改\n", Some("旧版\n"), "旧版\n", &[]);
        assert!(!decision.write);
        assert_eq!(decision.content, "我的修改\n");
        assert_eq!(decision.baseline, "旧版\n");
    }

    #[test]
    fn line_ending_only_difference_is_treated_as_untouched() {
        let decision = sync_existing("a\r\nb\r\n", Some("a\nb\n"), "new\n", &[]);
        assert!(decision.write);
        assert_eq!(decision.content, "new\n");
    }

    #[test]
    fn local_edits_are_kept_while_clean_upstream_changes_are_merged() {
        let decision = sync_existing(
            "a\nLOCAL\nc\nd\n",
            Some("a\nb\nc\nd\n"),
            "a\nb\nc\nd\nnew\n",
            &[],
        );
        assert!(decision.write);
        assert_eq!(decision.content, "a\nLOCAL\nc\nd\nnew\n");
        assert_eq!(decision.applied, 1);
        assert_eq!(decision.skipped, 0);
        assert_eq!(decision.baseline, "a\nb\nc\nd\nnew\n");
    }

    #[test]
    fn conflicting_local_edits_win_and_other_updates_apply() {
        let decision = sync_existing(
            "a\nLOCAL\nc\nd\n",
            Some("a\nb\nc\nd\n"),
            "a\nNEW\nc\nD\n",
            &[],
        );
        assert!(decision.write);
        assert_eq!(decision.content, "a\nLOCAL\nc\nD\n");
        assert_eq!(decision.applied, 1);
        assert_eq!(decision.skipped, 1);
    }

    #[test]
    fn upstream_deletion_applies_to_untouched_region() {
        let merged = merge_builtin_changes("a\nb\nc\ncustom\n", "a\nb\nc\n", "a\nc\n");
        assert_eq!(merged.content, "a\nc\ncustom\n");
        assert_eq!(merged.applied, 1);
        assert_eq!(merged.skipped, 0);
    }

    #[test]
    fn upstream_append_is_skipped_when_local_appended_same_place() {
        let merged = merge_builtin_changes("a\nb\nmine\n", "a\nb\n", "a\nb\nplugin\n");
        assert_eq!(merged.content, "a\nb\nmine\n");
        assert_eq!(merged.applied, 0);
        assert_eq!(merged.skipped, 1);
    }

    #[test]
    fn local_inserted_section_survives_unrelated_upstream_change() {
        let merged = merge_builtin_changes("a\nMY\nb\nc\n", "a\nb\nc\n", "a\nb\nC\n");
        assert_eq!(merged.content, "a\nMY\nb\nC\n");
        assert_eq!(merged.applied, 1);
        assert_eq!(merged.skipped, 0);
    }

    #[test]
    fn empty_local_file_does_not_panic_on_upstream_append() {
        let merged = merge_builtin_changes("", "a\n", "a\nnew\n");
        assert_eq!(merged.content, "");
        assert_eq!(merged.applied, 0);
        assert_eq!(merged.skipped, 1);
    }

    #[test]
    fn ensure_defaults_syncs_missing_files_and_cleans_obsolete_untouched_prompt() {
        let root = std::env::temp_dir().join(format!("ai_chat_prompt_sync_{}", std::process::id()));
        if root.exists() {
            let _ = std::fs::remove_dir_all(&root);
        }
        let prompts = root.join("prompts");
        std::fs::create_dir_all(&prompts).expect("创建临时 prompt 目录");

        let mut templates = std::collections::HashMap::new();
        PromptManager::ensure_defaults(&root, &prompts, &mut templates);
        for (name, current, _) in defaults() {
            let path = prompts.join(format!("{name}.prompt"));
            assert_eq!(
                std::fs::read_to_string(&path).expect("读取已同步模板"),
                current
            );
            assert_eq!(templates.get(name).map(String::as_str), Some(current));
        }
        let manifest_path = root.join("prompt_sync.json");
        let mut manifest: std::collections::HashMap<String, String> =
            crate::util::load_at(&manifest_path, "prompt_sync_test");
        assert_eq!(manifest.len(), defaults().len());

        let custom = "本地改过的 voice 模板\n";
        std::fs::write(prompts.join("voice.prompt"), custom).expect("写入本地修改");
        let mut templates_after_custom = std::collections::HashMap::new();
        PromptManager::ensure_defaults(&root, &prompts, &mut templates_after_custom);
        assert_eq!(
            std::fs::read_to_string(prompts.join("voice.prompt")).expect("读取本地修改"),
            custom
        );
        assert_eq!(
            templates_after_custom.get("voice").map(String::as_str),
            Some(custom)
        );

        std::fs::write(prompts.join("obsolete.prompt"), "旧内置\n").expect("写入旧模板");
        manifest.insert("obsolete".to_string(), "旧内置\n".to_string());
        crate::util::save_at(&manifest_path, "prompt_sync_test", &manifest);
        let mut templates_after_cleanup = std::collections::HashMap::new();
        PromptManager::ensure_defaults(&root, &prompts, &mut templates_after_cleanup);
        assert!(!prompts.join("obsolete.prompt").exists());
        let cleaned: std::collections::HashMap<String, String> =
            crate::util::load_at(&manifest_path, "prompt_sync_test");
        assert!(!cleaned.contains_key("obsolete"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn voice_history_keeps_the_pre_hand_feel_draft() {
        let (_, current, history) = defaults()
            .into_iter()
            .find(|(name, _, _)| *name == "voice")
            .expect("voice 模板应当存在");
        assert!(
            history.contains(&PREV_VOICE_BEFORE_HAND_FEEL),
            "接话手感之前的 voice.prompt 必须留在历史表里"
        );
        assert_ne!(PREV_VOICE_BEFORE_HAND_FEEL, current);
    }

    #[test]
    fn every_builtin_template_has_a_name_and_content() {
        for (name, current, previous) in defaults() {
            assert!(!name.is_empty());
            assert!(!current.is_empty(), "模板 {name} 内容为空");
            for old in previous {
                assert_ne!(old, current, "模板 {name} 的历史版本与当前版本相同");
            }
        }
    }
}
