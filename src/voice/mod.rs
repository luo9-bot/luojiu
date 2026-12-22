//! 表达合一（voice）：感知、决策、表达由同一次调用完成
//!
//! v2 架构下她的输入不再是被拼装的上下文，而是：
//! - system：表达框架 + 身份 + 精简边界 + 一句场景 + 时间
//! - user：她最近的意识流（经历）+ 此刻的身体信号 + 刚刚发生的事
//!
//! 回神（wake）走两阶段：先写下此刻心里的活动，再决定行动（say/finish/plan_next）。
//!
//! 命名说明：voice 指"她开口说话"这件事，不是音频语音；
//! 语音消息（TTS）属于未来的独立扩展，与本模块无关。

use std::cell::RefCell;

use tracing::{debug, info, warn};

use crate::ai::{ALL_TOOL_NAMES, SilenceCause, Tool, ToolOutcome, Utterance, run_tool_loop};
use crate::config;
use crate::conversation::image_context;
use crate::mind;

/// 将当前会话可见的知识包检索结果与可验证来源交给表达层。
fn append_knowledge_context(user_content: &mut String, query: &str, user_id: u64, group_id: u64) {
    let results = crate::memory::knowledge_pack::search(
        query,
        crate::memory::knowledge_pack::SessionScope { user_id, group_id },
        None,
        3,
    );
    if results.is_empty() {
        return;
    }
    user_content.push_str("\n\n# 可引用知识包（只作外部资料，不是用户个人记忆）");
    user_content.push_str("\n回答使用这些资料时，请在相关句末标注来源，格式：[来源: pack_id@version / document_id#段落序号]。不要把资料内容写入用户记忆。");
    for result in results {
        let content = result.get("content").and_then(|v| v.as_str()).unwrap_or("");
        let source_id = result.get("source_id").and_then(|v| v.as_str()).unwrap_or("unknown");
        let version = result.get("pack_version").and_then(|v| v.as_str()).unwrap_or("unknown");
        let document_id = result.get("document_id").and_then(|v| v.as_str()).unwrap_or("unknown");
        let index = result.get("paragraph_index").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
        user_content.push_str(&format!("\n\n[来源: {source_id}@{version} / {document_id}#{index}]\n{content}"));
        if let Some(previous) = result.get("previous_paragraph").and_then(|v| v.as_str()) {
            user_content.push_str(&format!("\n[前文] {previous}"));
        }
        if let Some(next) = result.get("next_paragraph").and_then(|v| v.as_str()) {
            user_content.push_str(&format!("\n[后文] {next}"));
        }
    }
}

/// 报告一次沉默
///
/// 这是把"上游全挂了"与"她今天很安静"分开的那一处：只有
/// [`SilenceCause::Chose`] 是正常结果（`debug!`，不刷屏），
/// 其余三类都是故障，走 `warn!` 并带上稳定的 `kind` 标签，
/// 便于告警与统计。
fn report_silence(scope: &str, cause: &SilenceCause, id: u64) {
    let kind = cause.kind();
    if cause.is_deliberate() {
        debug!(scope, id, kind, "voice: 她选择沉默");
        return;
    }
    // 三类故障各自带上能定位问题的字段
    let detail = match cause {
        SilenceCause::Chose => String::new(),
        SilenceCause::UpstreamFailed { error } => {
            format!("{} retryable={}", error.kind(), error.is_retryable())
        }
        SilenceCause::InvalidOutput { attempts } => format!("attempts={attempts}"),
        SilenceCause::BudgetExhausted { rounds } => format!("rounds={rounds}"),
    };
    warn!(
        scope,
        id,
        kind,
        detail = %detail,
        "voice: 这一轮没能表达——原因是故障，不是她不想说"
    );
}

/// 开口调用的最终决策（对话路径）
#[derive(Debug)]
pub(crate) enum VoiceAction {
    /// 模型调用失败或输出不可用；这一轮可以重试。
    Failed,
    /// 她要说的话（可能是多条，用 |^| 或换行分隔）
    Reply(String),
    /// 这一轮她选择沉默
    Silent,
}

/// 有人提到“那张图”时，把话接到最近看过的图上，并取回要重新附上的图片源
///
/// 放在“刚刚发生”后面：这是这一轮最新的事实，不是旧经历。
fn image_context_blocks<'a>(
    scope: image_context::Scope,
    speakers: impl Iterator<Item = (u64, &'a str)>,
) -> Vec<image_context::ImageContextBlock> {
    let now = crate::util::now_millis();
    let mut blocks: Vec<image_context::ImageContextBlock> = Vec::new();
    for (user_id, text) in speakers {
        if let Some(block) = image_context::context_block(scope, user_id, text, now)
            && !blocks.iter().any(|existing| existing.line == block.line)
        {
            blocks.push(block);
        }
    }
    blocks
}

/// 更早对话的压缩摘要（历史窗口裁掉的部分）：随本轮事实一起递给她
fn append_summary_block(user_content: &mut String, group_id: u64, user_id: u64, label: &str) {
    let summary =
        crate::read_shared_state(|state| state.get_conversation_summary(group_id, user_id));
    let summary = summary.trim();
    if summary.is_empty() {
        return;
    }
    user_content.push_str("\n\n");
    user_content.push_str(&format!("# {label}\n{summary}"));
}

/// 把指代绑定行写进 user 消息，并把对应图片源并进本轮图片列表；
/// 绑定行会标出该图在这轮内容里的 `[图片N]`，多人多图时不再靠猜。
fn append_image_context(
    user_content: &mut String,
    blocks: Vec<image_context::ImageContextBlock>,
    turn_images: &mut Vec<String>,
) {
    let mut seen_lines: Vec<String> = Vec::new();
    for block in blocks {
        let mut line = block.line;
        if !block.images.is_empty() {
            let mut labels = Vec::new();
            for image in block.images {
                let index = match turn_images.iter().position(|existing| existing == &image) {
                    Some(index) => index,
                    None => {
                        turn_images.push(image);
                        turn_images.len() - 1
                    }
                };
                labels.push(format!("[图片{}]", index + 1));
            }
            line.push_str(&format!("（对应的图：{}）", labels.join("、")));
        }
        if !seen_lines.contains(&line) {
            user_content.push_str("\n\n");
            user_content.push_str(&line);
            seen_lines.push(line);
        }
    }
}

/// 群聊里一条待处理的发言
pub(crate) struct GroupUtterance {
    pub user_id: u64,
    /// 感知内容（已剥离 CQ 码的正文，图片占位保留）
    pub text: String,
    /// 这条消息附带的普通图片源，直传主模型多模态
    pub images: Vec<String>,
    /// 这条消息 @ 到的 QQ 号
    ///
    /// 必须从**原始 CQ 文本**解析：`text` 已经过
    /// [`crate::conversation::perception::normalize`]，其中的
    /// `[CQ:at,qq=N]` 会被还原成 `@名字`，之后再解析就永远为空。
    pub at_targets: Vec<u64>,
    /// 消息到达时间（unix 秒，转译入流用）
    pub ts: u64,
    /// 到达时刻（毫秒）——排序用，同一秒内的先后靠它区分
    pub ts_ms: u64,
}

// ── 回神协议 ────────────────────────────────────────────────────

/// 回神的行动产物
#[derive(Debug)]
pub(crate) enum WakeAction {
    /// 说一句话（reply_to = 引用的消息 id）
    Speak { text: String, reply_to: Option<u64> },
    /// 这一轮只想想，没说话
    Silent,
}

/// 一次回神的完整产物
#[derive(Debug)]
pub(crate) struct WakeTurn {
    /// 她亲笔的内心活动（入流 Inner）
    pub inner: Vec<String>,
    pub action: WakeAction,
    /// 她留下的下一个想起：(多久之后秒数, 她的原话)
    pub wake: Option<(u64, String)>,
    /// 回神因 API 故障等没能完成——调用方据此退避重试，而不是弄丢她的想起
    pub api_failed: bool,
}

mod tools;

pub(crate) use tools::take_last_plan;
use tools::{
    catch_up_tool, do_activity_tool, execute_do_activity, execute_plan_tool, execute_tool,
    finish_tool, plan_next_tool, plan_tools, say_tool, voice_tools,
};

pub(crate) mod digest;
mod prompt;
mod asides;
mod review;

pub(super) use prompt::{PLAN_IN_TOOL_LINES, plan_block};
use prompt::{build_system, display_name, group_history_block, scene_line, stream_user_content, style_block};


// ── 群聊 ────────────────────────────────────────────────────────

/// 群聊开口：她读完整个群的场面，决定说什么、对谁说，或者不说
///
/// `focus` 是这一批消息的焦点判定（谁在跟她说话、该回谁），
/// 由 [`crate::conversation::turn`] 依确定性规则算出——回复目标不再
/// 取决于"哪个用户的批次先到期"。
pub(crate) fn speak_group(
    group_id: u64,
    utterances: &[GroupUtterance],
    focus: &crate::conversation::turn::TurnFocus,
    force_reply: bool,
) -> VoiceAction {
    let primary = focus.primary;
    let involved: Vec<u64> = {
        let mut ids: Vec<u64> = Vec::new();
        for u in utterances {
            if !ids.contains(&u.user_id) {
                ids.push(u.user_id);
            }
        }
        ids
    };

    let new_lines: Vec<String> = utterances
        .iter()
        .map(|u| {
            // QQ 号是唯一身份，display_name 只是辅助阅读；即使两个群友同名，
            // 模型也能通过 QQ 号稳定区分他们。
            let speaker = format!("[QQ:{}|{}]", u.user_id, display_name(u.user_id, group_id));
            mind::transcribe_message(&speaker, u.ts, &u.text, false)
        })
        .collect();

    let cfg = config::get();
    let identity = crate::mind::self_model::identity_text();
    let mut system = build_system(
        &scene_line(group_id, &involved, focus, force_reply),
        &identity,
    );
    // 认识的人：在场的人 + 创作者播种的人，她本来就认得
    if let Some(block) = mind::persons::context_block(&involved) {
        system.push_str("\n\n");
        system.push_str(&block);
    }
    let new_perceptions = new_lines.join("\n");
    let mut user_content = stream_user_content(&new_perceptions);
    append_knowledge_context(&mut user_content, &new_perceptions, primary, group_id);
    let mut turn_images: Vec<String> = utterances
        .iter()
        .flat_map(|u| u.images.iter().cloned())
        .collect();
    let context_blocks = image_context_blocks(
        image_context::Scope::Group(group_id),
        utterances.iter().map(|u| (u.user_id, u.text.as_str())),
    );
    append_image_context(&mut user_content, context_blocks, &mut turn_images);
    append_summary_block(
        &mut user_content,
        group_id,
        primary,
        &format!("你和{}在这群更早聊过的摘要", display_name(primary, group_id)),
    );
    if let Some(block) = group_history_block(group_id, utterances.len()) {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }
    // 社会感知：群里的势——几条线在聊、谁和谁熟、有人在等、她刚说过话没有。
    // 感知语气呈现，说不说、接哪条线仍由她自己决定
    if let Some(block) = mind::social::context_block(group_id) {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }
    // 她自己的说话形状：连着用问句收尾、连着附和时，让她自己看见
    // （不到阈值不出现——不是每轮都念一遍的规矩）
    if let Some(block) =
        mind::voice_habits::context_block(mind::voice_habits::Scope::Group(group_id))
    {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }
    // 风格神经元：从她自己的回复记录学来的统计先验（有训练产物时才出现）
    if let Some(block) = style_block(group_id, &new_perceptions, primary) {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }
    // 这个群的黑话/梗与说话路子：学过的东西得能想起来
    if let Some(block) = crate::learner::context_block(group_id, &new_perceptions) {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }
    // 她答应过的事：写进 personal_tasks.json 的承诺必须回到眼前，
    // 否则"我明天提醒你"只落在文件里，下一次对话她根本不记得。
    if let Some(block) = crate::personal_tasks::context_block(primary, group_id) {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }

    debug!(group_id, users = ?involved, force_reply, "voice: group thinking");

    let transcript_tail: Vec<String> = utterances
        .iter()
        .rev()
        .take(5)
        .rev()
        .map(|u| u.text.clone())
        .collect();

    let tools = voice_tools();
    let images = crate::vision::prepare_chat_images(&turn_images);

    let result = run_tool_loop(
        &system,
        &[],
        &user_content,
        &images,
        &tools,
        cfg.conversation.voice_max_rounds,
        |name, args| execute_tool(name, args, group_id, primary, &involved, &transcript_tail),
    );

    // 沉默的原因必须分类留痕：只有"她选择不说"是正常结果，
    // 其余三类是故障（上游挂了 / 输出无效 / 轮次用尽）。
    match result {
        Utterance::Say(text) => match guard_voice_reply(&text, &cfg.bot_name, ALL_TOOL_NAMES) {
            Some(reply) => match review::review_reply(
                &system,
                &[],
                &user_content,
                &images,
                &reply,
            ) {
                review::Outcome::Reply(reply) => VoiceAction::Reply(reply),
                review::Outcome::Silent => {
                    debug!(group_id, "voice: 群聊回复被二次判定拦下");
                    VoiceAction::Silent
                }
            },
            None => VoiceAction::Failed,
        },
        Utterance::Silent(cause) => {
            report_silence("group", &cause, group_id);
            if cause.is_deliberate() {
                VoiceAction::Silent
            } else {
                VoiceAction::Failed
            }
        }
    }
}

// ── 私聊 ────────────────────────────────────────────────────────

/// 私聊开口：一对一，她全神贯注
///
/// `message` 是刚刚发生的感知内容（含图片占位），`images` 是当前轮图片源；
/// `extra_system` 允许调用方追加特殊场景指令（如对话结束检测提示）。
pub(crate) fn speak_private(
    user_id: u64,
    message: &str,
    images: &[String],
    history: &[(String, String)],
    extra_system: Option<&str>,
) -> VoiceAction {
    let history = crate::conversation::budget::newest_within(
        history,
        config::get().conversation.history_token_budget,
        |(_, content)| content,
    );
    let cfg = config::get();
    let involved = [user_id];
    let identity = crate::mind::self_model::identity_text();
    // 私聊不需要焦点判定：场景里只有对面这一个人
    let mut system = build_system(
        &scene_line(
            0,
            &involved,
            &crate::conversation::turn::TurnFocus::default(),
            false,
        ),
        &identity,
    );
    // 认识的人：创作者播种的名单，她本来就认得对面是谁
    if let Some(block) = mind::persons::context_block(&involved) {
        system.push_str("\n\n");
        system.push_str(&block);
    }
    if let Some(extra) = extra_system {
        system.push_str("\n\n");
        system.push_str(extra);
    }

    // 她惦记这个人的心事进入感官（读取侧滤壳：这些 reason 落盘且反复回灌 prompt）
    let loops = mind::wake::sanitize_reasons(mind::wake::pending_reasons_for(user_id));
    let mut user_content = stream_user_content(message);
    append_knowledge_context(&mut user_content, message, user_id, 0);
    let mut turn_images: Vec<String> = images.to_vec();
    let context_blocks = image_context_blocks(
        image_context::Scope::Private(user_id),
        std::iter::once((user_id, message)),
    );
    append_image_context(&mut user_content, context_blocks, &mut turn_images);
    append_summary_block(
        &mut user_content,
        0,
        user_id,
        &format!("你和{}更早聊过的摘要", display_name(user_id, 0)),
    );
    if !loops.is_empty() {
        user_content.push_str("\n\n你惦记的：\n");
        user_content.push_str(
            &loops
                .iter()
                .map(|l| format!("- {l}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    // 她答应过对面这个人的事：私聊里一对一，不掺其他人的承诺
    if let Some(block) = crate::personal_tasks::context_block(user_id, 0) {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }
    // 风格神经元：私聊场景的手感先验（有训练产物时才出现）
    if let Some(block) = style_block(0, message, user_id) {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }
    // 她自己的说话形状：一对一里最容易一路问下去，也最容易一路附和
    if let Some(block) =
        mind::voice_habits::context_block(mind::voice_habits::Scope::Private(user_id))
    {
        user_content.push_str("\n\n");
        user_content.push_str(&block);
    }

    debug!(user_id, "voice: private thinking");

    let transcript_tail: Vec<String> = history
        .iter()
        .rev()
        .take(5)
        .map(|(_, c)| c.clone())
        .collect();

    let tools = voice_tools();
    let images = crate::vision::prepare_chat_images(&turn_images);

    let result = run_tool_loop(
        &system,
        history,
        &user_content,
        &images,
        &tools,
        cfg.conversation.voice_max_rounds,
        |name, args| execute_tool(name, args, 0, user_id, &[user_id], &transcript_tail),
    );

    match result {
        Utterance::Say(text) => match guard_voice_reply(&text, &cfg.bot_name, ALL_TOOL_NAMES) {
            Some(reply) => match review::review_reply(
                &system,
                history,
                &user_content,
                &images,
                &reply,
            ) {
                review::Outcome::Reply(reply) => VoiceAction::Reply(reply),
                review::Outcome::Silent => {
                    debug!(user_id, "voice: 私聊回复被二次判定拦下");
                    VoiceAction::Silent
                }
            },
            None => VoiceAction::Failed,
        },
        Utterance::Silent(cause) => {
            report_silence("private", &cause, user_id);
            if cause.is_deliberate() {
                VoiceAction::Silent
            } else {
                VoiceAction::Failed
            }
        }
    }
}

// ── 回神（wake）────────────────────────────────────────────────

/// 一次回神：两阶段——先写内心，再决定行动
///
/// `allow_speak` 为 false（睡前整理）时只写内心，不安排 say 工具。
pub(crate) fn wake_think(input: &str, allow_speak: bool) -> WakeTurn {
    let cfg = config::get();
    let identity = crate::mind::self_model::identity_text();
    let system = build_system("", &identity);

    // 阶段一：内心活动
    let phase1 = format!(
        "{input}\n\n先在心里想（这部分只是内心活动，不会发出去，对方看不到）：把此刻心里真实的活动写下来（1~3 条，每行一条，第一人称，像真的在想）。如果完全没什么可想的，就只回「没什么」。"
    );
    let inner_text = match crate::ai::chat(&system, "", &phase1) {
        Ok(text) => text,
        Err(e) => {
            info!(error = %e, "voice: wake phase1 failed");
            return WakeTurn {
                inner: Vec::new(),
                action: WakeAction::Silent,
                wake: None,
                api_failed: true,
            };
        }
    };
    let inner: Vec<String> = inner_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "没什么")
        .take(3)
        .map(str::to_string)
        .collect();

    if !allow_speak {
        return WakeTurn {
            inner,
            action: WakeAction::Silent,
            wake: None,
            api_failed: false,
        };
    }

    // 阶段二：决定行动
    let mut decision_tools: Vec<Tool> = vec![
        say_tool(),
        finish_tool(),
        plan_next_tool(),
        do_activity_tool(),
    ];
    // 回神是她回看自己一天的时刻，也是她勾掉计划最自然的时机
    decision_tools.extend(plan_tools());
    if cfg.humanity.foraging_enabled {
        decision_tools.push(catch_up_tool());
    }
    let captured_action: RefCell<Option<WakeAction>> = RefCell::new(None);
    let captured_wake: RefCell<Option<(u64, String)>> = RefCell::new(None);

    let decision_content = format!(
        "{input}\n\n（刚才你心里想的是：{}。这些只是你的心理活动，不是发言内容；不要原样复述，也不要在发言里解释自己为什么想说。）\n\n现在像真人一样决定这一轮要不要真的发消息。这一轮必须调用工具：要发就调用 say，只放你真正想对对方说的那句自然的话（可以很短，比如「oi！」「在吗」「睡了吗」），不要写心理活动、分析、旁白或理由；不想说就调用 finish。不要直接输出文字。之后还想再想再调 plan_next 留个想起。手上有做完的事就用 finish_plan 勾掉。",
        if inner.is_empty() {
            "没什么特别的".to_string()
        } else {
            inner.join(" / ")
        }
    );
    let history = vec![("user".to_string(), input.to_string())];

    let decision_result = run_tool_loop(
        &system,
        &history,
        &decision_content,
        &[],
        &decision_tools,
        4,
        |name, args| {
            match name {
            // 计划类工具与表达路径共用同一实现
            "check_plan" | "add_plan" | "note_progress" | "finish_plan" => {
                execute_plan_tool(name, args)
                    .unwrap_or_else(|| ToolOutcome::Continue("计划操作失败。".into()))
            }
            "say" => {
                let text = args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !text.is_empty() {
                    let reply_to = args.get("reply_to").and_then(|v| v.as_u64());
                    *captured_action.borrow_mut() = Some(WakeAction::Speak { text, reply_to });
                    return ToolOutcome::Abort;
                }
                ToolOutcome::Continue("say 需要非空 text。".into())
            }
            "do_activity" => execute_do_activity(args),
            "finish" => {
                *captured_action.borrow_mut() = Some(WakeAction::Silent);
                ToolOutcome::Abort
            }
            "plan_next" => {
                let secs = args
                    .get("in_secs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .max(60);
                let reason = args
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if reason.is_empty() {
                    return ToolOutcome::Continue("plan_next 需要 reason。".into());
                }
                *captured_wake.borrow_mut() = Some((secs.min(48 * 3600), reason));
                ToolOutcome::Continue("已记下这个安排。现在收尾：say 或 finish。".into())
            }
            "catch_up" => {
                let gid = args.get("group_id").and_then(|v| v.as_u64()).unwrap_or(0);
                if gid == 0 {
                    return ToolOutcome::Continue("catch_up 需要 group_id。".into());
                }
                ToolOutcome::Continue(crate::mind::foraging::catch_up(gid))
            }
            _ => ToolOutcome::Continue(
                "未知工具，可用：say、finish、plan_next、do_activity、catch_up、check_plan、add_plan、note_progress、finish_plan。".into(),
            ),
        }
        },
    );
    let raw_action = wake_action_from_decision(
        captured_action.into_inner(),
        &decision_result,
        &cfg.bot_name,
    );
    // 决策阶段上游故障且她什么都没留下 = 这次回神没有完成，不是她的沉默。
    // 判据从"是不是 Err"变成"沉默原因是不是上游故障"：前者只是约定，
    // 后者是类型保证的。
    let api_failed = matches!(&raw_action, WakeAction::Silent)
        && matches!(
            decision_result.silence_cause(),
            Some(SilenceCause::UpstreamFailed { .. })
        );

    let action = match raw_action {
        WakeAction::Speak { text, reply_to } => {
            match review::review_reply(&system, &history, &decision_content, &[], &text) {
                review::Outcome::Reply(text) => WakeAction::Speak { text, reply_to },
                review::Outcome::Silent => WakeAction::Silent,
            }
        }
        other => other,
    };

    WakeTurn {
        inner,
        action,
        wake: captured_wake.into_inner(),
        api_failed,
    }
}

/// 把回神阶段工具循环的产出解析成动作
///
/// 回神是“先想、再决定说不说”的两阶段流程：决策阶段只认显式工具调用。
/// 模型若直接输出纯文本，那更可能是内心活动/决策独白，不能当作发言发出去；
/// 真正要发的内容必须来自 say 工具。沉默或没有 say 都按 Silent 处理。
fn wake_action_from_decision(
    captured: Option<WakeAction>,
    decision: &Utterance,
    bot_name: &str,
) -> WakeAction {
    if captured.is_none() && matches!(decision, Utterance::Say(_)) {
        debug!("voice: 回神决策阶段直接输出纯文本，按想法处理，不发送");
    }
    let action = captured.unwrap_or(WakeAction::Silent);
    match action {
        WakeAction::Speak { text, reply_to } => {
            match guard_voice_reply(&text, bot_name, ALL_TOOL_NAMES) {
                Some(text) => WakeAction::Speak { text, reply_to },
                None => {
                    warn!(bot_name, "voice: 回神发言未通过出口守门，按沉默处理");
                    WakeAction::Silent
                }
            }
        }
        WakeAction::Silent => WakeAction::Silent,
    }
}

// ── 回复清理与出口守门 ──────────────────────────────────────────

/// 最小化清理：去掉包裹引号和"名字："前缀
///
/// 不做任何"人性手术"——她的语气由她自己控制，
/// 分段、标点、表情都保持原样交给发送端按 |^| 和换行分泡。
fn clean_voice_reply(reply: &str, bot_name: &str) -> String {
    let mut text = reply.trim().to_string();

    // 去掉成对包裹的引号（模型偶尔会把整条发言包进引号）
    for (open, close) in [("“", "”"), ("\"", "\""), ("「", "」")] {
        if text.starts_with(open) && text.ends_with(close) && text.chars().count() > 2 {
            text = text[open.len()..text.len() - close.len()]
                .trim()
                .to_string();
        }
    }

    // 去掉 "洛玖：" / "洛玖:" 式的自我前缀
    let prefix = format!("{bot_name}：");
    if let Some(rest) = text.strip_prefix(&prefix) {
        text = rest.trim().to_string();
    }
    let prefix = format!("{bot_name}:");
    if let Some(rest) = text.strip_prefix(&prefix) {
        text = rest.trim().to_string();
    }

    text
}

/// 出口守门：过滤绝不该成为发言的内容
///
/// 逐段剔除两类污染（与发送端一致地按 |^| 和换行分段）：
/// - 工具调用语法泄漏（finish(reason: ...) 之类被当成文字输出）
/// - 记忆流转写格式的复读（土豆：[土豆 15:16] “finish”）
///
/// 工具泄漏是**整轮污染**：模型一旦把工具调用写进正文，同一轮的
/// 其它段落也都在同一种错乱状态里（真实案例：`然后呢?你要干嘛|^|say 内容|^|
/// 那个人机的梗玩过好几轮了`）。此时不能只剔坏段——把剩下的话发出去
/// 等于把她半句内心独白当成发言。整轮按沉默收场，比发错话更像人。
///
/// 转写复读是**分段污染**：只剔掉复读段，同一轮的正常发言保留。
fn guard_voice_reply(reply: &str, bot_name: &str, tool_names: &[&str]) -> Option<String> {
    let cleaned = clean_voice_reply(reply, bot_name);
    if cleaned.is_empty() {
        return None;
    }

    let segments: Vec<&str> = cleaned
        .split("|^|")
        .flat_map(|s| s.split('\n'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    // 逐段检查：一段工具泄漏 ⇒ 整轮不可信（判定与剔除的范围不同）
    if let Some(leaked) = segments
        .iter()
        .find_map(|s| crate::ai::detect_leaked_tool_call(s, tool_names))
    {
        warn!(
            tool = leaked,
            reply = %cleaned,
            "voice: blocked leaked tool call, whole turn treated as silence"
        );
        return None;
    }

    let kept: Vec<&str> = segments
        .into_iter()
        .filter(|s| {
            if crate::ai::is_transcribed_echo(s) {
                warn!(segment = %s, "voice: blocked transcribed echo in reply");
                false
            } else {
                true
            }
        })
        .collect();

    // 用户关掉动作描述后，出口处按同一设置确定性剔除括号旁白
    let allow_actions = config::get().conversation.action_descriptions;
    let spoken: Vec<String> = kept
        .into_iter()
        .map(|s| {
            if allow_actions {
                s.to_string()
            } else {
                asides::strip_action_asides(s)
            }
        })
        .filter(|s| !s.is_empty())
        .collect();

    if spoken.is_empty() {
        return None;
    }
    Some(spoken.join("|^|"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOOLS: &[&str] = &["query_memory", "send_sticker", "finish", "plan_next", "say"];

    #[test]
    fn strips_wrapping_quotes() {
        assert_eq!(clean_voice_reply("“你好呀”", "洛玖"), "你好呀");
        assert_eq!(clean_voice_reply("\"嗯\"", "洛玖"), "嗯");
    }

    #[test]
    fn strips_name_prefix() {
        assert_eq!(clean_voice_reply("洛玖：来啦", "洛玖"), "来啦");
        assert_eq!(clean_voice_reply("来啦", "洛玖"), "来啦");
    }

    #[test]
    fn keeps_inner_quotes() {
        assert_eq!(
            clean_voice_reply("他说“好”就“好”吧", "洛玖"),
            "他说“好”就“好”吧"
        );
    }

    #[test]
    fn guard_blocks_leaked_finish() {
        // 真实泄漏案例：finish 被当文字输出
        assert_eq!(guard_voice_reply("finish", "洛玖", TOOLS), None);
        assert_eq!(
            guard_voice_reply(
                "finish(reason: 群里就是在玩表情和梗，我没啥要接的，不用凑上去）",
                "洛玖",
                TOOLS
            ),
            None
        );
        // 引号包裹的 finish：剥引号后暴露
        assert_eq!(guard_voice_reply("“finish”", "洛玖", TOOLS), None);
    }

    #[test]
    fn guard_blocks_transcribed_echo() {
        assert_eq!(
            guard_voice_reply("土豆：[土豆 15:16] “finish”", "洛玖", TOOLS),
            None
        );
    }

    #[test]
    fn guard_drops_only_the_echo_segment() {
        // 转写复读是分段污染：正常段保留，复读段剔掉
        let reply =
            "这你也学|^|土豆：[土豆 15:16] “finish”|^|你突然发个finish 干什么 我这不是才说过吗";
        assert_eq!(
            guard_voice_reply(reply, "洛玖", TOOLS),
            Some("这你也学|^|你突然发个finish 干什么 我这不是才说过吗".to_string())
        );
    }

    #[test]
    fn guard_keeps_normal_speech() {
        // "finish" 出现在句中是正常聊天，不拦
        assert_eq!(
            guard_voice_reply("你突然发个finish 干什么", "洛玖", TOOLS),
            Some("你突然发个finish 干什么".to_string())
        );
    }

    #[test]
    fn wake_plain_text_is_not_sent_as_speech() {
        assert!(matches!(
            wake_action_from_decision(
                None,
                &Utterance::Say("今天你都没来找我".to_string()),
                "洛玖"
            ),
            WakeAction::Silent
        ));
    }

    #[test]
    fn wake_leaked_tool_text_is_treated_as_silence() {
        let captured = Some(WakeAction::Speak {
            text: "finish".to_string(),
            reply_to: None,
        });
        assert!(matches!(
            wake_action_from_decision(
                captured,
                &Utterance::Silent(SilenceCause::Chose),
                "洛玖"
            ),
            WakeAction::Silent
        ));
    }

    #[test]
    fn wake_say_tool_overrides_silent_result() {
        let captured = Some(WakeAction::Speak {
            text: "在呢".to_string(),
            reply_to: Some(42),
        });
        match wake_action_from_decision(
            captured,
            &Utterance::Silent(SilenceCause::Chose),
            "洛玖",
        ) {
            WakeAction::Speak { text, reply_to } => {
                assert_eq!(text, "在呢");
                assert_eq!(reply_to, Some(42));
            }
            WakeAction::Silent => panic!("say 工具捕获的发言不应丢失"),
        }
    }

    #[test]
    fn guard_rejects_whole_turn_when_one_segment_leaks_a_tool_call() {
        // 真实泄漏案例（2026-09-17 11:13:20）：模型把 `say 内容` 当正文夹在中间。
        // 工具泄漏是整轮污染——不能只剔坏段，把剩下的半句内心独白发出去。
        let reply = "然后呢?你要干嘛|^|say 内容|^|那个人机的梗玩过好几轮了 我这回不想接";
        assert_eq!(guard_voice_reply(reply, "洛玖", TOOLS), None);

        // 真实泄漏案例（2026-09-16 08:41:27）：工具名后面直接粘中文
        assert_eq!(
            guard_voice_reply(
                "finish那个@的号不是我，神签的事跟我没关系，刚说过话就别急着插嘴了",
                "洛玖",
                TOOLS
            ),
            None
        );
    }
}
