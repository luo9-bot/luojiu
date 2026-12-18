//! 睡前整理（digest）：一天结束前的一次自我沉淀
//!
//! 从 `voice` 主模块拆出的独立一层：`digest_tools` 定义她睡前能调用的工具，
//! `digest_think` 用同一次调用完成回忆、写日记、修人物档案与立愿。
//! 它与表达、回神共用 `crate::ai` 的工具循环，但不共享任何状态。

use std::cell::RefCell;

use tracing::info;

use crate::ai::{Tool, ToolOutcome, run_tool_loop};

use super::{build_system, finish_tool};

/// 日记草稿（她亲笔）
#[derive(Debug, Clone)]
pub(crate) struct DiaryDraft {
    pub content: String,
    pub feeling: Option<String>,
    pub about: Option<u64>,
}

/// 人物档案修订（她亲笔，只带新内容）
#[derive(Debug, Clone)]
pub(crate) struct PersonUpdate {
    pub user_id: u64,
    pub impression: Option<String>,
    pub my_feeling: Option<String>,
    pub mode: Option<String>,
    pub address: Option<String>,
    pub want_to_say_add: Option<String>,
}

/// 心事草稿（她亲笔）
#[derive(Debug, Clone)]
pub(crate) struct LoopDraft {
    pub content: String,
    pub about_user: Option<u64>,
    pub in_secs: Option<u64>,
}

/// 目标草稿（她亲笔）：睡前整理时立下的长期愿望
#[derive(Debug, Clone)]
pub(crate) struct GoalDraft {
    pub text: String,
    pub parent_id: Option<u64>,
    /// 多久之后到期（秒）
    pub deadline_in_secs: Option<u64>,
    pub priority: Option<u8>,
}

/// 想法草稿（她亲笔）：新冒出来的念头
#[derive(Debug, Clone)]
pub(crate) struct IdeaDraft {
    pub text: String,
    pub excitement: Option<u8>,
}

/// 愿望推进（她亲笔）：目标进度更新或收尾
#[derive(Debug, Clone)]
pub(crate) struct WishUpdate {
    pub goal_id: u64,
    pub progress: Option<u8>,
    pub achieved: Option<bool>,
}

/// 睡前整理的完整产物
#[derive(Debug, Default)]
pub(crate) struct DigestOutcome {
    pub inner: Vec<String>,
    pub diary: Vec<DiaryDraft>,
    pub persons: Vec<PersonUpdate>,
    pub loops: Vec<LoopDraft>,
    /// 自我认识草稿（她亲笔，滤壳后落库）
    pub beliefs: Vec<String>,
    /// 给明天的她的小结（入流 Digested）
    pub compress: Option<String>,
    /// 愿望：新目标 / 新念头 / 目标推进
    pub goal_drafts: Vec<GoalDraft>,
    pub idea_drafts: Vec<IdeaDraft>,
    pub wish_updates: Vec<WishUpdate>,
}

fn digest_tools() -> Vec<Tool> {
    vec![
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "write_diary".to_string(),
                description: "写日记（3~8 条，记给自己看的，不是汇报）。每条带情绪词和涉及的人。"
                    .to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "entries": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "content": {"type": "string", "description": "日记内容，第一人称"},
                                    "feeling": {"type": "string", "description": "情绪词"},
                                    "about": {"type": "integer", "description": "（可选）主要涉及的人的 QQ 号"}
                                },
                                "required": ["content"]
                            }
                        }
                    },
                    "required": ["entries"]
                }),
            },
        },
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "update_person".to_string(),
                description: "修订对某个人的档案。只写今天有新内容的字段；没有新认识的人就不用调。"
                    .to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "user_id": {"type": "integer"},
                        "impression": {"type": "string", "description": "（可选）更新主观印象"},
                        "my_feeling": {"type": "string", "description": "（可选）更新你的感觉"},
                        "mode": {"type": "string", "description": "（可选）更新相处模式"},
                        "address": {"type": "string", "description": "（可选）更新称呼"},
                        "want_to_say_add": {"type": "string", "description": "（可选）新增一件想对他说的事"}
                    },
                    "required": ["user_id"]
                }),
            },
        },
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "add_loop".to_string(),
                description: "登记心事：没说完的话、答应的事、好奇的问题、放不下的情绪。"
                    .to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "content": {"type": "string", "description": "用你自己的话说惦记什么"},
                        "about_user": {"type": "integer", "description": "（可选）关于谁"},
                        "in_secs": {"type": "integer", "description": "（可选）多久后提醒自己，默认一天"}
                    },
                    "required": ["content"]
                }),
            },
        },
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "add_belief".to_string(),
                description:
                    "登记一条对自己的新认识（今天确实发生了让你这样想的事才写；没有就不写）。"
                        .to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "belief": {"type": "string", "description": "第一人称，比如「我发现自己在意一个人的事，比在意自己的事记得还牢」"}
                    },
                    "required": ["belief"]
                }),
            },
        },
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "come_up_goal".to_string(),
                description:
                    "立一个愿望：你真的想要的东西（不是任务，是想要）。已经在心里的事不用重复立。"
                        .to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "text": {"type": "string", "description": "用你自己的话说你想要什么"},
                        "parent_id": {"type": "integer", "description": "（可选）这是哪个更大目标（#id）的一部分"},
                        "deadline_in_secs": {"type": "integer", "description": "（可选）想给自己多久（秒）"},
                        "priority": {"type": "integer", "description": "（可选）重要程度 1~10"}
                    },
                    "required": ["text"]
                }),
            },
        },
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "come_up_idea".to_string(),
                description: "记一个念头：突然想试一试的主意，还没到立目标的程度。".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "text": {"type": "string", "description": "念头的内容"},
                        "excitement": {"type": "integer", "description": "（可选）这个念头让你有多兴奋 1~10"}
                    },
                    "required": ["text"]
                }),
            },
        },
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "update_wish".to_string(),
                description: "更新你的愿望进度：某个目标有进展了、实现了，或者不想再要了。"
                    .to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "goal_id": {"type": "integer", "description": "目标的 #id"},
                        "progress": {"type": "integer", "description": "（可选）现在的进度 0~100，到 100 自动算实现"},
                        "achieved": {"type": "boolean", "description": "（可选）true=实现了，false=放下不要了"}
                    },
                    "required": ["goal_id"]
                }),
            },
        },
        Tool {
            tool_type: "function".to_string(),
            function: crate::ai::FunctionDef {
                name: "compress".to_string(),
                description: "把今天压缩成一段给明天的你的小结（之前的我）。".to_string(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "summary": {"type": "string"}
                    },
                    "required": ["summary"]
                }),
            },
        },
        finish_tool(),
    ]
}

/// 睡前整理：两阶段——先写内心，再用工具整理今天
pub(crate) fn digest_think(input: &str) -> DigestOutcome {
    let identity = crate::mind::self_model::identity_text();
    let system = build_system("", &identity);

    // 阶段一：内心活动
    let phase1 = format!("{input}\n\n先把此刻心里真实的活动写下来（1~3 条，每行一条，第一人称）。");
    let inner_text = match crate::ai::chat(&system, "", &phase1) {
        Ok(text) => text,
        Err(e) => {
            info!(error = %e, "voice: digest phase1 failed");
            return DigestOutcome::default();
        }
    };
    let inner: Vec<String> = inner_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(3)
        .map(str::to_string)
        .collect();

    // 阶段二：整理工具循环
    let outcome: RefCell<DigestOutcome> = RefCell::new(DigestOutcome {
        inner: inner.clone(),
        ..Default::default()
    });

    let decision_content = format!(
        "{input}\n\n（刚才你心里想的是：{}）\n\n现在睡前整理：写日记、修订今天互动过的人的档案、登记心事、给明天的自己留一段小结。今天有什么真的想要的东西，也可以立个愿望（come_up_goal）或记个念头（come_up_idea）；心里的事有进展就用 update_wish 更新。都做完后 finish。",
        if inner.is_empty() {
            "没什么特别的".to_string()
        } else {
            inner.join(" / ")
        }
    );
    let history = vec![("user".to_string(), input.to_string())];

    let _ = run_tool_loop(
        &system,
        &history,
        &decision_content,
        &[],
        &digest_tools(),
        6,
        |name, args| {
            let mut out = outcome.borrow_mut();
            match name {
                "write_diary" => {
                    if let Some(entries) = args.get("entries").and_then(|v| v.as_array()) {
                        for entry in entries {
                            let content = entry
                                .get("content")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if content.is_empty() {
                                continue;
                            }
                            out.diary.push(DiaryDraft {
                                content,
                                feeling: entry
                                    .get("feeling")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_string),
                                about: entry.get("about").and_then(|v| v.as_u64()),
                            });
                        }
                    }
                    ToolOutcome::Continue("日记已收下。".into())
                }
                "update_person" => {
                    let uid = args.get("user_id").and_then(|v| v.as_u64()).unwrap_or(0);
                    if uid == 0 {
                        return ToolOutcome::Continue("update_person 需要 user_id。".into());
                    }
                    let has_any = [
                        "impression",
                        "my_feeling",
                        "mode",
                        "address",
                        "want_to_say_add",
                    ]
                    .iter()
                    .any(|k| {
                        args.get(k)
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| !s.trim().is_empty())
                    });
                    if !has_any {
                        return ToolOutcome::Continue("没有要更新的内容。".into());
                    }
                    let get = |k: &str| {
                        args.get(k)
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    };
                    out.persons.push(PersonUpdate {
                        user_id: uid,
                        impression: get("impression"),
                        my_feeling: get("my_feeling"),
                        mode: get("mode"),
                        address: get("address"),
                        want_to_say_add: get("want_to_say_add"),
                    });
                    ToolOutcome::Continue("档案修订已收下。".into())
                }
                "add_loop" => {
                    let content = args
                        .get("content")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if content.is_empty() {
                        return ToolOutcome::Continue("add_loop 需要 content。".into());
                    }
                    out.loops.push(LoopDraft {
                        content,
                        about_user: args.get("about_user").and_then(|v| v.as_u64()),
                        in_secs: args.get("in_secs").and_then(|v| v.as_u64()),
                    });
                    ToolOutcome::Continue("心事已记下。".into())
                }
                "add_belief" => {
                    let belief = args
                        .get("belief")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if belief.is_empty() {
                        return ToolOutcome::Continue("add_belief 需要 belief。".into());
                    }
                    out.beliefs.push(belief);
                    ToolOutcome::Continue("这个认识已经记下了。".into())
                }
                "compress" => {
                    let summary = args
                        .get("summary")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if !summary.is_empty() {
                        out.compress = Some(summary);
                    }
                    ToolOutcome::Abort
                }
                "come_up_goal" => {
                    let text = args
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if text.is_empty() {
                        return ToolOutcome::Continue("come_up_goal 需要 text。".into());
                    }
                    out.goal_drafts.push(GoalDraft {
                        text,
                        parent_id: args.get("parent_id").and_then(|v| v.as_u64()),
                        deadline_in_secs: args.get("deadline_in_secs").and_then(|v| v.as_u64()),
                        priority: args.get("priority").and_then(|v| v.as_u64()).map(|v| v as u8),
                    });
                    ToolOutcome::Continue("这个愿望已经放在心上了。".into())
                }
                "come_up_idea" => {
                    let text = args
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if text.is_empty() {
                        return ToolOutcome::Continue("come_up_idea 需要 text。".into());
                    }
                    out.idea_drafts.push(IdeaDraft {
                        text,
                        excitement: args
                            .get("excitement")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as u8),
                    });
                    ToolOutcome::Continue("这个念头记下了。".into())
                }
                "update_wish" => {
                    let goal_id = args.get("goal_id").and_then(|v| v.as_u64()).unwrap_or(0);
                    if goal_id == 0 {
                        return ToolOutcome::Continue("update_wish 需要 goal_id。".into());
                    }
                    out.wish_updates.push(WishUpdate {
                        goal_id,
                        progress: args
                            .get("progress")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as u8),
                        achieved: args.get("achieved").and_then(|v| v.as_bool()),
                    });
                    ToolOutcome::Continue("愿望的进展记下了。".into())
                }
                "finish" => ToolOutcome::Abort,
                _ => ToolOutcome::Continue(
                    "未知工具，可用：write_diary、update_person、add_loop、add_belief、compress、come_up_goal、come_up_idea、update_wish、finish。"
                        .into(),
                ),
            }
        },
    );

    outcome.into_inner()
}

