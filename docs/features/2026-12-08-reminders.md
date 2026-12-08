# 提醒我：把「到点叫我一声」变成真的会响

- 日期：2026-12-08
- 方向：用户委托（README 已承诺、代码里不存在的命令）
- 状态：已实现（验收结果见文末）

## 1. 动手前核对：README 写着、代码里没有的那条命令

README 的「主动对话」表里有三行：

```
| 开启主动对话 / 关闭主动对话 | 控制主动消息推送 |
| 设置免打扰:23-7 | 设置免打扰时段 |
| 提醒我:12-25 圣诞节 | 添加日期提醒 |
```

在 `src/` 里搜「提醒」只有 `cron/mod.rs` 的默认标题、`personal_tasks` 的注释、
`mind/wish.rs` 的期限提醒：**没有任何「提醒我」命令，也没有任何投递路径**。
也就是说，用户照着 README 发 `提醒我:12-25 圣诞节`，会得到一次普通的模型回复，
然后这件事永远不会发生。

另外两条（主动对话开关 / 免打扰）不该补：`maintenance.rs:279-283` 已写明
「主动消息不再由规则触发器驱动：她主动不主动，由她自己的想起（意图堆）决定」。
补命令等于把已退役的规则触发器重新装回去，与 `mind/wake` 的架构冲突。

`personal_tasks/mod.rs:338-341` 记录过同一条断链的另一半：「她答应过『明天提醒你』，
但下一次对话的提示词里没有这件事」。12-05 补的是**读取侧**（承诺回到提示词里），
投递侧仍然空着。本轮补的是投递侧里**用户明确委托**的那一类。

## 2. 候选切片

### 候选 A（选中）提醒我

- **用户可见行为**：
  - `提醒我:+30m 6点03分喝水` / `提醒我:21:30 吃药` /
    `提醒我:12-25 09:00 圣诞节` / `提醒我:2026-12-31 23:59 跨年`；
  - 到点后她发一条 `提醒你一下：<内容>` 到当初那个会话（群或私聊）；
  - `我的提醒` 列出本会话还没到点的提醒；`取消提醒` 全部取消；
  - 群聊里只认管理员（与其它群管理命令一致），私聊所有用户可用。
- **涉及文件**：`src/db/schema.sql`、`src/db/reminder.rs`（新）、`src/db/mod.rs`、
  `src/db/tests.rs`、`src/reminder.rs`（新）、`src/util/time.rs`、
  `src/conversation/mod.rs`、`src/maintenance.rs`、`src/lib.rs`、
  `src/admin/reminder_api.rs`（新）、`src/admin/mod.rs`、
  `src/config/structs.rs`、`config.example.yaml`、`frontend/src/views/ConfigView.vue`、
  README、SYSTEM_OVERVIEW。
- **配置项变化**：新增 `reminder.enabled`（默认 true）、`reminder.max_pending`（默认 5）。
- **预计改动量**：约 420 行（后端 300 / 配置与前端 20 / 文档 100）。
- **风险**：中。解析用户写的时间是唯一容易出错的部分（时区、跨天、已过期），
  因此解析与换算全部落在纯函数上并单测；投递在周期维护线程里做，
  不碰 1ms 主循环；会话已关闭时不打扰。

### 候选 B 承诺兑现闭环（personal_tasks → 到点投递）

- **用户可见行为**：她答应「明天提醒你」之后，第二天真的会先开口。
- **涉及文件**：`personal_tasks`、`maintenance.rs`、`mind/wake.rs`。
- **为什么这一轮不做**：它需要判断「该不该提、怎么提」，必须过 LLM；
  与「回神」共用同一批投递窗口，容易出现同一条承诺被回神和承诺复核
  各说一次。先把**确定性投递层**（本轮的提醒）做出来并验收，
  下一轮再把她的承诺接到同一条投递链上，才不会两个功能互相踩。

### 候选 C 双路检索的评测闭环（`memory/retrieval/eval.rs:227`）

- **用户可见行为**：无直接可见行为，产出的是「BM25 + 向量」相对纯 BM25 的
  召回提升数值。
- **为什么这一轮不做**：仓库里没有标注集，现造一份等于同时做数据标注与评测；
  一轮里既写不出来也验不准，容易变成「写了评测、结论靠感觉」。留档，
  等有真实查询日志时再做。

## 3. 选型理由

A 是三者里唯一「用户立刻能感知、且不依赖模型判断」的能力：命令、存储、
到点投递、管理台台账是一条完整的垂直切片，每一段都能被单测或命令验证。
B、C 都需要模型参与或需要新数据，一轮做不完也验不准。

## 4. 设计

### 目标

用户写下的一次性提醒被可靠保存，到点由后台线程投递；不经过 LLM，
不进入她的意识流与记忆，不改变她的人设。

### 时间语法（东八区，与 `util/time.rs` 同一处时区定义）

| 写法 | 含义 |
|------|------|
| `+30m` / `+2h` / `+3d` | 相对现在 |
| `21:30` | 今天该时刻；已过则算明天 |
| `12-25 09:00` / `12-25` | 今年该日期（缺时刻默认 09:00）；已过则算明年 |
| `2026-12-31 23:59` | 指定日期时刻 |

### 数据模型

```sql
CREATE TABLE IF NOT EXISTS reminder (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    scope      TEXT    NOT NULL,   -- 'private' | 'group'
    target     INTEGER NOT NULL,   -- user_id 或 group_id
    created_by INTEGER NOT NULL,
    content    TEXT    NOT NULL,
    due_at     INTEGER NOT NULL,           -- 下次触发
    created_at INTEGER NOT NULL,
    fired_at   INTEGER NOT NULL DEFAULT 0, -- 0 = 还没到点
    repeat_cron TEXT   NOT NULL DEFAULT '' -- 七段 cron；空 = 一次性
);
```

写入走状态库（唯一权威），不新增 JSON 文件。`fired_at = 0` 表示还没到点；
`repeat_cron` 是第二轮补的自然语言入口留下的重复规则（见 §8）。

### 并发与主循环

- 命令解析与一次 INSERT 在消息路径上同步完成（与既有 `开启对话` 同级）；
- 到点扫描在 `maintenance.rs` 的后台线程里（`schedule_periodic_maintenance`
  只投递、不做事），误差 ≤ `proactive.check_interval`（默认 60s）；
- 投递用 `sender::safe_send_quiet`（自己开线程发送，不阻塞维护线程）；
- 会话已关闭（`停!`）时**不发送**，只记一条 debug 并标记完成——提醒不该
  在用户明确关掉对话后突然出现。

### 验收标准

1. `提醒我:+1m 测试` 回复确认，`我的提醒` 能看到，约 1 分钟后收到
   `提醒你一下：测试`；
2. `提醒我:2020-01-01 08:00 过去` 被拒绝并给出可用示例；
3. 同一会话第 6 条提醒被拒绝（`reminder.max_pending = 5`）；
4. `取消提醒` 之后 `我的提醒` 为空；
5. `cargo test` 覆盖：时间解析（相对/时刻/日期/过期/垃圾输入）、
   DB 增删查改、schema 表清单；
6. `GET /api/reminders` 返回未到点提醒与计数。

## 5. 刻意没做 / 剩余

- **WebUI 页面**：本轮先把后端闭环做完整，管理台只提供只读 API
  `GET /api/reminders`（未到点 + 最近投递 + 计数）。数据已经齐了，
  页面留作下一轮：新增视图并在 `App.vue` 导航登记，是独立的展示层改动。
- **按序号取消单条**：只做「取消本会话全部」。序号会随插入/清理漂移，
  在群里容易取消错对象；要按条取消，等 WebUI 台账提供 id 再接。
- **重复提醒**：第一版只做一次性；第二轮已补上（见 §8，存的是七段 cron）。
  周期性的"日程 / 计划"仍归 `schedule/`：提醒只负责"到点说一句话"，
  不参与日程生成与推进。
- **让提醒进入她的记忆/意识流**：刻意不进。提醒是用户的委托，
  不是她的经历；进了意识流会让她在之后主动聊起「我提醒过你」，
  那不是这次要的效果。

## 6. 验收记录

- `cargo check --all-targets --message-format=short`：通过，0 error / 0 warning。
- `cargo test --lib`：**345 passed / 0 failed**。本轮新增 11 条：时间解析 7
  （相对量、跨天、缺省时刻、跨年、过期年份、非法日期、闰日），
  `reminder` 表 3（会话隔离、到点筛选与幂等标记、到点顺序），只读 API 1；
  `util::time` 另加 1 条日期正反解。配置三处同步由既有测试
  （`template_covers_every_config_field`、`every_config_leaf_is_exposed_in_admin_ui`、
  `template_has_no_unknown_keys`）一起钉住。
- `cd frontend && npm run build`：**通过**（vite 6.4.2，`dist/index.html`
  771.61 kB）。这次产出的页面已包含「配置 → 提醒」段；`build.rs` 随后按输入
  指纹重建并写入 `frontend/.last-build`，所以 `cargo check` 走的是标准构建
  路径，没有旁路补丁。
- `GET /api/reminders`：只读；非 GET 由 `admin::reminder_api` 的单测固定为 405。
- 第二轮（自然语言入口，§8）复跑：`cargo check` 仍 0 error / 0 warning，
  `cargo test --lib` **352 passed / 0 failed**；新增 `reminder::cron` 7 条
  （一次性 / 每天 / 每周 / 每月每年 / 重复标签 / 非法表达式 / 一次性助手）。

## 7. 改动量与超出预算的部分

两轮合计约 1300 行（第一轮 800：`reminder` 命令入口 + 状态库 + 投递 + 台账；
第二轮 500：`reminder/cron` 生成与求值、`set_reminder` 工具、重复排期），
其中测试约 300 行，明显超出 400 行的单轮预算。

没有为了压到 400 行再切一刀：提醒的最小闭环是「理解 → 存储 → 到点投递 →
用户能查能取消」，少任何一段都无法验收（只做解析不投递，就是今天 README
的状态）。已经按 §5 砍掉 WebUI 与按序号取消；下一轮的前端页面会直接复用
本轮的只读 API。

## 8. 第二轮：自然语言入口（function call → cron）

第一版只认 `提醒我:21:30 吃药` 这种标准写法，正常人不会那样说话
（会说「提醒我九点吃药」「明天早上记得拿伞」）。第二轮把入口换成
**她说人话，模型只做理解，换算仍由确定性代码完成**：

| 环节 | 谁做 | 说明 |
|------|------|------|
| 听懂 | 模型 | 语音工具 `set_reminder(content, year, month, day, hour, minute, repeat)`；系统提示里本来就有当前时间 |
| 换算 | `reminder::cron::build` | 绝对时刻 → 七段 cron；模型**不写 cron**，星期/闰日/段序是它最容易错的地方 |
| 存储 | 状态库 | `repeat_cron` 保存规则，`due_at` 保存下次触发 |
| 触发 | 维护线程 | 投递后 `next_after` 求下一次：有就推进 `due_at`，没有就结束 |

生成的表达式（秒 分 时 日 月 星期 年，星期 0=周日）：

| repeat | 表达式 |
|--------|--------|
| `none` | `0 M H D Mo * Y` |
| `daily` | `0 M H * * * *` |
| `weekly` | `0 M H * * W *` |
| `monthly` | `0 M H D * * *` |
| `yearly` | `0 M H D Mo * *` |

几条刻意的取舍：

- **语法收窄**：每段只接受 `*` 或具体数字，秒固定 0。既然表达式只由本模块
  生成，"解析"就没有歧义，也不需要为模型写错 cron 兜底——它根本碰不到 cron。
- **群聊仍只认管理员**：与命令式 `提醒我:` 同一条规矩；工具里显式拒绝非管理
  员的群请求，否则谁都能让群里多一条定时广播。
- **老库补列**：`db/reminder.rs::migrate` 用 `ALTER TABLE ... ADD COLUMN`
  补 `repeat_cron`（`CREATE TABLE IF NOT EXISTS` 不会给已存在的表加列），
  与 `mind/archive` 的做法一致。
- **"每月 31 号"遇到 2 月跳过**：cron 语义如此（2 月没有 31 号），不补成 2 月末；
  "每年 2 月 29 日"同理，四年才响一次。这是规则，不是 bug，测试里写明了。
## 9. 第三轮：频率防护与管理面

### 为什么要在落库前拦

「每秒提醒我」「每毫秒提醒我」「每分钟提醒我」不是提醒，是刷屏或注入。
即使模型照做，也不能让它变成真正的定时广播——防护不能靠提示词自律，
必须放在**写库之前**，且每一道闸门都独立可调：

| 闸门 | 配置 | 默认 | 挡住什么 |
|------|------|------|----------|
| 内容长度 | `reminder.max_chars` | 200 | 超长正文（多半不是提醒） |
| 滤壳 | 强制 | — | 会被原样存下、之后原样说出的注入内容 |
| 最小提前量 | `reminder.min_lead_minutes` | 1 | 「现在就提醒我」「每秒」 |
| 最小间隔 | `reminder.min_gap_minutes` | 10 | 同一会话把提醒刷成消息流 |
| 未到点名额 | `reminder.max_pending` | 5 | 堆积 |
| 每日上限 | `reminder.daily_limit` | 20 | 慢慢刷 |

顺序固定为：内容 → 提前量 → 名额/间隔 → 日上限。任何一道不过就返回一句人话
（模型转述给用户），不写库、不排期。间隔判定是纯函数 `too_close`，边界
（正好等于间隔算通过）有单测钉住。

### 管理面

- **管理员命令**：`提醒列表`（跨会话，带稳定 id）、`删除提醒:<编号>`；
  与其它管理员命令同一权限模型（群聊/私聊都只认 `admin_qq`）。
- **WebUI「管理 → 提醒」**（`frontend/src/views/RemindersView.vue`）：
  未到点 / 一次性 / 重复 / 最近已发 四个计数，按内容或号码搜索，
  单条删除，一键清空未到点。
- **接口**：`GET /api/reminders`、`DELETE /api/reminders/{id}`、
  `DELETE /api/reminders`（清空）。删除只作用于 `fired_at = 0`，
  已投递的历史保留，才能回答"昨天那条到底发了没有"。

### 验收

- `cargo check --all-targets`：通过，0 error / 0 warning；
- `cargo test --lib`：**356 passed / 0 failed**，比上一轮多 4 条
  （间隔边界 2 条、管理 API 的 405/400/清空 3 条替换了原来单条的 405 测试）；
- `cd frontend && npm run build`：通过；`cargo check` 期间 `build.rs`
  已按指纹重建并嵌入新页面，页面与配置项都在内嵌 UI 里。
## 10. 第四轮：服务端分页与重启后的补发

### 分页（列表不再整表返回）

| 位置 | 之前 | 现在 |
|------|------|------|
| 接口 | `GET /api/reminders` 返回 pending 100 + recent 100 | `?kind=pending|fired&offset=&limit=&q=`，返回 `{kind, offset, limit, total, counts, items}` |
| 查询 | 全表读 | `LIMIT/OFFSET`，搜索与分页共用同一 `WHERE` |
| 页面 | 一屏列表 | 待发/已发两栏，20/50/100 每页，上一页/下一页，回车搜索 |

两个细节：

- `limit` 默认 20、上限 100。再大就不是"翻着看"，而是导出，会把整表拉进浏览器。
- 搜索在服务端完成（`q` 命中内容或号码）。若只在当前页做前端过滤，
  "总数 / 页数"会与实际结果不一致——这是分页与搜索拼在一起时最常见的错。

### 重启后依旧执行

提醒本来就写在状态库（SQLite/WAL），重启不丢。这一轮补的是让它"真的按时响"：

1. **独立节拍**：投递从周期维护里拆出来，改成 `schedule_reminder_tick`（30 秒）。
   周期维护的间隔是 `proactive.check_interval`，可被调大；提醒不能跟着一起变慢。
   单飞标志保证同一时刻只有一个扫描线程，否则两轮扫描会各发一次。
2. **补发说明**：停运期间错过的提醒，恢复后第一次扫描就发出；迟到 ≥1 小时时
   消息里注明"本来该在 … 提醒你"，避免用户误以为这是刚刚才安排的。
3. **持久化测试**：`reminders_survive_a_reopen` 用真实文件库写入 → 关闭 → 重新打开，
   断言提醒还在、且能被 `due_reminders` 捡到——这正是重启后补发走的同一条路径。

### 验收

- `cargo check --all-targets`：通过，0 error / 0 warning；
- `cargo test --lib`：**359 passed / 0 failed**（新增分页/过滤 1 条、文件库重开 1 条、
  API 查询串与中文解码 1 条）；
- `cd frontend && npm run build`：通过，页面与分页控件已嵌入。


