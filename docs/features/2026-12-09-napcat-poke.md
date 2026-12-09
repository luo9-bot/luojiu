# 2026-12-09 · NapCat 通知接入：她感觉得到被戳

## 背景与方向校准

本次指定方向是「整合远端分支 `feat/napcat-full-coverage-20261010`」。核对结果：
**这个分支不存在**——`git ls-remote --heads origin` 只有 8 个 ref（`2026年10月8日人格完善尝试`、
`2026年9月21日-新状态尝试`、`codex/v5.2.3-beta.1-fixes`、`feature/qq-identity-nickname`、
`fix/personality-v5.2.0-behavior`、`growth_lab`、`main`、`world`），
`git branch -a --list '*napcat*'` 为空，30 天内的提交里没有 napcat 相关改动，也没有 stash。

于是按方向本身的语义（覆盖 NapCat 的完整事件面）判断有没有既有实现：
`run_plugin` 只订阅了 `luo9_message` / `luo9_task` / `luo9_version`；
SDK 已经解析好的 `BusPayload::Notice`（撤回、进退群、禁言、戳一戳、荣誉……）与
`BusPayload::Request`（好友申请、群邀请）**从未被消费**。方向未实现。

所以本轮取「同一方向里更小的未覆盖点」：把 `luo9_notice` 接进来，先完整做透其中一种通知
——戳一戳（poke）；其余类型在文末列为后续切片。

---

## 三个候选切片

### 候选 A：戳一戳（notice/poke）——选它

- **用户可见行为**：群里/私聊有人戳她，她的意识流里多一条机械事实（谁、什么时候、戳了她），
  下一轮说话时这条感官在提示词里；她在听的会话里会按冷却戳回去（`group_poke` / `friend_poke`）。
- **涉及文件**：新增 `src/notice.rs`；`src/lib.rs`（订阅 + 非阻塞转交）；
  `src/config/structs.rs`、`config.example.yaml`、`frontend/src/views/ConfigView.vue`；
  `README.md`、`SYSTEM_OVERVIEW.md`。
- **配置项变化**：`notice.poke_back`（bool，默认 true）、
  `notice.poke_back_cooldown_secs`（u64，默认 30）。
- **预计改动量**：约 240 行（含单元测试），配置三处 +8 行，文档若干。
- **风险**：低。通知走独立工作线程，主循环只做一次 `try_send`；NapCat 不在时回戳只留一条 warn；
  关掉开关即完全静默。

### 候选 B：撤回（group_recall / friend_recall）

- **用户可见行为**：一条话刚被撤回，她不会再把这句话当话头——撤回的那条从"还没交出去的批次"里消失。
- **涉及文件**：`src/state/local.rs`（批次从一段文本改成逐条记录）、`src/conversation/batch.rs`、
  `src/conversation/handler.rs`、`src/lib.rs`（把 message_id 一路递进批次）、`src/notice.rs`。
- **配置项变化**：无。
- **预计改动量**：约 350–450 行，而且动的是消息热路径。
- **风险**：中高。批次是 1ms 主循环独占的热路径，改结构要同时改私聊/群聊两条消费路径与
  时间序还原；单轮做不完整会留下"半条消息"的中间态。

### 候选 C：进退群 / 禁言（group_increase / decrease / ban）

- **用户可见行为**：她记得谁进群谁退群；被禁言时不再白费力气开口。
- **涉及文件**：`src/person_info/`、`src/mind/persons.rs`、`src/notice.rs`、`src/voice/`。
- **配置项变化**：可能需要 `notice.member_events` 开关。
- **预计改动量**：300 行以上。
- **风险**：中。它的价值要靠"回神里主动开口"（`mind::wake`）才看得见；本轮不动主动唤醒，
  先接进来只会写一堆没人读的档案。

### 为什么先不做 B 和 C

B 在"正确性"上更值钱，但它必须先把批次里的消息从一段文本改成逐条可定位的记录，
还要让 message_id 从总线一路带进来——这是核心热路径的结构改造，和 A 没有共享代码。
单轮预算（400 行）下它只能做到半截，而半截的批次改造比没做更危险。
C 的价值依赖主动开口（`mind::wake`），本轮不碰唤醒策略。

---

## 设计（本轮做完的部分）

### 目标

`luo9_notice` 成为她的一条感官来源：有人戳她，她感觉得到；她在听这个会话时，她会戳回去（有冷却）。

### 用户可见行为

1. 群里有人戳她（`notice_type: poke`、`target_id` 是她）→ 意识流里多一条机械事实：
   `[QQ:10001|阿伟 21:03] 在群 123456 戳了你一下`。她下一轮说话时这条感官在提示词里
   （`voice/prompt.rs` 的 45 分钟感官窗口），她会自然接一句。
2. 私聊被戳同理：`[QQ:10001|阿伟 21:03] 戳了你一下`。
3. `notice.poke_back: true`（默认）时，工作线程调用 `group_poke` / `friend_poke` 戳回去；
   同一会话（群聊按群、私聊按人）在 `poke_back_cooldown_secs`（默认 30 秒）内只回一次。
4. 不打扰：会话没开启（`停!`）、对方在黑名单里、戳的不是她、她自己戳的——都不产生感官，也不回戳。

### 配置项

| 键 | 默认 | 含义 |
|---|---|---|
| `notice.poke_back` | `true` | 被戳时戳回去 |
| `notice.poke_back_cooldown_secs` | `30` | 同一会话两次回戳的最小间隔（秒） |

向后兼容：老 `config.yaml` 没有 `notice:` 段时，`#[serde(default)]` 给出默认结构体，
行为与"开着默认开关"一致，不需要迁移。

### 涉及模块

- 新增 `src/notice.rs`：通知入口、独立工作线程、poke 切片、冷却表。
- `src/lib.rs`：`luo9_notice` 并入原有的三主题订阅；`notice::start()`；循环里 `notice::handoff`。
- 配置三处：`src/config/structs.rs`、`config.example.yaml`、`frontend/src/views/ConfigView.vue`。
- 文档：`README.md`、`SYSTEM_OVERVIEW.md`。

### 非阻塞边界

- 主循环只 `try_send` 一个 `String`（容量 256，满了丢弃并 debug 记账）；
  解析、写意识流、回戳都在通知线程上。
- 回戳请求超时 5 秒，失败只 warn：NapCat 不在时不会挂住主循环。

### 验收标准

- `cargo check --all-targets` 通过、0 warning。
- `cargo test --lib notice` 全绿：认得出戳的是她 / 别人戳别人不算 / 自己戳自己不算 /
  感官文案带群号 / 冷却窗口 / 非 poke 通知不产生动作。
- `cargo test --lib config` 的模板同步测试仍绿（新字段三处同步）。
- `cd frontend && npm run build` 通过。

---

## 剩余部分（刻意没做）

- `group_recall` / `friend_recall`：需要批次带 message_id（候选 B）。
- `group_increase` / `group_decrease` / `group_ban` / `group_admin` / `group_card`：候选 C。
- `request` 主题（好友申请、群邀请）：牵涉"要不要自动同意"，需要管理面决策。
- 被戳就叫她一声（主动开口）：属于 `mind::wake` 的意愿策略；本轮只让她"感觉得到"。
