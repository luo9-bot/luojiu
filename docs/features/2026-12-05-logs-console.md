# 运行日志控制台：在 WebUI 里读日志、直接定位问题点

- 日期：2026-12-05
- 方向：完善 WebUI 日志显示与日志系统，读日志即可快速定位问题点
- 状态：已实现（验收结果见文末）

## 1. 这个方向已经有什么（动手前核对）

| 已有实现 | 位置 | 作用 |
|----------|------|------|
| 分文件日志 | `src/lib.rs` `plugin_main` 的 tracing subscriber | 按天滚动写 `data/plugin_ai_chat/logs/ai_chat.log.YYYY-MM-DD`，同时输出控制台 |
| 日志级别配置 | `config.log.enabled` / `config.log.level` | WebUI 配置页可改，重启生效 |
| 记忆操作日志 | `memory/ops_log.rs` +「数据 → 内存监视」 | 只覆盖记忆操作，不是进程日志 |
| 审计/成长观测 | `/api/audit`、`/api/growth-lab` | 领域事件，不是运行日志 |

结论：**日志"写"已经实现，日志"读"完全没有入口**。今天的排障路径是
"登录服务器 → 找到 data 目录 → `tail -f ai_chat.log.2026-12-05`"，
WebUI 里没有任何页面能看到进程日志，前端也没有 `/api/logs`。
另外日志行 `with_target(false)` 把 tracing target 关掉了，
一行 `ERROR memory: 向量写入失败` 看不出是哪个模块、哪个文件报的。

## 2. 候选切片

### 候选 A（选中）运行日志控制台 + 日志行带来源模块

- 用户可见行为：WebUI「系统 → 运行日志」列出日志文件（当天/历史），选择文件后按
  时间倒序显示最近的日志行；可按级别（全部/调试/信息/警告/错误）与关键词
  （消息内容 + 模块路径）筛选；顶部「问题来源」按模块聚合 WARN/ERROR 计数，
  点一下就筛到该模块；可开启 3 秒自动刷新。
- 涉及文件：`src/admin/log_api.rs`（新增）、`src/admin/mod.rs`、`src/config/init.rs`、
  `src/config/mod.rs`、`src/lib.rs`、`frontend/src/views/LogsView.vue`（新增）、
  `frontend/src/App.vue`、README.md、SYSTEM_OVERVIEW.md。
- 配置项变化：无新增字段。日志目录与级别继续用既有 `log:` 配置。
- 预计改动量：约 400 行（后端 210 / 前端 200 / 接线 15）。
- 风险：低。只读文件、只读尾部 512 KB、文件名白名单（拒绝路径分隔符）；
  在 tiny_http 线程内完成，不触碰 1ms 主循环；不改日志写入路径的目录与级别语义。
- 为什么选它：这是"读日志定位问题"唯一缺失的一环，且能在一轮内完整交付：
  从磁盘读到 JSON 到页面筛选的链路全部可验证，没有需要多轮调参的不确定项。

### 候选 B 日志保留策略（本次不做）

- 用户可见行为：`log.retention_days` 控制保留天数，后台线程清理过期日志文件。
- 涉及文件：`src/config/structs.rs`、`config.example.yaml`、`ConfigView.vue`、`src/lib.rs` 或 maintenance。
- 配置项变化：新增 `log.retention_days`（默认 14）与相应前端字段。
- 预计改动量：约 120 行。
- 风险：中。删除文件是破坏性动作，需要处理"正在写入的当天文件"、目录里
  非本插件文件；而且它解决的是磁盘占用，不是"定位问题"。
- 先不做的原因：与本次目标（快速定位）不正交，且删除类功能应当单独一轮、单独验收。

### 候选 C 结构化故障台账（本次不做）

- 用户可见行为：自定义 tracing Layer 把 WARN/ERROR 写入有界环形缓冲，
  按"错误签名"去重计数并记录 first/last seen，WebUI 显示"当前未解决的问题"。
- 涉及文件：新增 `src/diagnostics/ledger.rs`、`src/lib.rs` subscriber 组装、admin API、新页面。
- 配置项变化：无（或增加容量上限）。
- 预计改动量：约 350 行，但需要自定义 Layer、全局缓冲与锁，且要防止日志写入反向阻塞。
- 风险：中高。Layer 在每一次 `warn!/error!` 上同步执行，写错会把日志变成热点路径；
  错误签名归一化（数字/QQ 号/路径）本身需要单独调参。
- 先不做的原因：A 已经能从日志尾部聚合出"哪个模块在报错"，C 的增量价值
  主要是跨天去重；等 A 的读路径稳定后再决定是否值得为它引入自定义 Layer。

## 3. 本次设计（候选 A）

### 目标

在 WebUI 内直接读运行日志，并且让每一行日志自带"来源模块"，
使"哪一行、什么时候、哪个模块、报了什么"在一个页面里闭合。

### 用户可见行为

1. 侧边栏「系统 → 运行日志」新增页面，默认展示最新日志文件的最后 400 行，时间倒序（最新在上）。
2. 文件下拉框列出 `ai_chat.log*`（最多 14 个，按修改时间倒序），可回看历史天。
3. 级别下拉：全部 / 调试及以上 / 信息及以上 / 警告与错误 / 仅错误；关键词框匹配消息与模块路径。
4. 顶部「问题来源」：WARN/ERROR 按 tracing target 聚合的计数，点击即把关键词设为该模块。
5. 日志行按级别着色：ERROR 红底、WARN 黄底，时间只显示 `HH:MM:SS`，模块去掉 `plugin_ai_chat::` 前缀。
6. 开启"自动刷新"后每 3 秒重读；读取失败时在页面上显示错误，而不是静默空白。

### 日志格式变更

`src/lib.rs` 两个 fmt layer 去掉 `.with_target(false)`：文件与 stdout 统一为

```
[2026-12-05 14:30:45]  WARN plugin_ai_chat::admin::mod: admin: 跳过非法响应头
```

解析器同时兼容历史文件（无 target 行按整行作为消息），因为旧文件仍在磁盘上。
target 识别规则：以 `::` 连接的小写标识符路径，或恰好等于 crate 根 `plugin_ai_chat`；
中文消息里常见的 `admin: xxx` 不会被误判成模块。

### 接口

`GET /api/logs?file=<文件名>&lines=<行数>`

- `file` 省略时取最新文件；文件名必须匹配 `ai_chat.log` 前缀且只含 `[A-Za-z0-9._-]`，否则 400。
- `lines` 默认 400，范围 1..=2000。
- 返回：

```json
{
  "enabled": true, "level": "info", "dir": ".../logs",
  "files": [{"name":"ai_chat.log.2026-12-05","size":12345,"modified":1764900000}],
  "file": "ai_chat.log.2026-12-05", "truncated": false,
  "entries": [{"ts":"2026-12-05 14:30:45","level":"WARN","target":"plugin_ai_chat::admin::mod","message":"admin: ..."}]
}
```

- `entries` 为时间倒序；只读文件末尾 512 KB，`truncated=true` 表示超过该窗口。

### 涉及模块

| 模块 | 改动 |
|------|------|
| `config::init` | 新增 `logs_dir()`：日志目录与数据目录同源推导，插件入口与 admin 共用一处 |
| `admin::log_api` | 新增：列文件、尾部读取、行解析、JSON 组装，含解析/白名单/截断测试 |
| `admin::mod` | 注册 `/api/logs` 路由 |
| `lib.rs` | 日志目录改用 `logs_dir()`；fmt layer 打开 target；启动完成改为 INFO 并带版本/模型（日志起点可见） |
| `LogsView.vue` | 新增页面（筛选、问题来源、自动刷新、级别着色） |
| `App.vue` | 侧边栏登记「运行日志」 |

### 验收标准

1. `GET /api/logs` 返回 `entries`（时间倒序）与 `files`；无日志文件时返回空数组而不是 500。
2. `?file=../config.yaml`、`?file=config.yaml` 返回 400，且不读取目录外文件。
3. 只有文件末尾 512 KB 被读取；跨窗口首行被丢弃，不产生半条日志。
4. 解析器：带 target 行、历史无 target 行、消息内换行续行、非日志行四种情形均有测试。
5. WebUI 页面可切换文件、按级别/关键词筛选、点击「问题来源」按模块过滤、自动刷新可用。
6. `cargo check`、`cargo test`、`cd frontend && npm run build` 全部通过。

### 刻意不做

- 不做日志保留/清理（候选 B）：删除是破坏性动作，单独一轮验收。
- 不做故障去重台账（候选 C）：自定义 Layer 会进入每一次 warn/error 的同步路径。
- 不做服务端关键词过滤/分页：一次请求最多 2000 行，筛选在浏览器本地完成，
  减少请求数也避免服务端再写一套过滤语义。
- 不新增配置字段：日志目录与级别已由 `log:` 表达，再加开关会出现两套真相。

## 4. 实际改动量与未做部分

- 后端 `src/admin/log_api.rs` 386 行（含 8 个解析/白名单/截断测试与模块边界说明），
  前端 `LogsView.vue` 173 行，接线与日志格式约 25 行，文档另计。
- 比预估的 400 行多出的部分是测试与样式，功能范围没有扩大；
  仍属本次切片之外的是候选 B（保留/清理）与候选 C（故障去重台账），已在上面写明不做的理由。

## 5. 验收记录（2026-12-05，本次执行环境）

| 项目 | 结果 |
|------|------|
| `cargo check`（影子树） | 通过，0 warning |
| `cargo test`（影子树） | 322 passed / 0 failed（含 `admin::log_api` 8 项新测试） |
| `rustfmt --check src/admin/log_api.rs` | 通过 |
| Vue SFC 解析（`@vue/compiler-sfc`） | App.vue、LogsView.vue 模板与脚本均编译通过 |
| `cargo check`（仓库内） | **未执行**：本机沙箱拒绝写 `target/`（`.cargo-build-lock` 权限拒绝） |
| `cd frontend && npm run build` | **未执行**：沙箱拒绝写 `frontend/dist`，且禁止带管道的子进程（esbuild / `net use` 均 `spawn EPERM`） |
| `git commit` | **未执行**：`.git/index.lock: Permission denied` |

"影子树"指把 `src/`、`Cargo.toml`、`Cargo.lock`、`defaults/`、`config.example.yaml`、
`frontend/src`、`frontend/dist` 复制到工作区内可写目录，**只把 `build.rs` 换成空 `main`**
（构建脚本要跑 npm，而 npm 在本沙箱不可用）。编译的是同一份源码，差异只在构建脚本。

权限恢复后需补跑：`cargo check` → `cargo test` → `cd frontend && npm run build`，
再提交本轮改动（含本文件）。
