# 架构速览

## 先看这里
- 项目硬性规则与已知陷阱：`CLAUDE.md`
- 完整系统说明：`SYSTEM_OVERVIEW.md`
- 本文件只回答「模块在哪、数据怎么流、改动前要知道什么」。

## 运行时骨架
- 插件入口是 `src/lib.rs` 的 `plugin_main`；1ms tick 的消息主循环只做轻量转交，网络/磁盘/模型调用都必须在后台线程或专用处理线程执行。
- 群聊走 `src/conversation/mod.rs` → 感知/工作记忆/社会模型 → `BatchBuffer` 聚合 → `conversation/handler.rs` → `voice` → `ai::run_tool_loop` → `sender`。
- 私聊走 `conversation/handler.rs::process_message`，同样复用 `voice` 与工具循环。
- 所有模型调用最终进入 `src/ai/client.rs::chat_completion`（重试、熔断、用量统计的唯一入口）。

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

## 数据流要点
- 群消息先做 CQ 归一、工作记忆、社会模型观察、防注入，再进批次；视觉在 `conversation/observe.rs` 处理。
- 普通图片作为多模态内容直传主模型；表情包是独立消息类型，用 `[表情包: 描述]` 进入提示。
- 批次交出去之前依次过：危机判定、配额、焦点、沉默冷却、`speak_score` 门控；被点名/危机可穿透。
- 模型返回纯文本即发言；工具调用走同一条 `run_tool_loop`；沉默是合法结果。

## 持久化
- 状态库：`data/plugin_ai_chat/memory.db`（SQLite/WAL）。
- JSON 状态文件在数据目录下；进程内不再维护用户/群缓存。
- 配置：`config.example.yaml` 是默认值唯一来源，启动时 `include_str!` 解析。

## 改动纪律
- 不允许在 1ms 主循环里做网络、磁盘、数据库或长耗时操作。
- 不靠新增 if 分支/兼容层/开关打补丁；优先删除、重写、合并或拆出完整模块。
- 新配置必须同步 `config.example.yaml`、`src/config/structs.rs`、`frontend/src/views/ConfigView.vue`。
- 修改 `defaults/*.prompt` 必须归档旧文本到 `defaults/legacy/` 并写入 `src/prompt/manager.rs` 历史表。
