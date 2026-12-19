//! Prompt 管理器：从 .prompt 文件加载模板，支持 {placeholder} 替换

use std::collections::HashMap;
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
        Self::ensure_defaults(&prompts_dir, &mut templates);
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

    /// 内置默认 prompt：文件不存在时写入；存在时判断能否随版本升级刷新
    ///
    /// 这里有一个容易踩的坑：plugin 更新只换二进制，数据目录里的
    /// `*.prompt` 是上一版写下的旧文本。早先的实现只在文件**不存在**时
    /// 写入，于是"发言守门"这类在默认 prompt 上的加固对已部署实例
    /// 完全不生效——旧 prompt 会一直用下去。
    ///
    /// 现在分三种情况：
    /// - 文件不存在 → 写入内置默认
    /// - 文件内容与内置默认相同 → 无需处理
    /// - 文件内容与内置默认不同，但等于**历史上某个内置版本** → 判定为
    ///   "上一版自己写的、用户没动过"，安全升级到新版本
    /// - 其它情况 → 判定为用户自定义，保持原样
    fn ensure_defaults(dir: &std::path::Path, templates: &mut HashMap<String, String>) {
        for (name, current, previous) in defaults() {
            let path = dir.join(format!("{name}.prompt"));
            let on_disk = std::fs::read_to_string(&path).ok();

            match on_disk {
                None => {
                    if let Err(error) = crate::util::atomic_write(&path, current) {
                        tracing::warn!(error = %error, "写盘失败");
                    }
                    templates.insert(name.to_string(), current.to_string());
                }
                Some(content) => {
                    let decision = decide_default(&content, current, &previous);
                    if decision.writes_file() {
                        if let Err(error) = crate::util::atomic_write(&path, current) {
                            tracing::warn!(error = %error, "写盘失败");
                        }
                        if decision == DefaultDecision::Upgrade {
                            tracing::info!(name, "prompt: 内置模板已升级到当前版本");
                        }
                    }
                    let effective = match decision {
                        DefaultDecision::KeepUser => content,
                        _ => current.to_string(),
                    };
                    templates.insert(name.to_string(), effective);
                }
            }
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

/// 数据目录里已有的模板该怎么处理
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefaultDecision {
    /// 与内置默认一致，无需处理
    Current,
    /// 是旧版内置文本、用户没改过 → 随版本升级
    Upgrade,
    /// 用户自定义 → 尊重，不覆盖
    KeepUser,
}

impl DefaultDecision {
    fn writes_file(self) -> bool {
        self == Self::Upgrade
    }
}

/// 决定磁盘上的模板内容是否需要被内置默认替换
///
/// 纯函数，便于对升级/保留两条路径分别做测试。
fn decide_default(on_disk: &str, current: &str, previous: &[&str]) -> DefaultDecision {
    if on_disk == current {
        DefaultDecision::Current
    } else if previous.contains(&on_disk) {
        DefaultDecision::Upgrade
    } else {
        DefaultDecision::KeepUser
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
        tpl!("core_rules", "../../defaults/core_rules.prompt"),
        tpl!(
            "voice",
            "../../defaults/voice.prompt",
            PREV_VOICE_BEFORE_SPEAK_GATE,
            PREV_VOICE_BEFORE_BATCH_DECISION,
            PREV_VOICE_BEFORE_HAND_FEEL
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
        tpl!("self_review", "../../defaults/self_review.prompt"),
    ]
}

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

#[cfg(test)]
mod tests {
    use super::*;

    const CURRENT: &str = "当前版本的内置模板";
    const LEGACY: &str = "上一版的内置模板";

    #[test]
    fn identical_content_needs_no_action() {
        assert_eq!(
            decide_default(CURRENT, CURRENT, &[LEGACY]),
            DefaultDecision::Current
        );
    }

    #[test]
    fn untouched_legacy_default_is_upgraded() {
        // 部署实例里是上一版写下的文件，用户没动过 → 应当升级，
        // 否则默认 prompt 上的加固永远到不了线上
        assert_eq!(
            decide_default(LEGACY, CURRENT, &[LEGACY]),
            DefaultDecision::Upgrade
        );
        assert!(DefaultDecision::Upgrade.writes_file());
    }

    #[test]
    fn user_customized_template_is_never_overwritten() {
        let mine = "我自己改过的模板，跟你内置的都不一样";
        assert_eq!(
            decide_default(mine, CURRENT, &[LEGACY]),
            DefaultDecision::KeepUser
        );
        assert!(!DefaultDecision::KeepUser.writes_file());
    }

    #[test]
    fn history_is_honoured_across_multiple_versions() {
        let older = "更早的一版";
        assert_eq!(
            decide_default(older, CURRENT, &[LEGACY, older]),
            DefaultDecision::Upgrade,
            "任意历史版本都应被识别为可升级"
        );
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
