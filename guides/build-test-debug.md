# 构建、测试与排障

## 适用场景
提交前验收、排查编译/测试/运行问题、看日志时先读这篇。

## 常用命令
- `cargo check --all-targets --message-format=short`：0 error、0 warning。
- `cargo test --lib`：全量单测；也可用模块前缀过滤，如 `cargo test --lib conversation::`。
- `cargo clippy --all-targets --message-format=short`：改动较大时补跑。
- `cargo build --release`：发布构建；`config.example.yaml` 通过 `include_str!` 嵌入，改模板后需重新编译。
- `cd frontend && npm run build`：仅前端改动后需要；产物嵌入 `src/admin/ui.rs`，不要手动改构建产物。

## 提交前检查
- `git status` / `git diff --stat` / `git diff --cached --name-only`：确认只包含本轮文件。
- `docs/` 一律不提交；不要用 `git add -f` 绕过。
- 不提交 `frontend/dist/`、`src/admin/ui.rs` 等构建产物（构建命令负责生成）。

## 退出接口验收
- 涉及线程或退出路径的改动：先 `cargo build`，由宿主加载 `target/debug/plugin_ai_chat.dll`，调用宿主 `NativeRuntime::request_exit()` 后再 `stop(Some(5s))`，确认 `exited=true` 且装卸载后插件 DLL 副本可以删除；管理后台 token 为空和启用两种情况都要覆盖。
- 只用 `cargo test --lib` 通过不能证明退出路径正常：必须实际加载 DLL 调用 `plugin_exit`，否则残留线程（日志、监听、队列）在卸载时会让进程崩溃。

## 日志与排障
- 日志目录 `data/plugin_ai_chat/logs/`，按天滚动；WebUI「系统 → 运行日志」可看最近文件与按模块筛选。
- 主循环卡顿优先查：embedding、定时任务、AI 调用是否被放到后台线程；1ms tick 里不允许阻塞。
- `config::init()` 里不要用 `expect`（extern "C" panic 不刷日志）；`handle_*_msg` 入口要过滤 `self_qq`；`push_history` 持锁调 AI 会死锁。
- embedding 批量上限 `MAX_BATCH_SIZE=50`；向量存储 v2 用 content 作 key。

## 真实 API 验证
- 多模态/图片验证用复杂真实截图 + 仓库真实 `defaults/voice.prompt` + `core_rules.prompt`，不要用简化 system prompt 得出风格结论。
- 只能在会话里临时使用 API key，不要把密钥写入任何文件或提交。
