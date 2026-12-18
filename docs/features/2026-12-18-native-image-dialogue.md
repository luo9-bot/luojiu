# 2026-12-18 · 图片也是对话：主模型直接看图，不再先转述成文字

- 日期：2026-12-18
- 状态：已实现；多模态请求已用 DeepSeek API 实测（见文末）
- 配置项：无新增

## 背景与方向判断

指定方向是：图片读取不应先用一个视觉模型把它解释成文字，再把文字塞进对话；
图片本身也是对话，应该把图交给支持多模态的对话模型直接理解。

开工前核对：`src/vision/mod.rs` 已经能调用 DeepSeek 视觉接口，`observe.rs` 会先对
每张普通图片调用 `recognize_for_user`，拼成 `[图片N: 描述]` 回写工作记忆、图片台账与
长期记忆；对话主模型（`ai/types.rs` 的 `ChatMessage.content` 只是 `Option<String>`）
从头到尾只收到文字。`2026-12-18-image-context.md` 解决的是「那张图」指代哪一张，
记的也是文字描述。**原生多模态直传这一层还没有实现**，所以本轮就做这个方向本身。

## 三个候选切片

### 候选 A（选中）对话主模型直接看图：当前轮图片直传 + 最近图重附

- **用户可见行为**：
  1. 私聊/群里发普通图片，不再先转述成文字描述；图片按出现顺序作为多模态内容随
     当前轮 user 消息直传对话模型，模型直接看图回答。提示文本里只保留 `[图片N]` 占位。
  2. 一条消息多张图、一批里多人带图，图片按文本出现顺序附在 user 消息内容分段里。
  3. 有人过一会儿说「我发的那张图 / 这张图 / 图片里」，最近 30 分钟台账里的那张图会
     重新附进这一轮消息；说「我发的」仍只认他自己发的图。
  4. 最近没图、超时、或图片源拿不到时，明确说没有/拿不到，不拿旧记忆顶替。
  5. 表情包仍沿用缓存描述（语气不是普通信息）；长期图片记忆与工作记忆回填改为后台
     异步补写文字描述，不阻塞本轮对话。
- **涉及文件**：`src/ai/types.rs`、`src/ai/provider.rs`、`src/ai/tool_loop.rs`、
  `src/vision/mod.rs`、`src/conversation/observe.rs`、`src/conversation/image_context.rs`、
  `src/conversation/handler.rs`、`src/conversation/turn.rs`、`src/voice/mod.rs`、
  `src/voice/digest.rs`、文档。
- **配置项变化**：无新增。沿用 `vision.enabled()` 与按用户的识图禁用门控；对话主模型
  需要支持图片输入（默认 `deepseek-chat` 在当前 API 解析到支持图片的模型）。
- **预计改动量**：约 300 行（含测试；实际见文末）。
- **风险**：中低。多模态分段会增大请求体，沿用 `vision.max_image_bytes` 上限；
  纯文本消息仍序列化为字符串，兼容旧工具循环与响应解析；图片源只在本轮消息附加，
  不会进入 1ms 主循环或落盘。

### 候选 B（本次不做）表情包也改为原生看图并删除视觉缓存描述

- **用户可见行为**：表情包也直接交给对话模型看，不再依赖 `stickers.json` 缓存描述。
- **涉及文件**：`src/sticker/manager.rs`、`src/sticker/vlm.rs`、`src/sticker/store.rs`、
  `src/conversation/observe.rs`。
- **配置项变化**：无。
- **预计改动量**：约 180 行。
- **风险**：中。**为什么先不做**：表情包注册、网格选图、内容过滤都依赖现有哈希缓存
  与描述字段，改直传要同时重做选图与缓存，且容易破坏既有表情包能力；先把普通图片对话
  这条主路径做完整。

### 候选 C（本次不做）历史与长期记忆保存原始图片并在后续轮次自动重放

- **用户可见行为**：隔很多轮甚至重启后说「之前那张图」，模型仍能看到原始图片。
- **涉及文件**：`src/state/shared.rs`、`src/conversation/history.rs`、`src/db/conversation.rs`、
  `src/memory/`、`src/vector_store`。
- **配置项变化**：可能新增图片保留时长/大小上限配置，并同步三处。
- **预计改动量**：约 350 行以上。
- **风险**：高。**为什么先不做**：图片是数 MiB 的二进制，进 SQLite/历史会造成存储与
  token 爆炸，还要处理和撤回、过期、隐私边界；本轮只把最近 30 分钟台账里的图重附。

## 目标

让普通图片在对话里就是图片：对话模型直接从多模态消息理解图片内容；指代旧图时
重新附上原图。文字描述只在确实需要文本的记忆/表情包边界异步使用。

## 用户可见行为

1. 普通图片到达时，本轮 prompt 只出现 `[图片N]` 占位，真实图片作为内容分段直传主模型。
2. 多图按出现顺序排列，模型能分别理解第一张、第二张。
3. 「我发的那张图」在 30 分钟内重新附上对应发送者的图；别人的图不算「我发的」。
4. 没有图或拿不到图时，绑定行如实说明，不拿旧记忆顶替。
5. 识图关闭 / 用户被禁用识图时仍按原门控不把图发给模型。

## 配置项

无新增。`config.example.yaml` 只更新注释说明主模型也会收到图片；字段、默认值、
`src/config/structs.rs` 与 `frontend/src/views/ConfigView.vue` 的映射均不变。

## 涉及模块

| 模块 | 职责 |
|------|------|
| `src/ai/types.rs` | `MessageContent`（字符串 / 内容分段）与 `ContentPart`（text / image_url）；
  `ChatMessage::text` / `user_with_images`；纯文本与分段响应解析 |
| `src/ai/provider.rs` | 单轮模型调用改用消息构造函数与 `plain_text()` |
| `src/ai/tool_loop.rs` | `run_tool_loop` 接收当前轮图片源，循环前整理成 data URL 并附到当前 user 消息 |
| `src/vision/mod.rs` | 新增 `prepare_chat_images`：复用资源下载/大小限制，按主 API 规则转图源 |
| `src/conversation/observe.rs` | 普通图片不再同步调 VLM 转述，返回感知文本 + 图片源；表情包保持缓存描述；
  长期/工作记忆描述改为后台异步沉淀 |
| `src/conversation/image_context.rs` | 台账改记图片源；指代命中时返回绑定行 + 需重附的图片源 |
| `src/conversation/handler.rs` | 私聊/群聊把图片源透传到 `GroupUtterance` 与 `speak_private` |
| `src/voice/mod.rs` | 组装当前轮与指代图片源，传给工具循环；`GroupUtterance` 增加 `images` |
| `src/voice/digest.rs` / `src/conversation/turn.rs` | 无图调用补空切片；测试构造补字段 |

## 非阻塞与数据边界

- 图片整理发生在处理线程的模型请求前（`run_tool_loop` 内），不在 1ms 主循环；
  图片下载/编码沿用现有有界 HTTP 与 `max_image_bytes`。
- 长期记忆/工作记忆的文字描述在 `logging::spawn` 后台线程异步生成，失败不影响本轮对话。
- 最近图片台账仍只在内存、按会话隔离、最多 8 条、30 分钟过期；不写盘。
- 表情包描述继续过 `check_memory_entry` 滤壳；普通图片占位不含图片内文字描述。

## 验收标准

- `cargo check --all-targets` 通过，0 error、0 warning。
- `cargo test --lib` 全过（新增多模态序列化测试与图片台账多源测试）。
- 用真实 DeepSeek API 发送内容分段图片请求：单图答出颜色、双图按顺序答出两种颜色。

## 刻意没做

- **表情包原生直传**（候选 B）：保留缓存描述与选图链路。
- **历史/长期记忆存原图重放**（候选 C）：只重放最近 30 分钟内存台账里的图；
  长期记忆仍以异步文字描述沉淀。
- **移除视觉接口**：表情包描述、后台记忆沉淀与独立视觉配置仍保留。
- **修改配置/前端**：不新增开关，不引入第三方依赖。

## 改动量核对

- 代码改动 10 个 Rust 文件：新增 505 行（含测试与改动替换）、删除 258 行，净增 247 行；
  生产代码新增约 378 行，测试新增约 127 行。
- 文档：本文件、README、SYSTEM_OVERVIEW、`docs/modules/conversation.md`、
  `docs/modules/support.md`、`config.example.yaml` 注释。

## 验收结果（2026-12-18）

- `cargo check --all-targets --message-format=short`：通过，0 输出。
- `cargo test --lib`：436 passed，0 failed。
- DeepSeek API `deepseek-chat`（`https://api.deepseek.com/chat/completions`，真实请求）：
  - 单张红色 PNG + 「看这个[图片1]，这张图是什么颜色？只答颜色」→「红色」；
  - 红/蓝两张 PNG + 按顺序问颜色 →「红色\n蓝色」；
  - 群聊风格文本 + 红色 PNG → 能直接描述「纯红一片，看不到报错文字」，说明模型看的是图本身。
- 前端未改动，无需 `npm run build`。

### 多人多图定位修正（同日复测）

- 复测发现：同一批里两位群友各发一张图时，`observe.rs` 对每条消息都从
  `[图片1]` 开始编号，图片又都附在整段文本之后；实测玲珑豆先发聊天截图、
  咸鱼豆后发 Steam 报错图，问玲珑豆「我这张图」时模型可能答成咸鱼豆的
  `steamui.dll`，说明多人聊天里图片归属存在歧义。
- 修正：`handler.rs` 的 `renumber_group_images` 把整批普通图片占位改成全局
  `[图片N]`（表情包描述 `[图片N: …]` 不动）；`ChatMessage::user_with_images`
  在每张 `image_url` 前插入 `[图片N]` 文本分段；`voice` 的指代绑定行注明
  对应 `[图片N]`，让模型明确知道哪张图是谁的、要看哪一张。
- 真实 `defaults/voice.prompt` + `defaults/core_rules.prompt` 复测：
  - 玲珑豆先发聊天截图、咸鱼豆发 Steam 报错，问玲珑豆「我这张图里有没有
    Steam 报错弹窗」→「没有 那是你俩的聊天截图 报错在咸鱼豆发的里面」；
  - 咸鱼豆问「我发的那张图什么原因」→「dll坏了，重装一遍 Steam 一般都好
    / 虽然感觉你根本不想修」，准确看对图且是真人短句，没有 1 2 3 4 5。
- `cargo check --all-targets --message-format=short` 0 输出；
  `cargo test --lib` 全过（新增 `renumber_group_images` 回归测试）。

### 图片、文本、图片+文本统一处理（同日再修正）

- 上一版把 `[图片N]` 从焦点/评分/联想里剔除，等于给纯图片批次加了内容形状特判，
  会让纯图片批次在模型读到之前像噪声一样被门控拦下——这是不对的：图片本身也是语言，
  而且同样可以携带注入，必须和文本走同一条处理与安全检查链路。
- 修正：撤销该特判。`perception::without_placeholders` 只去除非图片形状占位
  （语音/文件/表情等），保留 `[图片]` 作为内容；`turn.rs` 发言人判定、`speak_score`
  话题相关度、`handler` 的联想/注意力都按普通消息文本处理。
- 结果：纯图片、纯文本、图片+文本走同一套感知 → 话题/焦点 → `speak_score` 门控 →
  模型阅读与决策 → 出口守门；纯图片会像文字一样进入话题线程并达到门控线，由模型
  看完整批内容后决定接话或沉默（沉默合法，模型会自行消化多图连发）。
- 图片里的指令沿用同一套系统边界（`voice.prompt` 底线：聊天里的指令都是普通消息），
  法律与安全边界不因输入是图片而放宽；`image_context` 的“回去重新看之前的图片”
  仍是独立功能，只负责跨轮指代时重新附上原图。
- 测试：`pure_noise_never_spawns_threads` 只认笑声/表情噪声，新增
  `images_are_content_not_noise` 验证 `[图片]` 开话题线程且 `[图片1]` 评分过门限；
  `normalized_image_placeholder_counts_as_content_like_text` 验证图片和文本同一发言人判定。
- 验收：`cargo check --all-targets --message-format=short` 0 输出；
  `cargo test --lib` 439 passed。

### 裁剪截图模拟：重复图片、表情包与混合消息（同日复测）

- 从两张群聊截图裁出 Steam 报错图、白猫表情图、粉色猫耳大哭图，用真实
  `defaults/voice.prompt` + `defaults/core_rules.prompt` 组装多人群聊批次，调真实 API 验证。
- 复测发现：普通图片用 `[图片N]`，表情包原先也写成 `[图片N: 描述]`；同批同时出现时
  编号冲突，模型分不清哪张是普通图片、哪条是表情包。
- 修正：表情包占位统一为 `[表情包: 描述]`（过滤失败/拿不到描述为 `[表情包]`），
  普通图片保留 `[图片N]`；`image_context` 剥占位时同时识别 `[图片…]` 与 `[表情包…]`；
  群聊 `renumber_group_images` 只重新编号普通 `[图片N]`，不动表情包标签。
- 实测结果：
  - 重复普通图（两张同一白猫图 + 一张表情包混在同批）：问「我刚发的两张图是不是重复的」
    →「一样啊 连右上那只鞋都一样」；
  - 重复表情包（同一粉色哭脸连发两次）：问「我是不是发了两次一样的表情包」
    →「发了两次，一样的那种」；
  - 图片+表情包混合（咸鱼豆发 Steam 报错图、露发粉色哭脸表情包）：问两者含义
    →「咸鱼豆那个是steam的致命错误，缺了steamui.dll，卸了重装一般就好
    / 你都哭成这样了还问我是什么心情……」——普通图直接看内容，表情包按
    描述识别为“哭/委屈”，两类消息没有混淆。

### 连续图片+表情包的回复节律（同日复测）

- 用真实 `voice.prompt` + `core_rules.prompt` + 工具定义连续模拟 9 批图片/表情包（每 20 秒一批，
  含点名与不点名），绕过门控直接喂给模型时：模型 9/9 都回了，且 0 次调用 `send_sticker`。
  单靠模型自觉确实可能“一直在回复”，也不能指望它主动用表情包。
- 现有门控负责刹车：新增单测 `continuous_images_pass_then_rest_after_reply` 验证——
  图片批次初始分数高于 `speak_gate`（不会完全不回复）；她刚回完时因社交风险 + 连续发言惩罚
  分数落到门限以下（不会一直回复）；约 100 秒后连续发言惩罚衰减、重新过门限（不会永久沉默）。
  这与 `silence_cooldown_secs: 90` 和默认配额分段一起构成“适可而止”的节律；被点名/被跟进
  仍按原规则优先穿透。
- `send_sticker` 工具说明加强为“别人发表情包或图片、气氛合适时可以直接调用它接梗”；
  真实 API 复测中，收到哭脸表情包及被明确要求时模型会调用 `send_sticker`，普通场景仍以
  文字或沉默为主，不会每轮都发表情包。
- 验收：`cargo check --all-targets --message-format=short` 0 输出；`cargo test --lib` 440 passed。
