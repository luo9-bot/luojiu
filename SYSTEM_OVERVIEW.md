# ai_chat 插件系统总览

## 项目概况

- **语言**：Rust
- **模块数量**：47 个顶层模块（`src/lib.rs` 的 `mod` 声明；不含 `#[cfg(test)]` 的 `tests` 与两个 feature stub）
- **功能定位**：QQ 聊天机器人插件，具备 AI 对话、记忆系统、向量检索、防注入、情绪系统等功能

---

## 已完成系统

### 1. 记忆系统 (`memory/`)

| 子模块 | 文件 | 功能 |
|--------|------|------|
| 多层记忆架构 | `store.rs`, `operations.rs` | 普通记忆、重要记忆、工作记忆；写入统一过滤壳，归一化相同事实只强化已有条目 |
| 向量检索 | `embedding.rs`, `vector_store.rs`, `retrieval/` | embedding + 向量存储，语义搜索 |
| 知识图谱 | `graph.rs` | 有向图实体关系存储，Aho-Corasick + LLM 实体提取，Personalized PageRank 重排序 |
| 认知偏差 | `cognitive_biases.rs` | 确认偏误、近因效应、情绪一致性、锚定效应、可得性启发 |
| 不可预测性 | `unpredictability.rs` | 观点漂移、自然遗忘、联想跳跃 |
| 记忆复习 | `review.rs` | 定期回忆机制 |
| 记忆提取 | `extract.rs` | 从对话中提取记忆 |
| 操作日志 | `ops_log.rs` | 记忆操作记录 |

### 2. 防注入系统 (`anti_injection/`)

**多层防御架构**：

| 层级 | 模块 | 功能 |
|------|------|------|
| 字符层 | `unicode.rs`, `normalize.rs` | Unicode 归一化 + confusable skeleton 防绕过 |
| 模式层 | `patterns.rs` | Aho-Corasick 模式引擎 + 否定上下文抑制 |
| 结构层 | `structure.rs` | 结构化注入检测 (JSON/YAML/XML/Markdown/ChatML) |
| 语义层 | `semantic.rs` | 语义启发式扫描 (提示词泄露/元执行/权限覆盖/间接越狱) |
| 评分层 | `scorer.rs` | 贝叶斯风险融合评分 |
| 决策层 | `decision.rs`, `sandbox.rs` | Shadow Sandbox 灰区决策 |
| 行为层 | `behavior.rs` | 用户行为信誉系统 |
| 上下文层 | `context.rs` | 上下文感知 |

### 3. 情绪系统 (`emotion/`)

| 模块 | 功能 |
|------|------|
| `state.rs` | 情绪状态追踪 (EmotionType, CrisisLevel) |
| `detect.rs` | AI 情绪分析、危机检测 |
| `context.rs` | 情绪上下文注入到 prompt |

### 4. 危机处理系统 (`crisis/`)

- 关键词粗筛 + AI 看用户原话判断的两阶段检测；AI 调用在后台处理线程执行，不阻塞 1ms 主循环
- 危机等级：None / Mild / Severe
- 无频率限制——真正的危机不会被忽略
- 检查过往对话上下文，判断是否一贯消极倾向

### 5. 人性化系统

#### 5.1 昼夜节律 (`circadian.rs`)

基于正弦曲线的连续模型：

- **精力水平**：早晨上升 → 下午峰值 → 晚上下降 → 深夜最低
- **思维清晰度**：类似精力但略有偏移
- **耐心程度**：下午最低（午後疲倦）
- **社交意愿**：下午和傍晚最高
- **幽默感**：晚上较高

#### 5.2 社交电量 (`social_battery.rs`)

- 电量范围：0.0 - 100.0
- 被动模式消耗 rate×0.1，主动发言消耗 rate×1.5
- 倦怠恢复机制
- 情绪消耗修正（焦虑时消耗更快）

#### 5.3 心灵系统 (`mind/`)

《灵魂架构 v2》的核心：她自己的内心活动不再由旧人格器官（自我反思/心理状态/叙事自我，均已退役）模拟，而是由心灵系统承载：

| 子模块 | 功能 |
|--------|------|
| `stream.rs` | 意识流：append-only，72h 消亡；感官、内心、行动、消化各自入流 |
| `sensation.rs` | 感官：把消息与世界转写为她的第一人称体验 |
| `wake.rs` | 回神：意图堆里只有她自己留下的想起，定时器只兑现不产生意愿；夜间睡眠与睡前整理 |
| `diary.rs` | 日记：睡前整理沉淀下的长存记忆 |
| `persons.rs` | 人物档案：她亲笔维护的对每个人的印象与感受；WebUI 可纠正名字与称呼（印象仍由她自己写） |
| `recall.rs` | 联想回忆：由感官触发，跨时间召回往事 |
| `security.rs` | 滤壳审计：内心与沉淀入流前的安全事件记录 |
| `social.rs` | **社会世界模型（v3）**：她感知到的"群里的势"——详见 §5.4 |
| `voice_habits.rs` | 说话形状的自我观察：连着用问句收尾（把话头推回去）、连着附和开场、连着像客服写说明（列步骤 / 「建议你」「首先」 / 编号列表），或连续三轮使用同一起手语（`voice_habits/opener.rs`）时，把"你刚才又这样了"作为体验递给下一轮；不到阈值不出现，30 分钟过期，不改写内容、不参与门控 |
| `rebuttal.rs` | 反驳度限制：`self_review` 用 JSON Output 返回整条与每句的反驳度（0.0~1.0 浮点）和情绪强度；最近 5 条里 2 条以上高反驳时 30 分钟内把上限从 0.65 收紧到 0.35，并把"最近几句有点爱顶回去"作为体验注入下一轮；不参与门控 |

#### 5.4 社会世界模型 (`mind/social/`，v3 · L4)

《灵魂架构 v3》新增第四命题：**社会性**——她在群里生活，不是处理消息。
群聊是一个持续的社会环境，本模块为她维护一份"群里的势"的社会感知：

| 机制 | 说明 |
|------|------|
| 话题线程 | 并行对话线（≤5 条）：实词命中≥2 归入；紧跟（≤90s）单命中也归入；短回复时间挂靠；纯噪声（笑声/图片）不进线程 |
| 参与者注意力 | 指数衰减（τ=20min），信号分档：普通 +0.15 / 点名 +0.30 / @ +0.70 / 被问 +0.50 / 被回应 +0.40 |
| PairBond | 同线程相邻一问一答 +0.05、共同出现 +0.01——"土豆和小王很熟（他们常一来一往）" |
| 未回应提问 | 疑问句（含 X 不 X 正反问）在线程里挂起，有人接则消解——"有人在等" |
| 被忽略感 | 她开口后没人接、没人叫她 → 连续计数，成为她的感官"你刚说的话没人接" |
| SpeakScore 门控 | 开口势 = 话题相关 + 注意力 + 有人在等 + 亲密度 + 线程正热 − 疲惫 − 社交风险 − 连续发言；< 0.18 不唤醒（`humanity.speak_gate` 可调，批次照常入流，她"这轮没注意到"≠"没发生"） |

**架构纪律**：世界模型是感知层不是决策层——零 LLM、纯本地计算、微秒级；
observe 纯内存更新（主循环零 IO），周期 tick（60s）统一衰减与落盘。
"说不说、说什么"仍由她（LLM）在回神里决定；分数只用于门控与"势"的感官注入
（`context_block` → voice::speak_group）。WebUI「心灵 → 群里的势」实时可视化。

#### 5.5 L6 行为学习闭环（留档 → reward → 强化重训）

| 环节 | 说明 |
|------|------|
| 留档 | `mind/archive` 每群 SQLite：群友消息 + (触发, 回复) 配对 |
| Reward | 回复效果追踪的 ASI 评分（0~100）定稿后写回 replies.db `reward` 列（0~1） |
| 强化重训 | `tools/style_trainer/train.py --rewarded`：reward 作为样本权重（w=1+3r），"获得互动的回复风格"概率上升 |

---

### 6. 对话系统（语音管线 `conversation/` + `voice/`）

| 模块 | 功能 |
|------|------|
| `conversation/handler.rs` | 私聊语音路径 + 群聊调度、回复落地簿记 |
| `conversation/batch.rs` | **突发聚合**：按四档场景窗口把一段时间的话凑成一批，一次交给她看 |
| `conversation/history.rs` | **私聊历史落盘**：重启后接回最近 72 小时的对话，遗忘时内存与状态库一起清 |
| `conversation/context.rs` | 场景上下文：状态以第一人称体验注入 |
| `conversation/perception.rs` | **消息段转写**：文本、@、图片、语音、文件、转发、卡片、引用逐段成句；引用回复按 `(会话, 消息号)` 查最近消息台账渲染成 `[回复 说话人：正文]`（过期/撤回/查不到退回 `[回复]`）；未知段留类型名，段参数（URL / file key / rkey）不外泄 |
| `conversation/observe.rs` | **图片感知**：普通图片只留 `[图片N]` 占位，图片源随当前轮消息直传对话主模型；表情包沿用缓存描述；长期/工作记忆文字描述后台异步沉淀 |
| `conversation/image_context.rs` | **最近图片台账**：内存按会话记图片源；有人指代「这张图 / 我发的那张图」时补绑定行并重新附上原图 |
| `conversation/attention.rs` | 注意力机制 |
| `conversation/budget.rs` | 历史上下文的估算 token 预算，从最旧处裁掉 |
| `conversation/quote.rs` | 群聊自动引用兜底：AI 没指定引用时按隔条数判断；AI 可通过 `say` 的 `reply_to` 主动引用本轮任意消息号 |
| `voice/asides.rs` | 关闭动作描述时删掉括号动作旁白 |
| `vision/downscale.rs` | 内联图片按 `vision.detail` 缩放，GIF 取首帧 |
| `conversation/drift.rs` | **注意力漂移**：发散—回钩—短反应三层档位 |
| `voice/mod.rs` | **语音合一**：单次 LLM 调用同时完成感知、决策（说话/沉默/表情包）和表达；把当前轮与指代命中的图片源交给工具循环，并把校验后的滚动对话摘要随本轮内容发送；消息带消息号，AI 用 `say` 工具选引用目标后按第一条气泡构造引用段 |
| `ai/tool_loop.rs` | 多轮工具循环：当前轮图片以多模态内容分段附在 user 消息；纯文本响应即发言，空响应即沉默；`finish_reason=length` 或参数非完整 JSON 对象的工具调用拒绝执行并回传纠正提示 |

#### 突发聚合（`state::BatchBuffer` + `conversation/batch.rs`）

聚合的粒度是**对话流**（同一个群 / 同一个人的私聊），不是 (群, 用户)：

| 机制 | 说明 |
|------|------|
| 场景分档 | 按对话流分四档（`state/debounce.rs`）：私聊、群聊被点名、群聊续聊（她在 `reply_follow_up_secs` 内回过这个群）、群聊旁观，各取自己的静默窗口与硬上限 |
| 群聊旁观 | 默认静默 `batch_timeout_ms` 3500ms / 硬上限 `batch_max_wait_ms` 15000ms |
| 私聊 | 默认静默 `private_batch_timeout_ms` 1500ms / 硬上限 `private_batch_max_wait_ms` 8000ms |
| 被点名 | 默认 `called_batch_timeout_ms` 0 / `called_batch_max_wait_ms` 0，即 @ 她或叫她名字立刻交出去 |
| 群聊续聊 | 默认静默 `active_batch_timeout_ms` 2500ms / 硬上限 `active_batch_max_wait_ms` 12000ms |
| 时间序 | 批内按真实到达时刻（毫秒）排序后再递给她 |

为什么：早先批次按 (群, 用户) 各自 `batch_timeout_ms` 到期，同一个人隔 3 秒说的三句话
会被切成三个轮次、各回一句——"一句一句地回"就是这么来的。现在一段话凑成一批、
一次调用，`voice.prompt` 明确要求她在**一次决策**里挑要接哪几条。

### 7. 对话结束检测 (`conversation_end/`)

- **两阶段检测**：
  1. 关键词预筛选（快速，无 AI 调用）
  2. Tool 判断（AI 调用，综合上下文）
- 告别词检测 + 简短确认词检测

---

### 8. 计划系统 (`schedule/`)

| 模块 | 功能 |
|------|------|
| `plan.rs` | 日计划生成与管理 |
| `planner.rs` | 周计划/月计划、目标管理 |
| `config.rs` | 计划配置 |
| `context.rs` | 计划上下文、安静时间判断 |

### 9. 定时任务 (`cron/`)

- 解析 AI 回复中的定时任务请求
- 格式：`{"cron":{"title":"...", "exp":"秒 分 时 日 月 星期 年", "content":"..."}}|cron|回复内容`
- 通过 Bus 注册到任务系统

---

### 10. 表达学习系统 (`learner/`)

| 模块 | 功能 |
|------|------|
| `store.rs` | 表达习惯 / 黑话梗存储 (ExpressionHabit, JargonEntry)；提供原子读改写，按来源群归并不覆盖别的群 |
| `extract.rs` | 从对话中提取表达习惯与黑话/梗（含含义推断）：群素材在内存按群累计（最多 80 条），凑够 5 条且距上次尝试 30 秒才调用一次模型，失败保留素材待重试；表达/黑话按来源群归并，忽略归属不明、自身与纯表情消息 |
| `mod.rs` | **读取侧**：按群读取眼前命中的梗与常用说话路子递回 prompt |

---

### 11. 表情包系统 (`sticker/`)

| 模块 | 功能 |
|------|------|
| `store.rs` | 表情包条目存储 (StickerEntry) |
| `manager.rs` | 注册、选择、发送、维护、淘汰 |
| `mod.rs` | VLM 视觉模型选择、发送接口 |

---

### 12. 管理后台 (`admin/`)

| 模块 | 功能 |
|------|------|
| `ui.rs` | Web 管理界面（Vue 前端嵌入） |
| `handlers.rs` | API 端点：config、memory、anti-injection 等 |
| `log_api.rs` | 运行日志读取：滚动文件尾部解析、文件名白名单，供 WebUI 检索与问题定位；保留策略见 `log_files.rs` |
| `backup.rs` | 数据备份 |
| `data_wipe_api.rs` | 全量清理接口：登记/查看/取消清理安排，实际搬移在下次启动早期执行 |
| `mod.rs` | HTTP 服务器（tiny_http） |

---

### 13. 安全与加密 (`crypto/`)

- ECC 密钥对生成/加载 (P-256)
- 消息签名/验签
- 公钥 hex 导出

---

### 14. 辅助系统

| 系统 | 模块 | 功能 |
|------|------|------|
| 黑名单/白名单 | `blocklist/` | 用户封禁管理 |
| 配额系统 | `quota/` | 用户配额、分段消息、兴趣追踪 |
| Token 追踪 | `tracking.rs` | API 调用记录、Token 用量统计 |
| 回复效果追踪 | `reply_effect/` | ASI 评分、LLM Judge、观察窗口 |
| 活动生命周期 | `activity/` | 行为开合的活动状态、真实素材、注意力占用与到期收尾；看直播时按 `world.watch_glance_secs` 把此刻现场记成「看一眼」感官 |
| 真实世界输入 | `world/` | B 站直播状态与弹幕巡视、房间历史（含本场封面）；外部文本过防注入检查后才进入提示词；巡视落地时触发看直播的「看一眼」；`share_live_card` 打开时在真实下播→开播按真实标题/封面/UP 主生成 QQ 分享卡片，经 CQ 路径发到 `announce_group` 并等待发送回执；首次观察或重启已开播不伪造开播/场次，错过的下播不计停机时长，作息按跨午夜环形时间聚合 |
| 个人任务 | `personal_tasks/` | 从对话提取承诺、到期复核；相关承诺随对话回灌提示词，WebUI「心灵 → 承诺」可查看 |
| 提醒 | `reminder/` | 用户委托的到点提醒：`提醒我:` 命令 + 模型工具 `set_reminder`（把人话理解成绝对时刻，换算成七段 cron 落库）；状态库持久化，独立 30s 节拍投递并补发停运期间错过的提醒；频率防护（提前量/间隔/名额/日上限/字数/滤壳）在落库前拦截；管理面为管理员命令 `提醒列表`、`删除提醒` 与 WebUI「管理 → 提醒」（服务端分页） |
| NapCat 通知 | `notice.rs` | 订阅 `luo9_notice`，主循环只做非阻塞转交，解析/落盘/回戳都在独立线程。事件模型：戳一戳（写感官并按 `notice.poke_back_cooldown_secs` 回戳）、撤回、进退群、禁言/解禁、她自己被移出群；`notice.ambient_events` 可关掉"群里的动静"，关于她自己的事不受影响 |
| 撤回摘除与引用解析 | `recall.rs` | 最近消息台账：消息进批次时登记 `(会话, 消息号) → 工作记忆行 + 说话人 + 感知文本`（半小时、最多 4096 条）；撤回发生时删掉台账项与工作记忆那一行，并请主循环把批次里那一行也摘掉——她仍感觉得到"有人撤回了消息"，但那句话不再是话头，引用也只退回 `[回复]`；同一台账按会话隔离，供引用回复取回被引用的说话人与原文 |
| 群禁言静默 | `mute.rs` | 记下她在哪些群被禁言（带截止时刻或等解禁）；`notice` 写入、群批次决策前读取，禁言期间仍听群里的历史与感官，但不调用模型、不尝试发言；状态落 `mute.json` 重启不丢 |
| 好友申请与群邀请 | `request.rs` | 订阅 `luo9_request`：加好友 / 邀请她进群 / 进群申请写进感官；附言剥 CQ、按字符截断并过滤壳；待处理台账落 `requests.json`，WebUI「系统 → 申请」由管理员同意/拒绝，再调 `set_friend_add_request` / `set_group_add_request` |
| 人物档案 | `person_info/` | 用户关系、记忆点、群昵称；只在明确自述称呼（我叫…/我的名字…/叫我…）时做一次模型核对，称呼须在原话有证据、干净且限长 16 字后才写入 `person_name` |
| 视觉处理 | `vision/` | 图片 CQ 码解析、URL 提取、对话主模型图片源准备与兼容视觉 API 输入 |
| Emoji 处理 | `emoji/` | Unicode emoji 过滤、纯 emoji 检测 |
| 消息发送 | `sender/` | 系统消息按 `|^|` 与换行分段（拆成多条气泡时收起句尾续接标点，超量合并时保留内部逗号）；AI 回复保留模型的自然短气泡，单个气泡超过 `style.max_reply_chars` 时才按标点断句且每条不超上限、最多 4 条（`sender/segments.rs`）；提醒投递走系统分段不受影响；打字延迟、安全检查；回复去重与最近表情包台账是进程级共享，私聊独立线程同样生效；引用回复统一在第一条气泡前拼 `[CQ:reply,id=<消息号>]`（群聊/私聊通用，支持负数消息号） |
| Prompt 管理 | `prompt/` | 外部化 AI prompt，占位符替换，热重载 |
| AI 调用 | `ai/` | Provider、Tools、Types |
| 配置系统 | `config/` | 配置加载/保存、结构体定义、热重载 |
| 状态管理 | `state/` | 共享状态、本地状态 |
| 归档系统 | `archive/` | 工作记忆和长期记忆归档 |
| 日志保留 | `log_files.rs` | 按 `log.retention_days` 清理过期滚动日志，与读路径共用文件名白名单 |
| 数据全量清理 | `data_wipe.rs` | 启动前把旧数据移入 `old/<日期>_全量清理/` 归档，保留 `config.yaml`、`prompts/` 与可选表情包 |
| 工具函数 | `util/` | 时间、文本、JSON 工具 |

---

## 架构特点

1. **语音合一**：群聊/私聊共用一条语音管线，同一个"她"在一次调用里决定说话、沉默或发表情包；沉默是合法输出
2. **状态即体验**：情绪、电量、节律、注意力以第一人称体验句注入 prompt，不以系统指令注入；被通知的状态只能被表演，被体验的状态自然流露
3. **社会即感知**：话题线程、注意力、关系、等待、被忽略感——世界模型只递"势"的感官与低分门控，说不说永远由她自己决定（v3 第四命题）
4. **非阻塞主循环**：1ms tick，所有耗时操作在后台线程执行；social observe 纯内存，零磁盘 IO
5. **AI 驱动决策**：危机检测、情绪分析等均使用 AI 判断
6. **多层安全防御**：防注入系统采用 5 层架构，贝叶斯评分 + Shadow Sandbox

---

## 文件统计

- Rust 源文件：215（`src/**/*.rs` 的口径，含 `src/config/structs/` 与 `src/db/` 的 `state_json.rs`、`emotion.rs`、`quota.rs`、`shadow.rs`、`audit.rs`、`snapshot.rs`，以及 `src/util/jsonl.rs`、`src/util/ingest.rs`、`src/recall.rs`、`src/mute.rs`、`src/anti_injection/scan.rs`、`src/notice/tests.rs`、`src/request/tests.rs`、`src/schedule/store/tests.rs`、`src/conversation/perception/tests.rs`、`src/vision/tests.rs`、`src/world/share.rs`、`src/prompt/manager/tests.rs`、`src/prompt/manager/merge_tests.rs`、`src/voice/tests.rs`、`src/speech/tests.rs`、`src/conversation/handler/tests.rs`、`src/config/structs/tests.rs`、`src/admin/query.rs`、`src/voice/guard.rs`、`src/state/debounce.rs` 与 `src/anti_injection/patterns/tables/` 的三个表文件）
- 配置结构体字段：200+
- 数据持久化文件：JSON 格式，存储在 `data_dir()`