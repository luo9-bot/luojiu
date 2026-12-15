# 逐文件源码索引

下面列出当前工作树中 `src/` 的 186 个 Rust 文件、`frontend/src/` 的 30 个视图与 `App.vue`（测试函数不纳入说明）。体量变化时以 `rg --files` 为准；先按目录阅读，再用 `rg` 反查调用关系。

## 根与基础

| 文件 | 阅读重点 |
| --- | --- |
| `src/lib.rs` | `plugin_main`、全局锁、队列、门禁、Bus 消费 |
| `src/maintenance.rs` | 周期维护：调度器只判定投递，作业在后台线程（计划生成、记忆审查、心灵 tick、清理） |
| `build.rs`（仓库根目录） | 前端过期检测、npm 构建、嵌入触发 |
| `src/circadian.rs` | 昼夜节律连续函数 |
| `src/social_battery.rs` | 电量消耗、恢复、倦怠 |
| `src/tracking.rs` | API 调用/Token 追踪辅助 |
| `src/logging.rs` | 插件自有日志管线：Dispatch 只装本线程，绝不设置进程全局订阅 |
| `src/log_files.rs` | 滚动日志保留：按 mtime 清理过期文件，文件名白名单与读路径共用 |
| `src/request.rs` | 好友申请与群邀请：`Kind`/`Entry`/`Ledger`、附言剥 CQ + 滤壳、台账落盘、NapCat 决策 |
| `src/recall.rs` | 撤回摘除：`MessageRef`/`Recalled`/`Ledger`、30 分钟台账与上限、待摘除队列、删工作记忆行 |
| `src/mute.rs` | 群禁言状态：`on_muted`/`on_unmuted`/`is_muted`，按群保存截止时刻，`CachedJson` 落盘 `mute.json`，到点自动失效 |

## 消息与体验

| 目录 | 文件 |
| --- | --- |
| `conversation` | `mod.rs` 路由和命令；`handler.rs` 批次处理；`batch.rs` 过期分发；`attention.rs` 注意力；`perception.rs` 感知（`perception/tests.rs` 单测）；`observe.rs` 一条消息→一段感知；`drift.rs` 注意力漂移；`history.rs` 私聊历史落盘；`turn.rs` 单轮形状；`interruption.rs` 打断 |
| `voice` | `mod.rs` 语音合一、上下文注入、模型输出解析和回神结果；`prompt.rs` 提示装配；`tools.rs` 工具 schema 与执行；`digest.rs` 睡前整理层（日记/人物/愿望工具） |
| `working_memory` | `mod.rs` 类型出口；`operations.rs` 群短期消息 CRUD、窗口和归档 |
| `conversation_end` | 告别/确认词预筛和工具判断 |
| `activity` | `mod.rs` 活动类型、阶段、进度和 Bot 消息推进 |
| `emotion` | `mod.rs` 导出；`state.rs` 状态/衰减/持久化；`detect.rs` AI 情绪分析 |
| `crisis` | `mod.rs` 关键词 + AI 危机等级与更新 |

## AI 与 Prompt

| 目录 | 文件 |
| --- | --- |
| `ai` | `client.rs` HTTP；`provider.rs` OpenAI 兼容业务；`types.rs` 请求/响应/工具类型；`tool_loop.rs` 多轮工具；`tools.rs` 计划/记忆工具；`error.rs` 错误与沉默；`guard.rs` 泄漏/回声检查；`shadow.rs` 影子统计；`mod.rs` 出口 |
| `prompt` | `manager.rs` 模板加载/热重载；`renderer.rs` 变量替换；`mod.rs` 出口 |
| `learner` | `store.rs` 表达/黑话数据；`extract.rs` 对话提取与学习门槛；`mod.rs` 选择逻辑出口 |

## 记忆、数据与心灵

| 目录 | 文件 |
| --- | --- |
| `memory` | `mod.rs` 初始化/公共检索；`store.rs` 文件存储；`operations.rs` 业务操作；`extract.rs` 提取；`review.rs` 复习；`embedding.rs` embedding；`vector_store.rs` 向量；`graph.rs` 图谱；`cognitive_biases.rs` 偏差；`unpredictability.rs` 遗忘/联想；`ops_log.rs` 日志；`retrieval/{mod,bm25,vector,fusion,threshold,forgetting,posterior_graph,eval}.rs` 检索流水线 |
| `mind` | `mod.rs` 组合出口；`stream.rs` 意识流；`sensation.rs` 感官；`wake.rs` 回神/睡前整理；`diary.rs` 日记；`persons.rs` 人物档案；`recall.rs` 联想；`social/mod.rs` 社会世界模型（`observe.rs` 观察、`score.rs` 门控打分、`context.rs` 感官注入、`tests.rs` 单测）；`security.rs` 滤壳审计；`wish.rs` 愿望；`foraging.rs` 信息觅食；`style.rs` 风格；`self_model.rs` 自我认识；`voice_habits.rs` 说话形状的自观察；`growth_lab.rs` 门控/回复的实验记录；`archive.rs` 行为档案 |
| `person_info` | `mod.rs` 事实提取；`store.rs` 档案存取；`relationship.rs` 关系维度与事件 |
| `archive` | `mod.rs` 工作记忆和长期记忆归档 |
| `db` | `schema.sql` 表/索引；`mod.rs` 连接、schema、激活、黑名单、单例行、按用户行；`conversation.rs` 私聊历史；`reminder.rs` 提醒；`working_memory.rs` 工作记忆；`usage.rs` API 用量；`state_json.rs` 单行状态 JSON 读写的唯一实现；`emotion.rs` 情绪状态；`quota.rs` 群聊配额；`shadow.rs` Turn 契约影子观测；`audit.rs` 后台操作审计；`snapshot.rs` 整库快照与恢复；`legacy.rs` 旧 JSON 迁移 |

## 安全、发送与辅助

| 目录 | 文件 |
| --- | --- |
| `anti_injection` | `mod.rs` 管线；`scan.rs` 三层共享扫描（输入/输出/记忆滤壳共用）；`unicode.rs` 字符；`normalize.rs` 归一化；`patterns.rs` 模式引擎；`patterns/tables/` 词表与权重（`mod.rs` 类型与再导出，`strong.rs`/`weak.rs`/`combo.rs` 三张表）；`structure.rs` 结构；`semantic.rs` 语义；`scorer.rs` 评分；`decision.rs` 决策；`sandbox.rs` 灰区；`behavior.rs` 信誉；`memory_guard.rs` 记忆/内心保护 |
| `sender` | `mod.rs` 出口；`send.rs` 发送；`segments.rs` 分段清理；`timing.rs` 延迟 |
| `sticker` | `mod.rs` 发送/VLM；`manager.rs` 注册、选择、维护；`vlm.rs` 内容过滤/描述/网格合图；`store.rs` 存储 |
| `vision` | `mod.rs` 图片 CQ/URL 解析（`tests.rs` 单测） |
| `emoji` | `mod.rs` emoji 识别、移除和纯 emoji 判断 |
| `quota` | `mod.rs` 出口；`store.rs` 配额存储；`segment.rs` 时段；`interest.rs` 兴趣 |
| `schedule` | `mod.rs` 出口；`store.rs` 日/周/月计划和目标（`store/tests.rs` 单测） |
| `personal_tasks` | `mod.rs` 个人任务提取、到期复查、提醒 |
| `cron` | `mod.rs` 任务事件与回复中 cron 解析 |
| `reminder` | `mod.rs` 提醒命令与 `set_reminder` 工具；`cron.rs` 七段 cron 换算与下一次排程 |
| `extension` | `mod.rs` 内置能力与 manifest 扩展登记；`runtime.rs` 扩展运行时的宿主交互；`market.rs` 市场目录后台刷新与本地缓存 |
| `util` | `fs.rs` 原子文件；`json.rs` JSON；`jsonl.rs` append-only 行文件；`http.rs` HTTP；`regex.rs` 正则；`sync.rs` 锁恢复；`ingest.rs` 主循环→工作线程的转交队列；`text.rs` 文本；`time.rs` 时间；`mod.rs` 出口 |

## 状态、运行时与管理台

| 目录 | 文件 |
| --- | --- |
| `state` | `shared.rs` 跨线程状态；`local.rs` 本地状态；`mod.rs` 出口 |
| `runtime` | `mod.rs` 出口；`reply_dedup.rs` 回复去重 |
| `config` | `structs.rs` 配置根类型与领域结构；`structs/defaults.rs` 全部 `default_*`；`structs/surface.rs` 视觉/Embedding/风格/文案/日志/后台；`init.rs` 初始化；`access.rs` 读写/热重载；`mod.rs` 出口 |
| `reply_effect` | `mod.rs` 观察入口；`scoring.rs` ASI/窗口/Judge；`store.rs` 效果存储 |
| `admin` | `mod.rs` tiny_http 路由/认证；`handlers.rs` 仪表盘/归档/备份/配额/审计；`mind_api.rs` 心灵；`humanity_api.rs` 人性化与关系；`config_api.rs` 配置；`memory_api.rs` 记忆与工作记忆；`sticker_api.rs` 表情包；`prompts_api.rs` Prompt；`emotion_api.rs` 情绪；`reminder_api.rs` 提醒；`commitments_api.rs` 承诺；`requests_api.rs` 好友申请与群邀请；`log_api.rs` 日志读取；`backup.rs` 备份/恢复；`ui.rs` 嵌入 HTML |

## 前端文件

`frontend/src/main.js`、`api.js`、`App.vue` 是基础；`vite.config.js` 和 `build-rs.js` 控制前端构建/嵌入；`index.html` 是开发入口；`views/` 的 29 个视图分别对应管理台页面：`DashboardView`、`AnalyticsView`、`ConfigView`、`ConversationsView`、`QuotaView`、`StickerView`、`UserMemory`、`WorkingMemory`、`MemoryOpsLog`、`EmotionView`、`HumanityView`、`RelationshipsView`、`MindView`、`MindMemoryView`、`StreamView`、`SocialView`、`SecurityView`、`ArchiveView`、`BackupsView`、`BlocklistView`、`AntiInjectionView`、`ScheduleView`、`CoreView`、`ExtensionsView`、`GrowthLabView`、`PromptsView`、`CommitmentsView`、`LogsView`、`RemindersView`。

## 默认资源

`defaults/` 中的 `core_rules`、`voice`、`memory_*`、`emotion_analyze`、`crisis_ai_detect`、`post_analyze`、`reply_effect_judge`、`learn_style`、`daily/weekly/monthly_plan`、`task_progress`、`vision_describe`、`sticker_content_filtration` 是生产 Prompt；`defaults/legacy/` 仅供迁移/对照，修改前先确认调用方仍引用。
