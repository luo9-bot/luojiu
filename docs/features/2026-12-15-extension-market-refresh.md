# 2026-12-15 · 扩展市场后台刷新，刷新不再拖住已安装扩展

- 日期：2026-12-15
- 状态：已实现（验收见文末）
- 配置项：无新增

## 背景

管理后台是单线程服务器（`src/admin/mod.rs` 串行处理请求）。`extension::snapshot()` 原来在每次
`GET /api/extensions`、启停切换和改配置的响应里同步请求 `LUO9_EXTENSION_MARKET_URL`，超时上限
30 秒；市场源慢或不可达时，扩展中心刷新会卡住，其他管理接口也被串行阻塞。前端加载态又会把
整块内容换成“正在读取扩展注册表…”，看起来就像刷新后已安装扩展列表消失了。失败时市场目录也
直接清空，没有保留上次成功结果。

## 三个候选切片

### 候选 A（选中）扩展市场后台刷新、本地缓存与失败保留

- **用户可见行为**：
  1. 打开或刷新扩展中心时，已安装扩展列表立即返回，不再等待市场源网络响应。
  2. 点击“刷新目录”立即返回并显示“刷新中…”，市场目录在后台拉取；完成后页面轮询自动更新。
  3. 市场源失败或超时不会清空已安装扩展，也不会清空上次成功缓存的市场目录，只提示刷新失败原因。
  4. 市场目录缓存落盘到 `extensions/market-cache.json`，重启后仍能先显示上次目录；5 分钟内不重复自动拉取，失败后 60 秒再重试。
- **涉及文件**：`src/extension/market.rs`（新增）、`src/extension/mod.rs`、`src/admin/handlers.rs`、
  `frontend/src/views/ExtensionsView.vue`、README、source-catalog、本文件。
- **配置项变化**：无。沿用环境变量 `LUO9_EXTENSION_MARKET_URL`，不新增配置字段。
- **预计改动量**：约 350 行（含新模块与单测、前端、文档）。
- **风险**：低-中。首次配置市场源时页面会先显示空目录并提示“正在后台刷新”，稍后自动出现；
  已有缓存时失败不丢目录。后台线程只做一次 HTTP 拉取并写缓存，失败只记 warn。

### 候选 B（本次不做）市场目录标注“可更新版本”

- **用户可见行为**：已安装外部扩展与市场条目 id 相同时，比较 version 并显示“可更新”。
- **涉及文件**：`src/extension/mod.rs`、`frontend/src/views/ExtensionsView.vue`。
- **配置项变化**：无。
- **预计改动量**：约 80 行。
- **风险**：低。**为什么先不做**：只做版本比较提示，不解决“更新/刷新时卡住、列表消失”的主故障；
  且版本号比较规则需要另行约定，先把刷新链路的阻塞与缓存问题收口。

### 候选 C（本次不做）从市场条目直接下载并替换扩展包

- **用户可见行为**：在扩展中心一键安装/更新市场条目，宿主下载、校验并替换扩展目录。
- **涉及文件**：`src/extension/mod.rs`、`src/extension/runtime.rs`、新增下载/解包模块、前端。
- **配置项变化**：可能需要下载超时、允许来源等配置，并同步三处配置。
- **预计改动量**：400 行以上。
- **风险**：中高。**为什么先不做**：当前 `MarketEntry.download_url` 未约定包格式、校验方式和更新中
  进程安全停启流程；单轮做不完，先解决已有目录刷新的阻塞与列表可见性。

## 目标

把扩展市场目录从“快照同步依赖”改为“可缓存的独立后台资源”：已安装扩展永远不被市场网络状态拖住，
市场目录失败时保留上次成功结果并给出清晰状态。

## 用户可见行为

1. `GET /api/extensions` 立即返回已安装扩展和缓存的 `market`，不发起同步网络请求。
2. `POST /api/extensions/market/refresh` 立即触发一次后台刷新并返回当前快照；前端在 `market.refreshing`
   为真时每 1.2 秒轮询快照，刷新完成后自动展示新目录。
3. 刷新失败时保留旧 `entries`，`market.error` 返回中文原因，`refreshing` 变回 false。
4. 扩展中心刷新期间保留已安装扩展卡片，不再用整页加载态盖住列表；切换启停也不再等待市场源。

## 配置项

无新增。`config.example.yaml`、`src/config/structs.rs`、`ConfigView.vue` 三处本轮不动。

## 涉及模块

| 模块 | 职责 |
|------|------|
| `src/extension/market.rs`（新增） | 市场缓存状态、后台单飞刷新线程、过期/失败退避、落盘与读取、失败保留条目 |
| `src/extension/mod.rs` | `MarketSnapshot` 增加 `refreshing`/`updated_at`；快照改读缓存；`known_extension` 与 `refresh_market` 出口 |
| `src/admin/handlers.rs` | 新增 `POST /api/extensions/market/refresh` 路由 |
| `frontend/src/views/ExtensionsView.vue` | 已安装列表不再被加载态覆盖；市场目录显示后台刷新/失败缓存提示并轮询 |

## 非阻塞与数据边界

- WebUI 请求线程只读内存/缓存并触发后台线程，绝不在请求路径做 HTTP。
- 后台刷新单飞（`AtomicBool::compare_exchange`），缓存落盘复用 `crate::util::try_save_at`。
- 缓存文件只保存市场目录（source、fetched_at、entries），不保存任何扩展状态或配置。

## 验收标准

- `cargo check --all-targets` 通过，0 error、0 warning。
- `cargo test --lib extension` 通过，覆盖解析失败、失败保留缓存、成功清理错误、重试间隔与缓存往返。
- `cd frontend && npm run build` 通过。
- `cargo test --lib config::access` 保持全绿（不动配置）。

## 刻意没做

- **实际下载/替换/安装扩展包**：见候选 C。
- **市场版本比较与更新提示**：见候选 B。
- **扩展运行时热重载/进程管理重构**：本轮只处理市场目录刷新链路。
- **候选 B / C 的进一步实现**：留待后续单轮切片。

## 改动量核对

- `src/extension/market.rs`（新增）：约 290 行（含模块文档与 5 个单测）。
- `src/extension/mod.rs`：快照/校验/刷新出口调整，删除同步 `market_snapshot`。
- `src/admin/handlers.rs`：新增 1 条路由。
- `frontend/src/views/ExtensionsView.vue`：加载态、市场提示与轮询。
- 文档：本文件、README、source-catalog。

## 验收结果（2026-12-15）

- `cargo check --all-targets --message-format=short`：通过，0 error、0 warning。
- `cargo test --lib extension`：9 passed, 0 failed（新增 `extension::market` 5 项）。
- `cargo test --lib config::access`：8 passed, 0 failed。
- `cd frontend && npm run build`：通过（Vite 单文件产物构建成功）。
- `git status` / `git diff --stat`：仅本轮文件。
