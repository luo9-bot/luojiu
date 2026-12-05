# 承诺回到她眼前：她答应过的事进入提示词，并有一本只读台账

- 日期：2026-12-05
- 方向：让"她答应的事"真的发生（承诺闭环）
- 状态：已实现（验收结果见第 6 节）

## 1. 动手前的现状（核对过，不是推测）

| 已有实现 | 位置 | 作用 |
|----------|------|------|
| 承诺提取 | `conversation/handler.rs`（私聊 358、群聊 857）→ `personal_tasks::extract_from_conversation` | 从**对方说的话**里提取"她答应的事"，绑定 QQ 与群 |
| 状态机与存储 | `personal_tasks/mod.rs` | 6 种状态、最多 30 条活跃、进展行上限 8、同名合并 |
| 到期复核 | `maintenance.rs` → `personal_tasks::review_due_tasks` | 等超时计一次跟进；到上限转为放下 |
| 计划块 | `voice::plan_block`（`schedule::render_open_items`） | "你手上还没做完的事"——她自己的日程已经会回到眼前 |
| 愿望块 | `mind::wish::context_block`（`wake.rs` 371、459） | "你想要的"——回神时她已经想得起目标与念头 |

结论：**写入侧与到期复核都在，读取侧完全不存在**。
`grep -rn "personal_tasks" src/` 只有 `mod` 声明、两处提取调用、一处到期复核与模块内部日志，
没有任何一处把这些事项送进提示词，也没有管理接口。她答应"明天提醒你"之后，
这条承诺只落在 `data/plugin_ai_chat/personal_tasks.json` 里——下一次对话的提示词里没有它，
于是她永远想不起来。计划（schedule）有 `plan_block`，愿望（wish）有 `context_block`，
**只有承诺这一条链是断的**。

## 2. 候选切片

### 候选 A（选中）承诺回到她眼前 + 只读台账

- 用户可见行为：群里/私聊里，当对话涉及某个她答应过的人，她的提示词里会多出
  "你答应过的事"（最多 3 条，等太久会标"该问一句了"），于是她会主动提起或兑现；
  WebUI「心灵 → 承诺」列出全部事项、可按状态筛选并展开进展。
- 涉及文件：`src/personal_tasks/mod.rs`、`src/voice/mod.rs`、
  `src/admin/commitments_api.rs`（新增）、`src/admin/mod.rs`、
  `frontend/src/views/CommitmentsView.vue`（新增）、`frontend/src/App.vue`、
  README.md、SYSTEM_OVERVIEW.md、docs/reference/api.md、docs/modules/support.md。
- 配置项变化：无。
- 预计改动量：约 330 行（后端约 180 / 前端约 150，文档另计）。
- 风险：低-中。只读落盘 JSON；提示词最多 3 行且只在与在场者相关时出现；
  不改变提取、合并与到期复核的既有语义。

### 候选 B 愿望面板（本次不做）

- 用户可见行为：WebUI「心灵 → 愿望」列出她的目标与念头（进度、期限、兴奋度）。
- 涉及文件：`src/mind/wish.rs`、admin、新增页面。预计改动量：约 280 行。
- 风险：低。
- 为什么先不做：wish 的读取侧**已经**接了——`context_block` 进入回神提示词（wake.rs 371/459），
  链路是通的；这一项只是"看得见"，不改变她任何行为。承诺这边是断链，先补断链。

### 候选 C 日志保留与清理（本次不做）

- 用户可见行为：`log.retention_days` 到期删除旧日志文件，控制磁盘占用。
- 涉及文件：`src/config/structs.rs`、`config.example.yaml`、`ConfigView.vue`、后台清理任务。
  预计改动量：约 120 行。
- 风险：中。删除是破坏性动作，要处理"正在写入的当天文件"与目录里不属于本插件的文件。
- 为什么先不做：上一轮已作为候选 B 列出并给出同样理由——它解决磁盘占用而不是能力缺口，
  应当单独一轮、单独验收删除语义。

## 3. 本次设计（候选 A）

### 目标

让"她答应过什么"从 JSON 回到对话现场，并且运营能核对这本账；不新增第二套写入口。

### 用户可见行为

1. 群聊：当这一批消息里有她答应过的人（或这个群里答应的事），她的上下文里出现最多 3 条未了结承诺，
   形如 `- 明天提醒她带伞（对 QQ:123 · 等对方回应 · 该问一句了）`。
2. 私聊：只出现与对面这个人相关的承诺，不掺其他人的。
3. 已了结（Completed/Abandoned）的承诺不再出现——再列一遍等于让她重新决定已经决定过的事。
4. WebUI「心灵 → 承诺」：四张计数卡（未了结 / 等对方回应 / 已完成 / 已放下）；
   列表未了结优先、按待跟进时间排序；可按状态筛选、按标题或 QQ 搜索；点开看进展行；
   等超时的条目高亮并给出提示。
5. 没有任何相关承诺时**不注入空块**：不额外占 token，也不制造"她在提醒自己"的假象。

### 提示词呈现原则

- 以她的记忆口吻出现（"你答应过的事："），不是系统指令；结尾一句"（提不提、怎么提，你自己决定）"——
  说不说仍由她决定，与 README「状态以第一人称体验句注入」的既有约定一致。
- 排序：对眼前这个人的承诺优先，其次按待跟进时间；上限 3 条（承诺不是清单，全列出来会变成待办播报）。
- 位置：群聊与私聊都追加在 `user_content` 的感官段（与"群里的势""黑话/梗"同级），不进 `system`。

### 配置项

不加。理由：提取本来就在跑，加开关只会出现"提取开着、回灌关着"的两套真相；
这个块本身是条件性的（没有相关承诺就不出现），不需要额外节流。

### 接口

`GET /api/commitments`（只读）

```json
{
  "tasks": [
    {
      "id": 1,
      "title": "明天提醒她带伞",
      "status": "waiting_for_person",
      "status_label": "等对方回应",
      "user": 123,
      "group": 456,
      "review_at": 1765000000,
      "overdue": true,
      "follow_up_count": 1,
      "progress": ["创建：明天提醒她带伞", "已约定，等待对方回应"]
    }
  ],
  "counts": {
    "pending": 0, "in_progress": 1, "waiting_for_person": 2,
    "snoozed": 0, "completed": 3, "abandoned": 1
  },
  "now": 1764900000
}
```

- 非 GET → 405；没有任务时返回空数组与全零计数，不返回 500。
- 只读：不提供标记完成/放弃的写入口。

### 涉及模块

| 模块 | 改动 |
|------|------|
| `personal_tasks` | 新增 `related`/`relevant`/`task_line`/`render_block`/`snapshot_of` 纯函数与 `context_block`/`snapshot` 入口；`TaskStatus` 增加 `label`/`slug`/`ALL` |
| `voice` | `speak_group` 追加 `context_block(primary, group_id)`；`speak_private` 追加 `context_block(user_id, 0)` |
| `admin::commitments_api` | 新增只读端点，方法检查 + JSON |
| `admin::mod` | 注册 `/api/commitments` |
| `CommitmentsView.vue` | 计数卡、筛选、搜索、进展展开 |
| `App.vue` | 侧边栏「心灵 → 承诺」 |
| 文档 | 本文件、README、SYSTEM_OVERVIEW、api.md、modules/support.md |

### 验收标准

1. `context_block(user, group)` 只返回相关且未了结的事项，最多 3 条；无相关 → `None`。
2. 群聊按"本群 + 回复对象"匹配，私聊只按对象匹配（有单测）。
3. `waiting_for_person` 且 `review_at <= now` 的行带"该问一句了"，快照里 `overdue=true`。
4. `GET /api/commitments` 返回 tasks/counts/now；写动词 405。
5. 她的群聊/私聊提示词各有一处调用，块只在不为空时追加。
6. `cargo check`、`cargo test` 通过；前端按第 6 节记录的方式验证。

## 4. 刻意不做

- **不做管理台写入**（标记完成 / 放弃）：做没做完是她的判断，运营改了会让她与自己的账对不上。
- **不在回神（wake）里注入承诺**：回神是"她自己想起"，承诺是对着具体的人说的；
  先只接对话现场，观察一轮再决定要不要进回神。
- **不做主动推送催办**：主动消息有自己的门控、冷却与免打扰，绕过它们会把"提醒"变成骚扰。
- **不改提取与合并策略**：本轮不动 `extract_from_conversation` / `add_or_reinforce`，
  只补读取侧，便于定位问题来自哪一侧。

## 5. 实际改动量

| 文件 | 行数 |
|------|------|
| `src/personal_tasks/mod.rs` | +224（读取侧 100 行 + 6 项测试 100 行 + 状态标签/常量 24 行） |
| `src/voice/mod.rs` | +11（群聊、私聊各一处调用与注释） |
| `src/admin/commitments_api.rs` | 新增 35 行（含方法检查测试） |
| `src/admin/mod.rs` | +2（模块声明 + 路由） |
| `frontend/src/views/CommitmentsView.vue` | 新增 154 行 |
| `frontend/src/App.vue` | +3（导入、图标、侧边栏项） |
| 文档 | 本文件、README、SYSTEM_OVERVIEW、api.md、modules/support.md |

代码合计约 429 行，其中 100 行是测试、约 45 行是注释与文档字符串；功能范围没有超出候选 A 的切片。

## 6. 验收记录（2026-12-05，本次执行环境）

| 项目 | 结果 |
|------|------|
| `cargo check --all-targets`（影子树） | 通过，0 warning |
| `cargo test --lib`（影子树） | 328 passed / 0 failed（基线 322，本次新增 6 项：`personal_tasks` 5 项 + `commitments_api` 1 项） |
| `rustfmt --edition 2024 --check`（本轮改动的 Rust 文件） | 通过 |
| 前端生产构建 | `vite build` 通过：70 modules transformed，产出单文件 `index.html`（1.50 MB），产物内含"她答应过的事"文案 |
| `cd frontend && npm run build`（原样命令） | **未执行**：本机沙箱拒绝写 `frontend/dist`（删除旧 `index.html` 被拒），且禁止带管道的子进程（esbuild、`net use` 均 `spawn EPERM`） |
| `cargo check`（仓库内原样命令） | **未执行**：本机沙箱拒绝写 `target/`（`.cargo-build-lock` 权限拒绝），且 `build.rs` 会尝试跑 npm |
| `git add` / `git commit` | **未执行**：`.git/index.lock: Permission denied`（沙箱不允许在 `.git` 下创建文件），提权审批在本机不可用 |

"影子树"与上一轮相同：把 `src/`、`Cargo.toml`、`Cargo.lock`、`defaults/`、`config.example.yaml`、
`frontend/src`、`frontend/dist` 复制到可写目录，**只把 `build.rs` 换成空 `main`**
（构建脚本要跑 npm，而 npm 在本沙箱不可用）。编译的是同一份源码，差异只在构建脚本。

前端那条是"同一份源码的真实生产构建"，只是绕开两处沙箱限制：用等价的
`define` 替换代替 esbuild 子进程、并把产物输出到影子目录（因为 `frontend/dist` 里的旧文件删不掉）。
产物不入库（`frontend/dist` 与 `frontend/.last-build` 都在 `.gitignore` 里），
权限恢复后仍需补跑一次原样的 `npm run build` 校准内嵌页面。

