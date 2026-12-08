# 私聊对话历史落盘：重启后她还接得上刚才的话

- 日期：2026-12-08
- 方向：对话上下文
- 状态：已实现（验收结果见文末）

## 1. 动手前核对：对话上下文已经有什么、缺什么

这个方向不是空白，先把它已经实现的部分列清楚，避免重复造：

| 已有能力 | 位置 | 说明 |
| --- | --- | --- |
| 突发聚合 | `conversation/batch.rs`、`state::BatchBuffer` | 同一对话流安静 `batch_timeout_ms` 后整批交给她 |
| 轮次焦点 | `conversation/turn.rs` | 这批在跟谁说话、该回谁、要不要 @ |
| 注意力 / 漂移 | `conversation/attention.rs`、`conversation/drift.rs` | 话题焦点与发散—回钩 |
| 群聊"较早现场" | `state::SharedState.group_history` | `voice::group_history_block` 注入提示词 |
| 私聊对话历史 | `state::SharedState.contexts[(0, user_id)]` | `voice::speak_private` 直接作为 messages 传进 `run_tool_loop` |
| 历史压缩摘要 | `SharedState::push_history` | 超过窗口 2 倍时后台生成 `conversation_summary` |
| 工作记忆 | `working_memory` + `db.working_memory` | 已落盘，按群保留最近消息 |
| 意识流 | `mind::stream` | 已落盘，回注最近 45 分钟的经历 |

缺口在这里：

- **私聊历史只活一个进程。** `SHARED_STATE` 是 `OnceLock<RwLock<SharedState>>`，`contexts`
  没有任何落盘/恢复路径。插件重启（更新版本、崩溃重拉）之后，模型看到的
  `(role, content)` 消息序列从零开始，用户会明显感到"刚才说的她全忘了"。
- 工作记忆不能替代它：私聊消息以 `group_id = 0` 写进工作记忆，读侧
  `get_since(group_id)` 只被群聊的 `mind::foraging::catch_up` 调用；它存的也不是
  带 `assistant` 轮次的模型消息序列。
- 意识流不能替代它：它回注的是"她的经历"（45 分钟内），不是给模型的
  对话消息；压缩摘要 `conversation_summary` 同样只在内存里，且目前没有读取点。

所以本轮选的不是"再做一遍上下文"，而是把上下文里唯一没有落点的私聊历史补上。

## 2. 三个候选

### 候选 A（选中）私聊对话历史落盘

- **用户可见行为**：私聊聊过一段后重启插件，她仍然知道刚才聊到哪；下一句
  回复能接上前面的话题、称呼和约定。`遗忘对话` / `重启对话` 仍然真的清空
  （内存与状态库一起清），拉黑用户时同样清空。
- **涉及文件**：`src/db/schema.sql`、`src/db/conversation.rs`（新）、`src/db/mod.rs`、
  `src/db/tests.rs`、`src/state/shared.rs`、`src/conversation/history.rs`（新）、
  `src/conversation/mod.rs`、`src/conversation/handler.rs`、`src/lib.rs`、
  `README.md`、`SYSTEM_OVERVIEW.md`。
- **配置项变化**：无。窗口继续沿用 `conversation.max_history`，不新增开关。
- **预计改动量**：约 320 行（后端 220 / 测试 50 / 文档 50）。
- **风险**：中低。写路径在消息处理线程上追加一次 SQLite 写入（工作记忆在同一
  条路径上已经这么写）；恢复只在启动时做一次查询；锁序固定为
  state → db（`src/db` 内没有任何反向获取共享状态的地方），不会与 1ms 主循环
  的 AI/embedding 规则冲突——这里没有 AI 调用，也不新增定时任务。

### 候选 B 前情摘要回注（`conversation_summary` → 提示词）

- **用户可见行为**：长对话把旧消息压缩成摘要后，摘要会以"你还记得之前聊过的"
  回到她眼前，而不是生成完就没人读。
- **涉及文件**：`src/state/shared.rs`、`src/voice/mod.rs`、`src/conversation/recap.rs`（新）。
- **配置项变化**：无。
- **预计改动量**：约 120 行。
- **为什么这一轮不做**：它依赖"历史还在"。先让历史能跨重启活下来，摘要回注
  才不会一重启就空；两件事都做会同时改存储层与提示词层，验收面翻倍。留到
  下一轮在 A 的持久化之上做，摘要与历史就能共用同一份窗口。

### 候选 C 群聊"较早现场"落盘

- **用户可见行为**：重启后群里刚发生的事她仍接得住。
- **涉及文件**：`src/state/shared.rs`、`src/voice/mod.rs`、`src/db/`（新表）。
- **配置项变化**：无。
- **预计改动量**：约 260 行。
- **为什么这一轮不做**：`group_history_block` 用 `current_count` 从尾部扣掉本批消息，
  而本批消息到达时就已写入工作记忆；落盘后还要决定"恢复的群历史与工作记忆
  谁去重"，这不是一轮能收干净的问题。先把没有批次扣除的私聊路径做完。

## 3. 设计

### 3.1 存储：`conversation_turn`

```sql
CREATE TABLE IF NOT EXISTS conversation_turn (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER NOT NULL,
    role       TEXT    NOT NULL,          -- 'user' | 'assistant'
    content    TEXT    NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_conversation_turn_user ON conversation_turn(user_id, id);
```

只存私聊（`user_id` 即会话键），不存群聊：群的"较早现场"是跨用户历史，
语义不同，表里混存会让恢复时的去重问题变复杂。写入时按
`max_history × 2` 裁剪（与内存窗口一致），所以每个用户最多留一个窗口。

### 3.2 写：`conversation::history::push`

- 先更新内存历史（`SharedState::push_private_history`，内部仍走原来的压缩逻辑）；
- 再把这一条追加到状态库；落盘失败只 `warn!`，当前会话不受影响。
- 调用点只有私聊的两处：用户消息入历史、她回复后入历史。

### 3.3 读：启动恢复

- `plugin_main` 在 `config::init()` 之后调用 `conversation::history::restore(max_history)`；
- 只取最近 72 小时、按写入顺序（旧 → 新）装回 `contexts[(0, user_id)]`；
- 装回时按当前 `max_history × 2` 再裁一次，防止两次运行之间配置被调小。

### 3.4 遗忘：一个入口

`遗忘对话`、`重启对话`、拉黑用户原本各自调 `with_shared_state(forget_user_shared)`；
本轮统一改走 `conversation::history::forget`：清内存 + 清 `conversation_turn`。
"遗忘"因此仍然是真遗忘，不会在下次启动时被恢复回来。

### 3.5 边界

- 不做群聊历史落盘（候选 C）。
- 不做摘要回注（候选 B）。
- 不按 token 裁剪历史；窗口仍由 `conversation.max_history` 决定。
- 不改 `defaults/*.prompt`，不新增配置字段，因此不涉及 `config.example.yaml` /
  `ConfigView.vue` / `prompt::manager` 的历史版本表。

## 4. 验收标准

1. `cargo check --all-targets` 通过（0 error）。
2. `cargo test --lib db` 通过，新增用例覆盖：追加、按用户隔离、按窗口裁剪、
   按时间窗读取、清空。
3. `cargo test --lib` 通过（不引入回归）。
4. 行为核对：
   - 私聊两轮后重启，历史恢复且顺序为旧 → 新；
   - `遗忘对话` 后重启，历史为空；
   - 群聊调用点仍写 `push_member_history`（群聊窗口不变）。
5. 前端无改动，不需要 `npm run build`。

## 5. 剩余部分（刻意不做）

- 群聊 `group_history` 的落盘与去重（候选 C）。
- `conversation_summary` 回注（候选 B）。
- 历史按 token / 字符预算裁剪：当前窗口按轮数，长消息仍可能挤占上下文。
- 过期行清理：每个用户最多一个窗口，行数有界，但长期不再来的用户会留下
  最多 20 行；等群聊落盘一起做统一的保留期。

## 6. 验收结果（2026-12-08）

| 命令 | 结果 |
| --- | --- |
| `cargo check --all-targets --message-format=short` | 通过，0 error 0 warning |
| `cargo test --lib db::` | 18 passed（含新增 `private_conversation_turns_trim_isolate_and_clear`） |
| `cargo test --lib` | 360 passed，0 failed（含新增 `restoring_private_history_keeps_the_newest_window`） |
| `cd frontend && npm run build` | 未跑：本轮无前端与配置字段改动 |

未做真实重启验证（需要 QQ 运行环境）：恢复路径由 `private_turns_since` 的
"旧 → 新 + 时间窗" 用例和 `restore_private_history` 的裁剪用例覆盖；启动接线
在 `plugin_main` 的 `config::init()` 之后。
