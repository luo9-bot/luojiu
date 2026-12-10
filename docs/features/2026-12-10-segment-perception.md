# 每条消息的形状：语音、文件、转发、卡片与"这是回复"她都读得懂

- 日期：2026-12-10
- 方向：整合 `D:\luo9\luo9_bot` 远端分支 `feat/napcat-full-coverage-20261010`
- 状态：已实现（验收见文末）

## 1. 方向核对：分支里有什么，插件这一侧缺什么

**分支存在，也确实实现了东西。** `git ls-remote` 与本地 ref 都指向 `26ad580`（2026-10-10），
`git diff main...feat/napcat-full-coverage-20261010` 的内容是：

| 改动 | 位置 | 作用 |
|---|---|---|
| `Message.raw_message` / `message_segments: Vec<Value>` / `raw_event` | `src/message/napcat.rs` | 宿主不再只留 `raw_message`，结构化消息段与未知事件字段原样保留 |
| `Notice.raw_event` / `Request.raw_event` / `MetaEvent.raw_event` | `src/notice/napcat.rs` 等 | 通知、请求、元事件的扩展字段不丢 |
| `docs/napcat-message-coverage.md` + 两个单测 | — | P0~P3 覆盖分层：常见段、混合段、扩展段、未来段 |

它是**宿主（luo9_bot）侧**的"不丢协议数据"承诺，不是本插件。而本插件这一侧的消费覆盖仍是空的：

- `src/lib.rs:437-461` 把 `msg.message`（CQ 字符串）交给对话层，**结构化段没被消费**；
- `src/conversation/perception.rs` 只认识 `[CQ:image,…]`，其余 CQ 段"连同参数一起丢掉"；
- 结果：一条纯语音消息归一成空串，`compose_perception` 兜底写成 `[图片]`（`conversation/observe.rs:52-56`）——
  她的工作记忆、留档、社会世界模型里，**语音被记成了图片**；文件、合并转发、卡片、引用回复则完全不存在。

宿主 `rust` 线已经把结构化段作为 `segments: Vec<luo9_sdk::segment::Segment>` 发布
（`luo9_bot/src/plugin/sender.rs:150`、`src/message/napcat.rs:74`），插件依赖的
`luo9_sdk 0.8.0-beta.4` 也有 `MessagePayload.segments` 与 `segment::from_cq`。
即：**数据源已经就位，缺的是消费侧把每一种段都变成她读得懂的话。**

同一方向上 2026-12-09 那轮做的是 `luo9_notice`（戳一戳）——那是**通知面**；
本轮取**消息面**更小的未覆盖点。

## 2. 三个候选切片

### 候选 A（选中）段类型全覆盖的感知转写

- **用户可见行为**：群里有人发语音 / 视频 / 文件 / 合并转发 / 分享卡片 / 引用回复时，
  她读到的是 `[语音]`、`[视频]`、`[文件「周报.pdf」]`、`[聊天记录]`、`[卡片]`、`[回复]`，
  不再是"什么都没有"或"一张图片"。NapCat 将来新增的段类型至少留下 `[类型名]`。
- **涉及文件**：`src/conversation/perception.rs`（重写 CQ 处理为按段转写）、
  `src/conversation/observe.rs`（私聊也走同一条归一）、`src/conversation/mod.rs`（工作记忆/留档/社会模型改用简述）、
  `src/conversation/handler.rs`（删掉已归一的重复裁剪）、`src/mind/social/observe.rs`（占位符不算话题内容）、
  README、SYSTEM_OVERVIEW、`docs/modules/conversation.md`。
- **配置项变化**：无。占位符词表与文件名上限做成模块内常量（没有真实分布标定前不进 config），
  因此 `config.example.yaml`、`src/config/structs.rs`、`ConfigView.vue` 不动。
- **预计改动量**：约 330 行（模块 ~200 含测试 / 接线 ~50 / 文档 ~80）。
- **风险**：低。纯本地字符串处理，无 LLM、无 IO、无锁；`[图片]` 这个占位符保持不变，
  `working_memory::update_image_content` 的"用描述替换 [图片]"契约不受影响。

### 候选 B（本次不做）直接消费宿主发来的 `msg.segments`

- **用户可见行为**：同上，但段来源是宿主的权威结构化数组，而不是再解析一遍 CQ 字符串。
- **为什么先不做**：要改 `handle_group_msg` / `handle_private_msg` 的签名与批次条目结构
  （命令、防注入、表情包注册、视觉取图都还在用原字符串），一轮改不完；
  而且旧宿主不带 `segments` 时文本会整条消失——那就必须写"有就用、没有就退回"的兼容层，
  正是本轮明令禁止的打补丁写法。CQ 字符串是宿主**两条线都在发送**的最小公倍数，
  先把它逐段转写，数据面与 B 等价。

### 候选 C（本次不做）把"回复的是哪条"内容取回来

- **用户可见行为**：她被引用回复时，能读到对方回的是哪句话。
- **为什么先不做**：`[CQ:reply,id=…]` 只有消息 id，插件入口目前**连 message_id 都没接收**
  （`lib.rs` 只传 `msg.message`），要还原内容得串起 `message_id → 最近消息环形表 → 批次条目`，
  或者调 NapCat 的 `get_msg`（后台线程 + 失败处理）。这是下一条切片，本轮只把"这是回复"这个事实读出来。

## 3. 选中切片的设计

### 目标

一条 QQ 消息里**每一种消息段**都变成她读得懂的一句话；参数（URL、file key、rkey）一律不进感知。

### 转写表（`conversation/perception.rs`）

| 段类型 | 她读到的 |
|---|---|
| `text` | 正文（解码 HTML 实体、还原 markdown 提及） |
| `at` | `@名字`；`qq=all` → `@全体成员`；查不到名字 → `@QQ号（你不认识这个人）` |
| `image` | `[图片]`（**保持不变**：视觉描述在 `observe.rs` 之后补进来并回写工作记忆） |
| `record` | `[语音]` |
| `video` | `[视频]` |
| `file` | `[文件「周报.pdf」]`；文件名不可读（哈希/路径）时退成 `[文件]` |
| `forward` | `[聊天记录]` |
| `json` / `xml` | `[卡片]` |
| `face` / `mface` | `[表情]` |
| `reply` | `[回复]` |
| `dice` / `rps` / `poke` | `[骰子]` / `[猜拳]` / `[戳一戳]` |
| `markdown` | 取出 `content` 正文再按段转写（正文里的图片等仍然成立） |
| 其它 | `[类型名]`——未知段不整块消失（分支 P3 的消费侧对应物） |

### 归一顺序

1. 先把 `[CQ:markdown,content=…]` 换回正文（content 可含逗号，不能按参数切）；
2. 用 `luo9_sdk::segment::from_cq` 切成结构化段；
3. 逐段转写（文本段解码实体 + 还原 markdown 提及）；
4. 清 markdown 装饰、压空白、按 220 字符截断。

### 两条出口

- `normalize(raw, lookup)`：进 prompt 的那份，@ 用人名，认不出的人明说"你不认识这个人"（原有语义不变）。
- `brief(raw)`：工作记忆 / 留档 / 社会世界模型 / 回复效果观察用的那份。**不查人名档案**
  （这些调用点在主循环里，不能做磁盘查询），@ 只留 `@QQ号`。
- `without_placeholders(text)`：给社会世界模型的"这条消息有没有可聊内容"判定用，
  `[语音]` 之类按噪声处理，不进话题线程。

### 边界

- 主循环只多了一次纯 CPU 的字符串转写（无 IO、无锁、无 LLM），1ms tick 不受影响。
- 不落任何链接/密钥：转写只保留"是什么"，文件名截断到 24 字符并去掉控制字符。
- 私聊补上归一：此前 `perceive_private_message` 直接把 `strip_image_cq` 的结果送去组装，
  markdown 与 `[CQ:at]` 原样进 prompt；现在群聊与私聊读同一份转写。

## 4. 验收标准

- `cargo check` 通过。
- `cargo test --lib conversation` 全绿，其中新增：
  - 纯语音 / 视频不再消失，也不被写成 `[图片]`；
  - 文件名展示、不可读文件名退化；
  - 引用回复留 `[回复]`；
  - 未知段类型留 `[类型名]`；
  - 段参数里的 `rkey` / `url` 不出现在结果里；
  - `brief` 不出现"你不认识这个人"，@ 留号码。
- 不回归：`[图片]` 仍是唯一图片占位，`update_image_content` 的替换契约不变。

## 5. 剩余部分（本轮刻意没做）

1. **候选 B**：直接读 `msg.segments`（要动入口签名与批次结构，且需要旧宿主兜底策略）。
2. **候选 C**：引用回复的**内容**还原（message_id 管线 / `get_msg`）。
3. 语音转写（STT）与视频抽帧：本轮只到"她确知这是语音/视频"。
4. `mface` 的表情包名字、`json` 卡片标题：需要解析段内嵌套 JSON，留到有真实样本时再做。
5. 宿主分支里的 `raw_event`（未知通知/请求字段）在插件侧没有入口，需要先在 SDK 暴露。
