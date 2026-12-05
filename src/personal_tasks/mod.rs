//! 个人任务系统：把计划和社交承诺转化为可推进的执行状态。

use serde::{Deserialize, Serialize};
use std::fs;
use tracing::debug;

const MAX_ACTIVE_TASKS: usize = 30;
const MAX_FINISHED_TASKS: usize = 20;
const FOLLOW_UP_DELAY_SECS: u64 = 4 * 3600;
const MAX_FOLLOW_UPS: u8 = 2;
/// 每项任务保留的进展行数上限
const MAX_PROGRESS_LINES: usize = 8;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskStatus {
    Pending,
    InProgress,
    WaitingForPerson,
    Completed,
    Snoozed,
    Abandoned,
}

impl TaskStatus {
    fn is_active(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::InProgress | Self::WaitingForPerson | Self::Snoozed
        )
    }

    /// 面向提示词与管理台的短标签
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pending => "待处理",
            Self::InProgress => "进行中",
            Self::WaitingForPerson => "等对方回应",
            Self::Completed => "已完成",
            Self::Snoozed => "暂缓",
            Self::Abandoned => "已放下",
        }
    }

    /// 稳定标识：前端筛选与管理台 JSON 共用，不用中文标签当键
    pub(crate) fn slug(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::WaitingForPerson => "waiting_for_person",
            Self::Completed => "completed",
            Self::Snoozed => "snoozed",
            Self::Abandoned => "abandoned",
        }
    }

    /// 全部状态，按"还在推进 → 已了结"排序（管理台计数用）
    const ALL: [TaskStatus; 6] = [
        TaskStatus::Pending,
        TaskStatus::InProgress,
        TaskStatus::WaitingForPerson,
        TaskStatus::Snoozed,
        TaskStatus::Completed,
        TaskStatus::Abandoned,
    ];
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PersonalTask {
    pub id: u64,
    pub title: String,
    pub status: TaskStatus,
    pub associated_user: u64,
    pub associated_group: u64,
    pub review_at: u64,
    pub follow_up_count: u8,
    pub progress: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TaskStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    tasks: Vec<PersonalTask>,
}

fn store_path() -> std::path::PathBuf {
    crate::config::data_dir().join("personal_tasks.json")
}

fn load() -> TaskStore {
    fs::read_to_string(store_path())
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

fn save(store: &TaskStore) {
    if let Ok(content) = serde_json::to_string_pretty(store)
        && let Err(error) = crate::util::atomic_write(store_path(), content)
    {
        tracing::warn!(error = %error, "写盘失败");
    }
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(ch))
        .collect::<String>()
        .to_lowercase()
}

fn titles_similar(left: &str, right: &str) -> bool {
    let left = normalized(left);
    let right = normalized(right);
    left.len() >= 4 && right.len() >= 4 && (left.contains(&right) || right.contains(&left))
}

/// 新增任务；相同未完成事项只补充进展，避免把同一个念头拆成多项任务。
pub(crate) fn add_or_reinforce(
    title: &str,
    associated_user: u64,
    associated_group: u64,
) -> Option<PersonalTask> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 80 {
        return None;
    }

    let now = crate::util::now_secs();
    let mut store = load();
    if let Some(task) = store.tasks.iter_mut().find(|task| {
        task.status.is_active()
            && task.associated_user == associated_user
            && task.associated_group == associated_group
            && titles_similar(&task.title, title)
    }) {
        // 不把提取模型的原话再写回进展：它下一轮会读到这行，
        // 于是"再次确认：X"层层复制成 #20 那种滚雪球式进展。
        task.progress.push("又被提起一次".to_string());
        task.progress.truncate(MAX_PROGRESS_LINES);
        let result = task.clone();
        save(&store);
        return Some(result);
    }

    let active_count = store
        .tasks
        .iter()
        .filter(|task| task.status.is_active())
        .count();
    if active_count >= MAX_ACTIVE_TASKS {
        debug!(title, "personal_tasks: active task limit reached");
        return None;
    }

    store.next_id += 1;
    let task = PersonalTask {
        id: store.next_id,
        title: title.to_string(),
        status: if associated_user > 0 {
            TaskStatus::InProgress
        } else {
            TaskStatus::Pending
        },
        associated_user,
        associated_group,
        review_at: now,
        follow_up_count: 0,
        progress: vec![format!("创建：{}", title)],
    };
    store.tasks.push(task.clone());
    save(&store);
    debug!(task_id = task.id, title, "personal_tasks: created");
    Some(task)
}

/// 收到关联对象的新消息。等待任务被真正的外部事件推进，而不是自动猜测完成。
///
/// 只登记"对方有回音"这件事供后续复盘，不再把任务立刻翻回进行中：
/// 自动复活会让一件对方根本没接的事无限循环（等 → 复活 → 跟进 → 再等）。
pub(crate) fn note_user_message(user_id: u64, group_id: u64, message: &str) {
    let mut store = load();
    let now = crate::util::now_secs();
    let mut changed = false;
    for task in &mut store.tasks {
        if task.status == TaskStatus::WaitingForPerson
            && task.associated_user == user_id
            && task.associated_group == group_id
        {
            task.review_at = now;
            task.progress.push(format!(
                "对方回复：{}",
                message.chars().take(40).collect::<String>()
            ));
            task.progress.truncate(MAX_PROGRESS_LINES);
            changed = true;
        }
    }
    if changed {
        save(&store);
        debug!(
            user_id,
            group_id, "personal_tasks: waiting task marked reviewable by reply"
        );
    }
}

/// 到期任务不会凭空完成：等待超过重试上限就彻底放下，其余回到待决定状态。
///
/// `follow_up_count` 必须在这里真正累加——它曾经只被读取、从不写入，
/// 于是"等待超时 → 决定跟进 → 再等待"形成一个永不终止的环，
/// 表现就是她隔几小时又来催同一件事。到达上限后直接 Abandoned：
/// 真人不会为一件没回音的事无限排期。
pub(crate) fn review_due_tasks() {
    let mut store = load();
    let now = crate::util::now_secs();
    let mut changed = false;
    for task in &mut store.tasks {
        if !task.status.is_active() || task.review_at > now {
            continue;
        }
        match task.status {
            TaskStatus::WaitingForPerson if task.follow_up_count >= MAX_FOLLOW_UPS => {
                task.status = TaskStatus::Abandoned;
                task.review_at = 0;
                task.progress.push("放下：对方一直没接".to_string());
                changed = true;
            }
            TaskStatus::WaitingForPerson => {
                task.follow_up_count += 1;
                task.status = TaskStatus::InProgress;
                task.progress
                    .push(format!("等待超时（第 {} 次）", task.follow_up_count));
                changed = true;
            }
            TaskStatus::Snoozed => {
                task.status = TaskStatus::Pending;
                task.progress.push("重新考虑：是否继续处理".to_string());
                changed = true;
            }
            _ => {}
        }
        if changed {
            task.progress.truncate(MAX_PROGRESS_LINES);
        }
    }
    if changed {
        retain_finished(&mut store);
        save(&store);
    }
}

fn mark_waiting_for_person(task_id: u64) {
    let mut store = load();
    let now = crate::util::now_secs();
    if let Some(task) = store.tasks.iter_mut().find(|task| task.id == task_id) {
        if task.associated_user == 0 {
            return;
        }
        task.status = TaskStatus::WaitingForPerson;
        task.review_at = now + FOLLOW_UP_DELAY_SECS;
        task.progress.push("已约定，等待对方回应".to_string());
        task.progress.truncate(MAX_PROGRESS_LINES);
        save(&store);
    }
}

/// 从一次真实对话中提取她答应下来的事项。模型只能给出候选，本模块负责绑定对象和存储。
///
/// 只把**对方说的话**交给提取模型：她自己的回复是模型生成的文本，不是
/// 现实里发生过的约定。把她的回复一起喂进来，等于让模型把自己写下的
/// 一句话提升成"她的待办"，再在下一次提取时看见自己上轮的产物——
/// 这是一条自我强化回路（真实表现：同一件事被反复"再次确认"、
/// 凭空长出"确认明天时间"这类她从未答应过的任务）。
///
/// 传入的 `user_message` 应当已经包含对话上下文（见调用方），
/// 提取器据此判断"对方是不是真的提出了约定"。
pub(crate) fn extract_from_conversation(user_id: u64, group_id: u64, user_message: &str) {
    let context = format!("# 对方刚说\n{user_message}");
    let result = crate::ai::analyze_with_tools(
        &crate::prompt::PromptManager::get().raw("task_progress"),
        &context,
        &[crate::ai::task_progress_tool()],
    );
    let Ok(parsed) = result else {
        return;
    };
    let Some(tasks) = parsed.get("tasks").and_then(|value| value.as_array()) else {
        return;
    };
    for candidate in tasks.iter().take(2) {
        let title = candidate
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let next_action = candidate
            .get("next_action")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let waiting = candidate
            .get("waiting_for_person")
            .and_then(crate::ai::parse_bool)
            .unwrap_or(false);
        if title.is_empty() || next_action.is_empty() {
            continue;
        }
        let task_user = if waiting { user_id } else { 0 };
        let task_group = if waiting { group_id } else { 0 };
        if let Some(task) = add_or_reinforce(title, task_user, task_group)
            && waiting
        {
            mark_waiting_for_person(task.id);
        }
    }
}

fn retain_finished(store: &mut TaskStore) {
    let mut finished = store
        .tasks
        .iter()
        .filter(|task| !task.status.is_active())
        .count();
    while finished > MAX_FINISHED_TASKS {
        if let Some(index) = store.tasks.iter().position(|task| !task.status.is_active()) {
            store.tasks.remove(index);
            finished -= 1;
        } else {
            break;
        }
    }
}

// ── 读取侧：承诺回到她眼前 ──────────────────────────────────────
//
// 到这里为止，个人任务只有写入与到期复核：提取出来的承诺落进
// `personal_tasks.json`，然后**再也没有人读它**。她答应过"明天提醒你"，
// 但下一次对话的提示词里没有这件事，于是承诺永远不会被提起。
// 这一节补的就是读取侧：提示词块（她自己的记忆）与管理台台账。

/// 提示词里最多列几条：承诺不是清单，全列出来会变成待办播报
const CONTEXT_LIMIT: usize = 3;

/// 与在场者相关：答应过这个人，或答应在这个群里
fn related(task: &PersonalTask, user_id: u64, group_id: u64) -> bool {
    (user_id > 0 && task.associated_user == user_id)
        || (group_id > 0 && task.associated_group == group_id)
}

/// 相关且还没了结的事项。
///
/// 排序是"该不该先提"：对眼前这个人的承诺在前，其次按待跟进时间。
/// 已了结的不进提示词——再列一遍等于让她重新决定一遍已经决定过的事。
fn relevant<'a>(tasks: &'a [PersonalTask], user_id: u64, group_id: u64) -> Vec<&'a PersonalTask> {
    let mut picked: Vec<&PersonalTask> = tasks
        .iter()
        .filter(|task| task.status.is_active() && related(task, user_id, group_id))
        .collect();
    picked.sort_by_key(|task| (task.associated_user != user_id, task.review_at));
    picked
}

/// 一条承诺在提示词里的样子：她的记忆，不是系统指令
fn task_line(task: &PersonalTask, now: u64) -> String {
    let mut notes: Vec<String> = Vec::new();
    if task.associated_user > 0 {
        notes.push(format!("对 QQ:{}", task.associated_user));
    }
    notes.push(task.status.label().to_string());
    if task.status == TaskStatus::WaitingForPerson && task.review_at <= now {
        notes.push("该问一句了".to_string());
    }
    format!("- {}（{}）", task.title, notes.join(" · "))
}

/// 渲染"你答应过的事"块；没有相关事项就不注入空块
fn render_block(picked: &[&PersonalTask], now: u64) -> Option<String> {
    if picked.is_empty() {
        return None;
    }
    let mut lines = vec!["你答应过的事：".to_string()];
    lines.extend(
        picked
            .iter()
            .take(CONTEXT_LIMIT)
            .map(|task| task_line(task, now)),
    );
    lines.push("（提不提、怎么提，你自己决定）".to_string());
    Some(lines.join("\n"))
}

/// 语音管线用：她在这段对话里答应过、还没了结的事
pub(crate) fn context_block(user_id: u64, group_id: u64) -> Option<String> {
    let store = load();
    let now = crate::util::now_secs();
    render_block(&relevant(&store.tasks, user_id, group_id), now)
}

/// 管理台台账：全部事项（未了结的在前）与按状态计数
pub(crate) fn snapshot() -> serde_json::Value {
    let store = load();
    snapshot_of(&store.tasks, crate::util::now_secs())
}

fn snapshot_of(tasks: &[PersonalTask], now: u64) -> serde_json::Value {
    let mut ordered: Vec<&PersonalTask> = tasks.iter().collect();
    ordered.sort_by_key(|task| (!task.status.is_active(), task.review_at));
    let items: Vec<serde_json::Value> = ordered
        .iter()
        .map(|task| {
            serde_json::json!({
                "id": task.id,
                "title": task.title,
                "status": task.status.slug(),
                "status_label": task.status.label(),
                "user": task.associated_user,
                "group": task.associated_group,
                "review_at": task.review_at,
                "overdue": task.status == TaskStatus::WaitingForPerson && task.review_at <= now,
                "follow_up_count": task.follow_up_count,
                "progress": task.progress,
            })
        })
        .collect();
    let mut counts = serde_json::Map::new();
    for status in TaskStatus::ALL {
        let count = tasks.iter().filter(|task| task.status == status).count();
        counts.insert(status.slug().to_string(), serde_json::json!(count));
    }
    serde_json::json!({ "tasks": items, "counts": counts, "now": now })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_titles_are_merged() {
        assert!(titles_similar("明天约小王见面", "约小王见面"));
        assert!(!titles_similar("去吃饭", "整理书架"));
    }

    fn task(
        id: u64,
        title: &str,
        status: TaskStatus,
        user: u64,
        group: u64,
        review_at: u64,
    ) -> PersonalTask {
        PersonalTask {
            id,
            title: title.to_string(),
            status,
            associated_user: user,
            associated_group: group,
            review_at,
            follow_up_count: 0,
            progress: Vec::new(),
        }
    }

    #[test]
    fn related_matches_person_or_group_only() {
        let item = task(1, "提醒带伞", TaskStatus::InProgress, 7, 9, 0);
        // 私聊里认人：这个人的承诺
        assert!(related(&item, 7, 0));
        // 群里认群：答应在这个群的事
        assert!(related(&item, 0, 9));
        assert!(!related(&item, 8, 0));
        assert!(!related(&item, 0, 8));
    }

    #[test]
    fn finished_work_is_never_offered_again() {
        let done = task(1, "查资料", TaskStatus::Completed, 7, 0, 0);
        let alive = task(2, "提醒带伞", TaskStatus::InProgress, 7, 0, 0);
        let tasks = vec![done, alive];
        let picked = relevant(&tasks, 7, 0);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].title, "提醒带伞");
    }

    #[test]
    fn block_lists_at_most_three_and_marks_overdue() {
        let now = 1_000_000;
        let waiting = task(
            1,
            "等对方回话",
            TaskStatus::WaitingForPerson,
            7,
            0,
            now - 10,
        );
        let repeated = [&waiting, &waiting, &waiting, &waiting, &waiting];
        let block = render_block(&repeated, now).expect("block");
        let lines: Vec<&str> = block.lines().collect();
        // 标题行 + 最多 3 条 + 结尾提示
        assert_eq!(lines.len(), 5);
        assert!(lines[1].contains("该问一句了"));
        assert!(lines[1].contains("对 QQ:7"));
    }

    #[test]
    fn no_related_work_means_no_block() {
        let tasks: Vec<&PersonalTask> = Vec::new();
        assert!(render_block(&tasks, 0).is_none());
    }

    #[test]
    fn snapshot_counts_every_status_and_flags_overdue() {
        let now = 1_000_000;
        let tasks = vec![
            task(
                1,
                "等对方回话",
                TaskStatus::WaitingForPerson,
                7,
                0,
                now - 10,
            ),
            task(2, "已办完", TaskStatus::Completed, 7, 0, 0),
            task(3, "接下来要做", TaskStatus::Pending, 0, 0, now + 10),
        ];
        let value = snapshot_of(&tasks, now);
        assert_eq!(value["counts"]["waiting_for_person"], 1);
        assert_eq!(value["counts"]["completed"], 1);
        assert_eq!(value["counts"]["pending"], 1);
        assert_eq!(value["tasks"][0]["overdue"], true);
        // 未了结的排在前面
        assert_eq!(value["tasks"][2]["status"], "completed");
    }
}
