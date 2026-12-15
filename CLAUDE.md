# ai_chat — QQ 聊天机器人插件

Rust 编写的 QQ 聊天机器人插件，具备 AI 对话、记忆系统、向量检索、防注入、情绪系统等功能。

## 关键规则

### config.example.yaml 是默认配置的唯一来源，必须与 Config 结构体同步

`DEFAULT_CONFIG_YAML = include_str!("../../config.example.yaml")`（`src/config/init.rs`）——
新装用户第一次生成的 `config.yaml` 就是这份模板解析出来的默认值。模板里缺一行、或某行
被注释掉，等于给新用户发一份少一项的默认配置。

保存路径已不是"逐行重写模板"：`config::save()`（`src/config/access.rs`）做
**类型化序列化 → 回读校验 → 原子落盘**，注释不保留，但值不会静默丢失。
所以字段变更要同时改三处，缺一处就是网页旋钮失效或默认值缺失：

- `src/config/structs.rs`：结构体与默认值
- `config.example.yaml`：**非注释形式**（注释行不会成为默认值）
- `frontend/src/views/ConfigView.vue` 的 `sections`：网页上的编辑入口

`src/config/access.rs` 的测试是这条规则的验收锚点：
`example_template_parses_into_config`、`template_covers_every_config_field`、
`template_has_no_unknown_keys`、`admin_ui_field_paths_resolve_in_config`、
`every_config_leaf_is_exposed_in_admin_ui`。

### 内置 prompt 升级要写进历史版本表

`src/prompt/manager.rs` 的 `defaults()` 是 `(名字, 当前内容, 历史版本列表)`。
修改 `defaults/*.prompt` 时必须把被替换掉的旧文本存到 `defaults/legacy/` 并追加进历史列表，
否则已部署实例会把旧内置文本当成"用户自定义"、永远不升级。

### 阻塞主循环是第二大主题

消息处理主循环是 1ms tick 的非阻塞循环。以下操作必须在后台线程执行：
- embedding 调用（`search_memories` 跳过缺失 embedding，`queue_embedding` 达阈值后台刷新）
- 定时任务（proactive / memory_review / 回神与睡前整理 的 AI 调用）
- timing_gate 超时链（`no_error_agent()` 默认 60s 超时，重试 3 次 = 单次最长 3 分钟）

### 内存数据持久化

移除了内存缓存（USER_CACHE / GROUP_CACHE 等），直接读写磁盘。RECENTLY_INJECTED、RECENT_KEYWORD_EXTRACTS、USER_BEHAVIORS 等全部磁盘持久化 + 自动过期清理。

## 项目结构

```
src/
├── lib.rs           # 插件入口 extern "C" fn plugin_main；周期维护的编排
├── logging.rs       # 插件自有日志管线（不抢宿主全局 dispatcher）
├── log_files.rs     # 滚动日志文件（按 log.retention_days 清理）
├── maintenance.rs   # 定时维护节拍（后台线程）
├── notice.rs        # NapCat 通知入口：主循环只转交，独立线程把"发生在她身边的事"写成感官（戳一戳 / 撤回 / 进退群 / 禁言）
├── request.rs       # 好友申请与群邀请：同样只转交，独立线程滤壳入流并落台账（WebUI「系统 → 申请」决定）
├── recall.rs        # 撤回摘除：撤回台账 + 待摘除队列，把被撤回的那句话从批次与群历史里一起摘掉（感觉照旧）
├── mute.rs          # 群禁言状态：被禁言期间暂停群模型调用与发言，仍听群里的历史与感官
├── admin/           # Web 管理后台：路由在 mod.rs，API 按领域分文件
│   ├── handlers.rs  #   归档 / 备份 / 配额 / 审计 / 心灵等路由的处理器
│   ├── config_api.rs / memory_api.rs / prompts_api.rs / sticker_api.rs
│   ├── emotion_api.rs / reminder_api.rs / commitments_api.rs / log_api.rs
│   └── ui.rs        #   include_str!(frontend/dist/index.html)
├── config/          # structs.rs 结构体 / access.rs get-save-reload / init.rs 启动
├── conversation/    # 批次、私聊与群聊调度、感知（perception / observe）、历史
├── voice/           # 语音合一：prompt.rs 提示装配、tools.rs 工具、digest.rs 睡前整理
├── mind/            # 意识流、回神、日记、人物档案、社会世界模型（social/）
├── memory/          # 普通/重要/工作记忆、向量检索（retrieval/）、知识图谱
├── anti_injection/  # 多层防御：unicode → patterns → structure → semantic → scorer
├── ai/              # 客户端、错误与沉默记账、工具循环、模型路由
├── db/              # 状态库：mod.rs 连接与 schema，conversation/reminder/usage/working_memory 分表
├── reminder/ schedule/ cron/  # 提醒、计划、定时
├── sticker/ learner/ reply_effect/  # 表情包、表达学习、回复效果
└── util/            # fs / http / json / regex / sync / text / time
frontend/
├── src/views/       # Vue 页面组件（ConfigView.vue 用 sections 定义字段映射）
├── src/api.js       # API 封装（token 认证）
└── dist/            # 构建产物（嵌入 src/admin/ui.rs）
config.example.yaml  # 配置模板，include_str! 进二进制作默认配置
```


## 构建与部署

- **Rust 编译**: `cargo build --release`（`config.example.yaml` 通过 `include_str!` 嵌入）
- **前端构建**: `cd frontend && npm run build`（产物嵌入 `src/admin/ui.rs`）
- 修改 `config.example.yaml` 后需重新编译 Rust 才生效
- 前端修改后需重新构建前端并更新 `ui.rs`

## 已知陷阱

- `config::init()` 中的 `expect` 在 `extern "C"` 函数中 panic 不会刷新日志，改用 `match` + `tracing::error!`
- `handle_group_msg` / `handle_private_msg` 入口处需过滤 `self_qq`，否则 bot 自己的消息会被当作用户消息处理
- `push_history` 持锁调用 AI 会导致死锁：AI 调用必须移到 `std::thread::spawn` 之后
- v1 向量存储用 ID 字符串作 key，重启后全部 miss 导致 embedding 风暴；v2 存原始 content 作 key
- embedding 的 `embed_batch` 有 `MAX_BATCH_SIZE=50` 限制

## 前端配置页面

`ConfigView.vue` 中 `sections` 数组定义了所有可编辑配置项的映射关系。新增配置字段时需同时：
1. 更新 `config.example.yaml`（非注释形式）
2. 更新 `ConfigView.vue` 的 `sections` 数组
3. 确保 `key` 路径与 `structs.rs` 中的嵌套结构一致