# 架构速览

## 先看这里
- 项目规则索引：`AGENTS.md`；构建/测试/已知陷阱：`guides/build-test-debug.md`
- 完整系统说明：`SYSTEM_OVERVIEW.md`
- 本文件只回答「模块在哪、数据怎么流、改动前要知道什么」。

## 运行时骨架
- 插件入口是 `src/lib.rs` 的 `plugin_main`；1ms tick 的消息主循环只做轻量转交，网络/磁盘/模型调用都必须在后台线程或专用处理线程执行。
- 群聊走 `src/conversation/mod.rs` → 感知/工作记忆/社会模型 → `BatchBuffer` 聚合 → `conversation/handler.rs` → `voice` → `ai::run_tool_loop` → `sender`。
- 私聊走 `conversation/handler.rs::process_message`，同样复用 `voice` 与工具循环。
- 所有模型调用最终进入 `src/ai/client.rs::chat_completion`（重试、熔断、用量统计的唯一入口）。
- 消息处理主循环是 1ms tick 的非阻塞循环：embedding、定时任务（proactive / memory_review / 回神与睡前整理）、长超时模型调用链都必须在后台线程执行。

## 目录职责
| 目录 | 职责 |
| --- | --- |
| `src/ai/` | Provider、工具循环、消息类型、出口守门、模型路由 |
| `src/conversation/` | 批次、私聊/群聊调度、感知（perception/observe）、图片台账、历史、焦点 |
| `src/voice/` | 语音合一：提示装配、工具、群聊/私聊表达、回神、睡前整理 |
| `src/mind/` | 意识流、感官、回神、日记、人物档案、社会世界模型、表达习惯 |
| `src/memory/` | SQLite 长期记忆、BM25 + 向量检索、知识图谱 |
| `src/vision/` | CQ 图片解析、图片源准备、兼容视觉 API |
| `src/sticker/` | 表情包缓存、VLM 选图、注册、发送 |
| `src/anti_injection/` | 多层防注入与记忆滤壳 |
| `src/config/` | 配置结构、默认值、热重载与保存 |
| `src/admin/` | Web 管理后台路由与各领域 API |
| `src/db/` | 唯一权威状态库（SQLite/WAL）与旧数据迁移 |

入口与旁路文件：`src/lib.rs`（`plugin_main` 与周期维护编排）、`logging.rs`（插件自有日志管线）、`log_files.rs`（滚动日志清理）、`maintenance.rs`（后台维护节拍）、`notice.rs`（NapCat 通知）、`request.rs`（好友申请/群邀请）、`recall.rs`（撤回摘除）、`mute.rs`（群禁言）。

## 数据流要点
- 群消息先做 CQ 归一、工作记忆、社会模型观察、防注入，再进批次；视觉在 `conversation/observe.rs` 处理。
- 普通图片作为多模态内容直传主模型；表情包是独立消息类型，用 `[表情包: 描述]` 进入提示。
- 批次交出去之前依次过：危机判定、配额、焦点、沉默冷却、`speak_score` 门控；被点名/危机可穿透。
- 模型返回纯文本即发言；工具调用走同一条 `run_tool_loop`；沉默是合法结果。
- 历史窗口裁掉的旧对话压缩成滚动摘要（校验后随群聊/私聊上下文发送）；表达学习按群累计/归并；回复去重与表情包防连发台账跨线程共享。

## 持久化
- 状态库：`data/plugin_ai_chat/memory.db`（SQLite/WAL）。
- JSON 状态文件在数据目录下；进程内不再维护用户/群缓存。
- 配置：`config.example.yaml` 是默认值唯一来源，启动时 `include_str!` 解析；`config::save()` 做类型化序列化 → 回读校验 → 原子落盘。
- 不再使用进程内 USER_CACHE / GROUP_CACHE 等内存缓存；RECENTLY_INJECTED、RECENT_KEYWORD_EXTRACTS、USER_BEHAVIORS 等磁盘持久化并自动过期清理。

## 退出与卸载
- 宿主在禁用、删除、更新、热重载前调用导出的 `plugin_exit()`；回调只调用 `shutdown::request_stop()` 发出停止信号，必须立即返回，禁止在回调里做耗时清理。
- `plugin_main` 主循环、周期维护、通知/请求/消息队列、Growth Lab 观察线程、管理后台监听与连接线程都通过 `shutdown` 模块感知停止；`logging::spawn` / `spawn_named` 会为每个线程登记完成标记，`run_plugin` 的收尾守卫等待全部登记线程退出，随后 `plugin_main` 调用 `logging::shutdown()` 释放日志后台线程。
- 新增常驻循环必须使用 `shutdown::is_running` / `shutdown::sleep` / `shutdown::recv`，新增线程必须走 `logging::spawn` 或 `logging::spawn_named`，不能直接用 `std::thread::spawn`，否则退出时仍会有线程执行插件代码，动态库无法安全卸载。
- 管理后台由 `admin/http.rs` 自己持有 `TcpListener` 与连接线程，不再使用 tiny_http 的 Server 线程池；tiny_http 仅保留为测试依赖。

## 改动纪律
- 不允许在 1ms 主循环里做网络、磁盘、数据库或长耗时操作。
- 不靠新增 if 分支/兼容层/开关打补丁；优先删除、重写、合并或拆出完整模块。
- 新配置必须同步 `config.example.yaml`、`src/config/structs.rs`、`frontend/src/views/ConfigView.vue`。
- 修改 `defaults/*.prompt` 必须归档旧文本到 `defaults/legacy/` 并写入 `src/prompt/manager.rs` 历史表。
