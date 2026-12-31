# plugin_ai_chat

Luo9 bot AI 插件 - 仅供学习使用。

> **重要法律声明**
>
> 本项目采用 **[GPL v3](LICENSE)** 许可证。使用本软件前，请务必阅读 **[最终用户许可协议 (EULA)](EULA.md)**。
>
> 使用本软件即表示您同意 GPL v3 和 EULA 的全部条款。**不接受则不得使用本软件。**

## 快速开始

### 构建

需要 **Node.js / npm**：管理后台的前端产物会被编译进二进制。

```bash
cargo build --release
```

`build.rs` 会在 `frontend/dist/index.html` 缺失或比 `frontend/src` 旧时自动执行
`cd frontend && npm run build`，然后 `src/admin/ui.rs` 用 `include_str!` 把它嵌进
二进制。前端构建失败会**直接让 Rust 构建失败**（而不是沿用旧产物），这样"前端改
了但内嵌 UI 没更新"不可能静默发生。若你的环境跑不了 npm，就在别处构建一次，
把产物放到 `frontend/dist/index.html` 再编译。

前端依赖未安装时先执行一次：

```bash
cd frontend && npm ci
```

### 部署

将 `target/release/plugin_ai_chat.dll`（或 `.so`）放入 Luo9 Bot 插件目录。

### 配置

编辑 `data/plugin_ai_chat/config.yaml`：

```yaml
api_key: "sk-你的密钥"
base_url: "https://api.deepseek.com/v1"
model: "deepseek-chat"
self_qq: 123456789
admin_qq: 123456789
```

## 命令

### 对话控制

群聊中仅管理员可用，私聊中所有用户可用：

| 命令 | 说明 |
|------|------|
| `开!` / `开启对话` | 开启当前群/私聊对话 |
| `停!` / `关闭对话` | 关闭当前群/私聊对话 |
| `遗忘对话` | 查看并清除当前对话历史 |
| `重启对话` | 清除对话历史及所有记忆 |

### 管理员命令

需 `admin_qq` 匹配（设为 0 则所有人可用）：

| 命令 | 说明 |
|------|------|
| `查看群聊` / `查看用户` | 列出已开启的群聊/私聊 |
| `查看黑名单` | 列出所有黑名单用户 |
| `开启群聊:群号` / `关闭群聊:群号` | 远程控制群聊 |
| `开启用户:QQ号` / `关闭用户:QQ号` | 远程控制私聊 |
| `拉黑:QQ号` / `移除黑名单:QQ号` | 黑名单管理 |
| `防注入状态:QQ号` | 查看用户防注入状态 |
| `解封用户:QQ号` / `重置信誉:QQ号` | 封禁/信誉管理 |
| `提醒列表` / `删除提醒:<编号>` | 查看 / 删除任意会话的待发提醒 |

### 人格管理

群聊中仅管理员可用，私聊中所有用户可用：

| 命令 | 说明 |
|------|------|
| `人格模板` | 查看可用人格模板列表 |
| `切换人格:温柔体贴` | 切换到指定人格 |
| `调整特质:幽默 0.8` | 调整单项特质 (0.0~1.0) |
| `查看人格` | 查看当前人格详情 |
| `保存人格:备份` / `加载人格:备份` | 人格快照管理 |
| `人格列表` | 查看已保存的快照 |

### 主动对话

| 命令 | 说明 |
|------|------|
| `开启主动对话` / `关闭主动对话` | 控制主动消息推送 |
| `设置免打扰:23-7` | 设置免打扰时段 |

WebUI「配置 → 主动对话」里的 `private_users` 指定**允许她主动发起私聊**的 QQ 号（默认空 = 关闭）。
名单内、已开启私聊、未被拉黑且不在免打扰时段的用户，安静超过 `private_interval_secs`（默认 7200 秒）后，
她会得到一条指向该用户的想起，说不说仍由她自己决定；未在名单内的私聊用户不会收到主动消息。

### 通知：她感觉得到

NapCat 的通知主题 `luo9_notice` 是她的**感官来源**：群里和私聊里发生的事，会以机械事实
（`[QQ:10001|阿伟 21:03] 在群 123456 戳了你一下`）写进意识流，下一轮说话时这些感官
就在提示词里，她会自然接得上。

| 事情 | 写成什么 |
|------|----------|
| 有人戳她 | `在群 123456 戳了你一下`；她在听的会话里还会**戳回去**（群戳 / 好友戳） |
| 一条消息被撤回 | `撤回了自己的一条消息` / `撤回了 阿伟 的一条消息` |
| 有人进群 / 退群 | `进了群 123456`、`被 管理员 拉进了群 123456`、`退出了群 123456`、`被 管理员 移出了群 123456` |
| 有人被禁言 / 解禁 | `被 管理员 禁言 10 分钟`；她自己被禁言时写 `你被 管理员 禁言 10 分钟` |
| 她自己被移出群 | `你被 管理员 移出了群 123456` |

回戳由 `notice.poke_back`（默认开）控制，同一会话在 `notice.poke_back_cooldown_secs`
（默认 30 秒）内只回一次。撤回 / 进退群 / 禁言这类"群里的动静"由 `notice.ambient_events`
（默认开）控制——关掉只剩戳一戳；被禁言、被踢这种关于她自己的事不受这个开关影响。

不打扰的边界：会话没开启（`停!`）、对方在黑名单里、戳的不是她、她自己戳的——
都不进感官，也不回戳。

**撤回不只是感觉**：一条消息被撤回时，它的正文也会从她的上下文里消失——还没交出去的
批次里那一行被摘掉（同批里别人的话照旧），群工作记忆里那一行被删掉。所以她既知道
"有人撤回了消息"，也不会对着一句已经删除的发言回话，更不会几小时后又把它当成
话头引用。撤回台账按消息号记在她自己那一份里（`src/recall.rs`），保留半小时、
最多 4096 条；认不出来的撤回（消息号缺失、会话没开启）什么也不做。

**她读得懂引用回复**：有人用 QQ 的引用回复时，`perception.rs` 会按消息号去同一会话的
最近消息台账（`src/recall.rs`，与撤回共用，半小时、最多 4096 条）找被引用的那一句，
渲染成 `[回复 阿伟：今晚吃火锅吗]`：正文折叠空白、方括号换全角、最多展示 60 字。
查不到（过期、重启、已撤回、没有消息号，或引的是她发出但适配器没回显的旧消息）
就保留 `[回复]`，不编造；私聊、群聊与不同群的消息号互不串线。

**她也会自己决定引用哪条**：每条进来的消息后面标着 `（消息号：…）`，她能看到这些消息号。
需要引用回复某条消息时，她会调用 `say` 工具，把 `reply_to` 填成那条消息的消息号；
发送层只认这一轮真正出现过的消息号（可负数，0 或乱填会被拒绝并让她重选），引用段由发送层
在第一条气泡前单独拼成 `[CQ:reply,id=<消息号>]`，不混进 AI 生成的正文，避免模型自写 CQ 码。
群聊、私聊都支持；没有主动指定时，`conversation.quote_after_messages` 仍作为隔条自动引用的兜底（0 关闭兜底）。

**被禁言时话照听、力气不白费**：她在某个群被禁言期间，那个群里不再调用模型、
不再尝试发注定失败的回复；群里的话照样进入工作记忆、群历史和感官，解禁或禁言
到点后下一次开口接得上。状态落在 `data/plugin_ai_chat/mute.json`，重启不丢；
通知没带时长时等解禁通知。

### 申请：有人想靠近她

NapCat 的 `luo9_request` 主题接进同一条感官：有人加她、有人邀请她进群、有人想进她的群，
她会读到 `[QQ:10001|阿伟 21:03] 申请加你为好友，附言「你好」` 这样的机械事实。
附言先剥 CQ 码、折叠空白、按字符截断，再过一遍防注入滤壳——过不了就只留事实、不留引语。

系统**不替她同意**：待处理的申请落在 `data/plugin_ai_chat/requests.json`，WebUI
「系统 → 申请」按时间倒序列出，管理员点「同意 / 拒绝」后由 `set_friend_add_request` /
`set_group_add_request` 执行；NapCat 不可用时保持待处理并留日志，不会假装成功。

### 提醒

私聊中所有用户可用，群聊中仅管理员可用（`reminder.enabled: false` 可整体关闭）。

两种说法都行：

1. **直接说人话**（推荐）：「提醒我九点吃药」「明天早上记得提醒我拿伞」
   「每天早上八点叫我喝水」。她用 `set_reminder` 工具把话理解成绝对时刻，
   再由系统换算成七段 cron（秒 分 时 日 月 星期 年）落库；重复方式支持
   每天 / 每周 / 每月 / 每年，触发后自动排下一次。
2. **命令式**（不经过模型，语法确定）：

| 命令 | 说明 |
|------|------|
| `提醒我:+30m 喝水` | 相对时间（`m` 分钟 / `h` 小时 / `d` 天，最远一年） |
| `提醒我:21:30 吃药` | 今天该时刻；已过则算明天 |
| `提醒我:12-25 09:00 圣诞节` | 月-日（缺时刻默认 09:00）；今年已过则算明年 |
| `提醒我:2026-12-31 23:59 跨年` | 指定日期时刻 |
| `我的提醒` | 列出本会话未到点的提醒（重复的带「每天/每周…」） |
| `取消提醒` | 取消本会话全部未到点的提醒 |

到点后她发一条「提醒你一下：<内容>」。投递由独立的 30 秒节拍驱动；会话已关闭
（`停!`）时不打扰。

频率防护（「配置 → 提醒」可调）：至少提前 `min_lead_minutes`（默认 1 分钟），
同一会话两条提醒至少隔 `min_gap_minutes`（默认 10 分钟），每会话最多
`max_pending` 条未到点、每天最多 `daily_limit` 条；内容超过 `max_chars` 字
或过不了滤壳一律拒收——「每秒 / 每毫秒 / 每分钟提醒我」这类刷屏请求在这里被挡住。

管理：管理员命令 `提醒列表` / `删除提醒:<编号>`；WebUI「管理 → 提醒」分
待发 / 已发两栏，服务端分页（20/50/100 每页），可按内容或号码搜索，单条删除
或一键清空。

持久化：提醒写在状态库 `data/plugin_ai_chat/state.db`（SQLite/WAL），重启不丢。
投递由独立的 30 秒节拍驱动（不随 `proactive.check_interval` 变慢）；停运期间
错过的提醒在恢复后补发，迟到超过一小时的会在消息里注明原定时刻。

### 自然语言记忆管理

- "记住我喜欢喝咖啡" — 永久记忆
- "忘掉我刚才说的" — 清除近期记忆
- "忘掉xxx" — 模糊匹配删除
- "我不叫小明，我叫小红" — 自动修正

## 架构

### 整体数据流

```
消息到达（conversation::handle_group_msg / handle_private_msg）
  ├─ 黑名单 / 防注入检查
  ├─ 人物档案登记、工作记忆、表情包自动收集
  └─ 并入对话流批次（state::BatchBuffer）
       四档场景化防抖（私聊 / 被点名 / 群聊续聊 / 群聊旁观），默认 @ 或点名即到

批次到期（conversation::handler）
  ├─ 危机检测 → 强制回复
  ├─ 配额与冷却（quota）
  └─ 语音合一（voice::speak_group / voice::speak_private）
       一次调用里完成感知 → 决策（说话 / 沉默 / 表情包）→ 表达
       工具循环：query_memory、query_person_info、send_sticker、
                 say、finish、plan_next、catch_up、search_web
       沉默是合法输出（ai::error::SilenceCause 记账）

心灵（mind）
  ├─ stream：意识流入流（72h 消亡）
  ├─ wake：回神，只兑现她自己留下的想起
  ├─ diary：睡前整理沉淀日记
  └─ social：群里的势（话题线程 / 注意力 / PairBond / 等待 / 被忽略感），
             只做门控与感官注入，说不说仍由她在回神里决定

通知到达（luo9_notice → notice::handoff，独立线程）
  └─ 戳一戳（回戳有冷却）/ 撤回 / 进退群 / 禁言·解禁 / 她被踢出群 → 感官入流

申请到达（luo9_request → request::handoff，独立线程）
  └─ 加好友 / 邀请她进群 / 进群申请 → 附言滤壳后入流 + 落台账；管理员在 WebUI 决定

出口
  ├─ 输出安全检查、emoji 与分段（sender）
  ├─ 打字延迟发送
  └─ 回复效果记录（reply_effect）与人物事实回写
```

### 活动与真实世界输入

她通过 `do_activity` 工具开始或结束手上的事。活动会占用注意力，影响回复节奏；
到期或停止时会把实际经历写入感官。看直播只会绑定当前正在直播的关注房间。

在配置中填写 `world.live_rooms` 后，后台会按 `world.poll_interval_secs` 巡视直播状态、
在线人数与弹幕。弹幕、用户名和直播标题经过防注入检查后才会进入提示词；未观看的房间
只记录机械状态，不把弹幕内容交给她。

看直播期间，每过 `world.watch_glance_secs`（默认 600 秒，0 关闭；小于 60 按 60）会在
下一次巡视落地时往事件流写一条感官：`[看直播·主播 HH:MM] 看了 N 分钟：<标题>（<分区>）在线 M 人`，
若这段时间有新弹幕会再带上最近几条（`刚看到 ...`）。只有她正在看同一个房间时才会产生；
看一眼不会额外唤醒模型，也不改收尾时的 `回看` 记录。

打开 `world.share_live_card` 并填写 `world.announce_group` 后，巡视里真的从下播变成开播时，
会按这一刻房间的真实标题、封面、UP 主和房间号生成一张 QQ 分享卡片，经与普通消息一致的 CQ 路径发到通知群，
并等待宿主发送回执确认；每次开播重新取，不沿用上一场的旧标题/旧封面。进程起来时已经开播的房间只建立基线，
不会误报开播或补发；卡片提交失败、被拒绝或等待回执超时只记日志，不影响巡视。关掉开关或 `announce_group` 为 0 时不生成卡片。
世界模型只记录真实看到的下播→开播场次；停机期间错过的下播不把停机时间算进本场时长，
开播作息按跨午夜环形时间聚合。

```yaml
world:
  enabled: true
  poll_interval_secs: 60
  watch_glance_secs: 600
  announce_group: 0
  share_live_card: false
  live_rooms:
    - room_id: 123456
      name: "主播称呼"
```

### 语音转文字提供器

`speech` 配置用于 OpenAI 兼容的 `/audio/transcriptions` 服务，默认关闭，并限制音频大小与请求时长。
启用且填写 API 密钥后，收到的语音会经 NapCat 获取并进入有界后台队列；转写结果再进入原有消息过滤、记忆与回复流程。队列满或转写失败时会保留 `[语音]` 占位，不阻塞 1ms 主循环。

### 群聊 vs 私聊

| 特性 | 群聊 | 私聊 |
|------|------|------|
| 决策路径 | `voice::speak_group`（回神 + 工具循环，可沉默/发图/定计划） | `voice::speak_private`（同一条语音管线与工具集） |
| 批次 | 按对话流聚合，按场景窗口防抖，@ 或点名即到 | 同样按对话流聚合，私聊单独一档窗口 |
| 上下文 | 群历史、群里的势（`mind::social`）、群里谁在等 | 单人消息流（落盘，重启后恢复）与人物档案 |
| 主动消息 | 群级冷却 | 需用户回复 |

### 她怎么读一条带"非文字"的消息

`conversation/perception.rs` 把 CQ 码切回结构化消息段再逐段转写，而不是"能剥的都剥掉"：

| 消息里有什么 | 她读到什么 |
|---|---|
| 文本 | 正文（解码 HTML 实体，`@` 还原成人名） |
| 图片 | `[图片]`（视觉描述由 `observe.rs` 随后补进来并回写工作记忆） |
| 语音 / 视频 / 文件 | `[语音]` / `[视频]` / `[文件「周报.pdf」]` |
| 合并转发 / 卡片 | `[聊天记录]` / `[卡片]` |
| 引用回复 | `[回复 说话人：被引用的正文]`；查不到那一句时退回 `[回复]` |
| NapCat 将来新增的段 | `[类型名]`——至少知道那里有个东西 |

段里的 URL、file key、rkey 一律不进感知。群聊与私聊读同一份转写；工作记忆、留档与
社会世界模型拿到的是 `perception::brief` 的同款简述（`@` 与引用说话人只留号码，因为主循环里不查人名档案）；引用正文同样按会话解析并限长。

### 上下文与提示装配

提示在 `voice::build_system` 里按层拼装：框架 + 身份 + 边界 → 场景行（时间、在场者、
谁在等）→ 计划块 → 风格块 → 群历史 → 感官（意识流、人物档案、联想回忆、群里的势、
她自己刚才的说话形状）→ 本批消息。状态以第一人称体验句注入，不以系统指令注入
（见 `SYSTEM_OVERVIEW.md` §5）。

「你自己刚才的说话形状」是她对自己出口的观察：连着两轮以上用问句收尾、连着两轮以
「确实」「也是」这类附和开场，或连着两轮像在给客户写说明（列步骤、「建议你」「首先」、
编号列表）时，下一轮她会先拿到一行对应的提醒——提示词里「别总反问」是给所有时刻的规矩，
这一行只对此刻成立。不到阈值不出现，30 分钟没说话就作废，群聊按群、私聊按人分别计数
（`mind/voice_habits.rs`）。

她也会留意自己是不是总用同一句话起头。比如连续三轮都说「说实话……」，即使后面聊的事
不同，下一轮她也会注意到这个重复，可以省掉铺垫直接接话。只看首个文字气泡开头的固定短语
（如「说实话」「我觉得」「怎么说呢」），换个开头就重新计数，不强删口头禅。

默认人设文件（`prompts/default.txt`）以前写着「友好的 AI 助手」，现在改为「活生生的人」；
启动时只把仍是旧版内置原文的文件升级，用户改过的人设不动。`defaults/voice.prompt` 也补了
两条接话手感：被问「怎么办 / 为什么」时先给一句自己的判断或吐槽，最多给一个做法；可以只回
半句、只接情绪，不必把话答满。

「刚看过的图」也在这条线上：普通图片进群 / 私聊后记进最近的图片台账（内存、30 分钟、
最多 8 张）；有人在 30 分钟内说「这张图」「我发的那张图」「图片里」，她这一轮会多看到一行
「谁在多久前发过一张什么图」。说「我发的」只认这个人自己的图；没图就说没图，不从长期记忆里
另抓一张来顶替（`conversation/image_context.rs`）。

私聊的那份对话历史（模型真正拿到的 `(role, content)` 消息序列）另外在状态库
`conversation_turn` 里留一份：写入时按 `conversation.max_history × 2` 裁剪，
启动时把最近 72 小时装回内存。所以重启插件后她还接得上刚才的话；`遗忘对话` /
`重启对话` 会同时清掉内存与库里那份，遗忘仍然是真遗忘。

历史窗口裁掉的旧对话会在后台压缩成滚动摘要（最多 240 字，过记忆滤壳）；
群聊与私聊在下一轮把 `# 你和TA更早聊过的摘要` 随本轮内容一起递给她，摘要不合格
（空、超长或命中滤壳）就不写回，旧摘要保持原样（`state/shared.rs`、`voice/mod.rs`）。

表达与黑话学习按群累计素材：每组最多暂存 80 条，凑够 5 条且距上次尝试 30 秒才
调用一次模型；失败保留素材下次再试。表达与黑话按来源群归并，A 群学到的梗不会
变成 B 群的计数，别的群学过也不会阻止本群学习（`learner/`）。回复去重与
最近表情包台账改为进程级共享，私聊独立线程也记得刚说过什么、刚发过哪张图
（`runtime/reply_dedup.rs`）。

AI 回复保留她自己的短气泡：模型用 `|^|` 或换行分开的短句仍按多条发送，不会硬并成
一条长消息；单个气泡超过 `style.max_reply_chars`（默认 30）时才按标点自然断句，
使每条不超过上限，极长回复仍最多拆 4 条气泡；每条气泡收起句尾多余的逗号/顿号/分号
（`sender/segments.rs`）。系统命令与提醒投递保持原有逐行/分段发送，不受影响。
发言前二次判定会拦下把几个意思揉成一大段、单条超过字数上限或刻意堆语气词卖萌的草稿。

回话前的几处节制（均可在 WebUI 配置页调整）：

- **引用回复**：每条进来的消息都带消息号，她会用 `say` 工具的 `reply_to` 主动选择引用哪条；
  没有指定引用时，群里她回的那句话后面已经隔了 `conversation.quote_after_messages` 条别人的
  消息（默认 3，0 只关闭这个自动兜底），第一条气泡引用那句话。
- **历史预算**：随请求发送的历史按估算 token 裁到 `conversation.history_token_budget`
  （默认 3000），最新一条始终保留。
- **图片缩放**：内联发送的对话图片按 `vision.detail` 缩到最长边 512 / 1024 / 2048
  像素（`original` 不缩），GIF 只取首帧；以链接直传的图片不处理。
- **动作旁白**：`conversation.action_descriptions` 关闭时，发言出口删掉"（笑了笑）"
  这类短括号动作，补充说明与算式保留。
- **气泡与话量**：AI 回复保留模型的自然短气泡，不会硬并成一条长消息；单个气泡超过
  `style.max_reply_chars` 才按标点断句（最多 4 条）；提示词与二次判定要求短话分条、
  别把几个意思揉成一大段，也不为了显得像真人堆语气词或卖萌。
- **反驳度限制**：发言前二次判定用 JSON Output 给整条草稿和每一句打反驳度（0.0~1.0 浮点）与情绪强度；
  超过当前上限会强制重写，最近连续高反驳时上限从 0.65 收紧到 0.35，并在下一轮上下文提醒她别习惯性顶回去
  （`voice/review.rs`、`mind/rebuttal.rs`）。
- **快速模型**：`fast_model` 承担学习、摘要、记忆提取等后台小任务，留空沿用 `model`。
- **学习黑名单**：`learner.exclude_users` 里的号码不参与表达与黑话学习。

## 核心模块

| 模块 | 职责 |
|------|------|
| `conversation/` | 消息路由、批次聚合、对话流焦点、管理命令 |
| `voice/` | 语音合一：群聊/私聊/回神/睡前整理与工具循环 |
| `mind/` | 心灵：意识流、感官、回神、日记、人物档案、联想、社会世界模型 |
| `notice.rs` | NapCat 通知入口：主循环只转交，独立线程里把"发生在她身边的事"写成感官（戳一戳 / 撤回 / 进退群 / 禁言） |
| `request.rs` | 好友申请与群邀请：非阻塞转交、附言滤壳、台账落盘；管理员在 WebUI 决定后调 NapCat |
| `recall.rs` | 撤回摘除：撤回台账与待摘除队列，把被撤回的那句话从批次和群历史里一起摘掉（感觉照旧） |
| `mute.rs` | 群禁言状态：她在这个群说不出话时暂停模型调用与发言，仍把群里的话写进历史与感官 |
| `ai/` | Provider、工具循环、类型、出口守门与静默原因 |
| `memory/` | 长期记忆：SQLite + BM25 + 向量检索 + 知识图谱 |
| `person_info/` | 人物档案：QQ 身份、关系、记忆点 |
| `emoji/` | Unicode emoji 过滤与纯 emoji 判定 |
| `emotion/` | 情绪系统（10 种状态、时间衰减） |
| `crisis/` | 危机检测（关键词粗筛 + AI 看原话二次判定，后台线程执行；无频率限制） |
| `reply_effect/` | 回复效果追踪 + ASI 评分 + LLM Judge |
| `learner/` | 表达学习（情境→表达模式、黑话挖掘） |
| `sticker/` | 表情包系统（VLM 网格选择、自动收集、内容过滤） |
| `vision/` | DeepSeek 原生识图、兼容视觉 API 与对话主模型图片源内联 |
| `activity/` | 活动状态（训练/吃饭/睡觉等） |
| `personal_tasks/` | 个人任务：提取社交承诺、到期复核，并把与在场者相关的承诺回灌进对话提示词 |
| `conversation_end/` | 对话结束检测 |
| `schedule/` | 日/周/月计划自动生成与推送 |
| `cron/` | 解析她回复里的定时任务请求并注册（需 `plugin` feature） |
| `working_memory/` | 群聊临时消息流（时间戳 + 窗口管理） |
| `archive/` | 工作记忆与长期记忆归档 |
| `reminder/` | 提醒：自然语言时间解析、落库、按节拍投递与防刷屏 |
| `quota/` | 分时段回复配额 + 兴趣分 |
| `anti_injection/` | 防注入（多子模块、贝叶斯评分 + Shadow Sandbox） |
| `admin/` | REST API 管理后台 + 前端 UI（`log_api` 提供运行日志读取） |
| `extension/` | 扩展注册表与隔离进程运行时（Bus 协议） |
| `prompt/` | Prompt 模板管理、历史版本与热重载 |
| `runtime/` | 回复去重（`reply_dedup`） |
| `sender/` | 消息发送（分段、打字延迟、emoji 过滤） |
| `db/` | 唯一权威状态库（SQLite/WAL）与旧 JSON 迁移（`db/legacy.rs`） |
| `state/` | 主循环线程本地状态（批次、门禁）与共享状态 |
| `maintenance.rs` | 周期维护节拍（proactive / 记忆复盘 / 提醒投递），全部在后台线程 |
| `logging.rs` / `log_files.rs` | 插件自有日志管线与滚动日志文件（按保留期清理） |
| `config/` | 配置加载、保存与热重载 |
| `util/` | 时间、文本、JSON、HTTP、文件、同步工具 |
| `circadian.rs` / `social_battery.rs` / `tracking.rs` | 昼夜节律、社交电量、Token 用量 |

> 旧的 `planner/`、`replyer/`、`timing_gate/`、`personality/`、`self_memory/`、
> `mental_state/` 已退役，由 `voice/` + `mind/` 取代（见 `SYSTEM_OVERVIEW.md` §5.3）。

### 运行日志与问题定位

日志按天写入 `data/plugin_ai_chat/logs/ai_chat.log.YYYY-MM-DD`，每行是
`[时间] 级别 模块: 内容`；同一批事件同时经转发层交给宿主统一日志（控制台、宿主 WebUI 与宿主日志文件），
插件不再直接重复写 stdout。WebUI「系统 → 运行日志」直接读这些文件（只读末尾 512 KB，
最多列最近 14 个文件）：

- 按文件、级别、关键词（消息 + 模块路径）筛选，ERROR/WARN 着色；
- 顶部「问题来源」把 WARN/ERROR 按模块聚合计数，点一下即筛到该模块；
- 页面显示当前 `log.level`；`log.enabled: false` 时提示"不再写新日志"但仍可回看历史文件。
- 滚动文件按 `log.retention_days`（默认 14 天）保留：周期维护每天清理一次超过保留期没有写入的
  `ai_chat.log.*`，设为 0 则保留全部；页面顶部会显示当前保留天数。

排障不再需要登录服务器 `tail -f`：一条报错在页面上能同时看到时间、级别、模块和原文。

### 全量清理旧数据

WebUI「系统 → 数据清理」提供全量清理入口：把数据目录里除 `config.yaml`、`prompts/`
（人设与提示词模板）外的旧数据整体移入 `old/<YYYY-MM-DD_HHMMSS>_全量清理/` 归档，
不直接删除。表情包默认保留（`stickers.json`、`sticker/`、`ne_sticker/`），在页面取消勾选
「保留表情包」后表情包也会一并移入归档。归档内写有 `操作记录.json`，记录日期、操作、
选项与移动清单；需要回滚时可手工把归档内容移回数据目录。

清理通过待执行标记在插件**下次启动时**自动完成（在日志、配置与状态库打开前执行），
因此点击后需重启插件生效，当前运行中的内存状态也会随重启清零；页面会显示待执行状态，
重启前可以取消安排。

## 数据存储

统一使用 SQLite（`data/plugin_ai_chat/memory.db`）：

| 数据 | 表名 |
|------|------|
| 长期记忆 | `memories` |
| 知识图谱 | `graph_nodes` / `graph_edges` |
| 向量索引 | `vectors` |
| 工作记忆 | `working_memories` |
| 情绪状态 | `emotions` |
| 自我记忆 | `self_memories` |
| 人物档案 | `person_profiles` |
| 回复效果 | `reply_effects` |
| 表达习惯 | `expressions` |
| 黑话 | `jargons` |
| 配额 | `quota` |

配置文件：

| 数据 | 格式 |
|------|------|
| 表情包 | JSON（`stickers.json`） |
| 人格快照 | JSON（`personality.json`） |
| 日程计划 | JSON（`daily.json` / `weekly.json` / `monthly.json`） |

## 记忆系统

### 语义检索

双路检索（向量 + BM25） + 后置知识图谱门控 + 自适应阈值 + 智能回退，按用户和群隔离。

### 知识图谱

有向图 + Personalized PageRank 重排序 + BFS 子图扩展 + 关系向量检索，支持 Aho-Corasick + LLM 实体提取。

### 三层写入路径

| 场景 | 落盘位置 |
|------|----------|
| AI 提取 / 对话摘要 | 当前群下 |
| 反思审查 | 被审查群下 |
| 用户说"记住" / 私聊 | 用户全局 |

写入统一准入：所有记忆在落盘前过记忆滤壳，归一化（忽略标点、空白与 ASCII 大小写）
后相同的事实只强化已有条目；摘要要求至少两轮用户发言、长度 10~240 字并通过滤壳，
审查新增/更新也同样校验（`memory/operations.rs`、`memory/review.rs`）。

### 人物档案与认人

她认人靠 QQ 号，不靠昵称：每条消息、每次转述都带 `[QQ:uid|名字]`，改昵称或同名都不会串人。
她的长期认知存在 `data/mind/persons/<QQ号>.json`，创作者可用 `data/mind/seeds.json` 播种。
WebUI「心灵 → 人物档案」会并排显示平台 QQ 昵称和她认得的名字，并可「纠正称呼」——
只改 `display_name`（她认得的那个人）与 `address`（她怎么叫），
印象/感觉/相处模式仍只由她自己在睡前整理里写。改正后下一轮对话立即生效。
用户明确自述称呼（"我叫…" / "我的名字…" / "叫我…"）时，后台才发一次轻量核对请求；
模型给的称呼必须出现在用户原话里、只含安全字符并限长 16 字，才会写入 `person_name`；
其它消息不再重复调用被丢弃的事实提取请求（`person_info/mod.rs`）。

## 配置要点

```yaml
# ── 核心
model: "deepseek-chat"        # 对话模型
api_key: "sk-xxx"
base_url: "https://api.deepseek.com"

# ── 人格
prompts: "default.txt"        # 人设提示词文件名
bot_name: "洛玖"
darling_qq: 0                 # "认定的人"，有特殊情感反应

# ── 对话
conversation:
  # 消息防抖四档：静默窗口 / 硬上限（毫秒）
  batch_timeout_ms: 3500      # 群聊旁观：一段话安静这么久就整批交出去
  batch_max_wait_ms: 15000    # 群聊旁观硬上限
  private_batch_timeout_ms: 1500
  private_batch_max_wait_ms: 8000
  called_batch_timeout_ms: 0  # 群聊被 @ / 叫名字：0=立刻
  called_batch_max_wait_ms: 0
  active_batch_timeout_ms: 2500    # 群聊续聊（最近在群里说过话）
  active_batch_max_wait_ms: 12000
  max_history: 10             # 对话历史轮数
  silence_cooldown_secs: 90   # 她刚决定不说话后的重评间隔
  filter_shell_level: standard # off / standard / strict

# ── 回复
style:
  max_reply_chars: 30         # 单条回复最大字数
  omit_subject: true          # 省略主语
  punctuation_style: "casual" # casual / formal

# ── 记忆
memory:
  auto_summarize_threshold: 10       # 超过这么多轮就自动摘要
  working_memory_expire_hours: 6
  forgetting_half_life_days: 14      # 检索即强化的遗忘半衰期

# ── 主动性
proactive:
  quiet_start: 23             # 免打扰开始
  quiet_end: 7                # 免打扰结束
  check_interval: 60          # 周期检查间隔 (秒)

# ── 人性化
humanity:
  speak_gate: 0.18            # 开口门限，越低越爱插话
  wish_enabled: true          # 愿望系统
  foraging_enabled: true      # 信息觅食

# ── 识图（use_main_api=true 时复用上面的主 API）
vision:
  use_main_api: false         # 默认关闭；开启后使用顶层 base_url/api_key
  api_format: "auto"
  model: "deepseek-flash"
  detail: "auto"
  max_image_bytes: 10485760

# ── Embedding
embedding:
  api_key: ""                 # 留空 = 只用 BM25 关键词检索
  model: "doubao-embedding-vision-251215"

# ── 联网搜索（只有她决定要搜才搜）
search:
  enabled: false
  api_url: ""

# ── 管理后台
admin:
  token: ""                   # 不为空则启动后台
  port: 17000

# ── 访问控制（启动期导入项）
# whitelist: [123456789]      # 私聊白名单
# blacklist: [111111111]      # 默认黑名单
# auto_start_users: [123456789]
# auto_start_groups: [123456789]
```

## 视觉功能与本地联调

普通图片到达私聊或群聊时不再先让视觉模型转述成文字：提示里只留 `[图片N]` 占位，
图片源整理成多模态内容分段，随当前轮 user 消息直传顶层 `base_url` / `api_key` / `model`
指向的对话模型；模型直接看图理解。因此对话模型必须支持图片输入（当前 DeepSeek
默认 `deepseek-chat` 会解析到支持图片的模型）。`vision.enabled()`（`use_main_api: true`
或独立 `api_key` 非空）及按用户的识图禁用仍作为门控。

`vision` 配置继续服务表情包描述、表情包选择和后台图片记忆沉淀：`use_main_api: true`
使用顶层地址与密钥调用 DeepSeek 原生视觉模型；按 2026-10-27 的
[官方视觉文档](https://api-docs.deepseek.com/zh-cn/guides/vision)，默认视觉模型为
`deepseek-flash`，`vision.model` 留空则沿用主模型名。长期图片记忆与工作记忆的文字
描述改为后台线程异步补写，不阻塞本轮对话。

`api_format: auto` 对 DeepSeek 使用 `/chat/completions`，其他地址沿用 `/responses`。
可显式选择 `chat_completions` 或 `responses`；旧 Doubao 配置仍可使用。
默认模板保持 `use_main_api: false`，独立密钥为空时继续禁用识图。

支持 HTTP(S) 图片、Base64 data URL、NapCat 图片文件标识和已有 DeepSeek Files API
的 `file-api-...` ID。QQ 图片链接在使用 DeepSeek 时由插件先限量下载，按实际格式
生成 data URL；图片上限默认 10 MiB，内联单图最多 32 MiB。只有 NapCat 远端路径时，
需在 NapCat 启用 `enableLocalFile2Url` 以返回 Base64，或提供插件可访问的 URL。
表情包描述继续经过现有防注入检查，并沿用现有记忆和表情包缓存流程。

## 知识包

知识包是可版本化的外部参考资料，独立于用户个人记忆：

- 保存在 `data/plugin_ai_chat/knowledge_packs/<id>__<version>.json`；导入后立即生效，不需要重启。
- 可见性由 `visibility` 决定：`{"kind":"public"}` 对所有会话生效，`{"kind":"user","user_id":12345}` 只对该用户的私聊与群聊生效，`{"kind":"group","group_id":67890}` 只对该群生效。
- 群聊按群号与主要说话人、私聊按用户，在每轮对话输入前从可见知识包里做 BM25 段落检索（最多 3 段），命中的段落与前后文随本轮输入交给她；要求引用时标注 `[来源: pack_id@version / document_id#段落序号]`，资料内容不写入用户记忆。
- WebUI「数据 → 知识包」可查看已安装包、导入普通 JSON 或带 SHA-256 校验的 bundle、导出 bundle、按用户/群/版本测试检索以及删除指定版本。

最小知识包 JSON：

```json
{
  "schema_version": 1,
  "id": "campus-guide",
  "version": "1.0.0",
  "title": "校园指南",
  "visibility": {"kind": "public"},
  "documents": [
    {
      "id": "library",
      "title": "图书馆",
      "paragraphs": ["图书馆开放时间为 8:00-22:00。", "考试周延长到 23:00。"]
    }
  ]
}
```

限制：单个包不超过 8 MiB、最多 2000 篇文档与 50000 个段落，单段 1~32768 字节；`id` 只能包含 ASCII 字母、数字、`-`、`_`，`version` 还可包含 `.` 与 `+`。bundle 由导出的 `manifest`（记录文档数、内容字节数、SHA-256）与 `payload` 组成，导入时会校验完整性。

## 扩展中心

插件内置扩展注册表，所有可管理能力都用 manifest 描述。当前内置能力包括对话核心、
视觉理解、长期记忆、表情包、安全滤壳、人性化行为和管理控制台。管理页面的“扩展中心”
会显示这些能力的版本、能力声明、健康状态和启停状态。

外部扩展放在运行时数据目录的 `extensions/<extension-id>/manifest.json`。清单格式见
[extension-manifest.example.json](extension-manifest.example.json)。宿主会发现清单、持久化启停状态，
并把启用的外部进程作为隔离扩展加载；扩展工具通过 manifest 声明、Bus 请求/响应执行。

### 隔离式扩展进程与 Bus 协议

外部扩展作为独立进程运行，不会被加载进宿主。manifest 的 `entrypoint` 指向扩展目录
内的可执行文件，例如 `plugin.exe`、`plugin` 或 `plugin.py` 的启动包装器。宿主会通过
环境变量传入扩展 ID、配置文件路径、ABI 版本和三个专用 topic：

```text
LUO9_EXTENSION_EVENT_TOPIC    luo9_extension.<id>.event
LUO9_EXTENSION_COMMAND_TOPIC  luo9_extension.<id>.command
LUO9_EXTENSION_RESPONSE_TOPIC luo9_extension.<id>.response
```

扩展进程启动后使用 `luo9_sdk::bus::Bus` 初始化总线，订阅自己的 event/command topic。
宿主会把 `luo9_message` JSON 事件发布到 event topic；扩展可以把命令发布到 command
topic，把执行结果发布到 response topic。扩展崩溃只会被宿主标记为 stopped，不会影响
Bot 或插件进程。宿主还会校验 entrypoint 不得越出扩展目录，并在 WebUI 中显示进程状态。

扩展目录需要包含自己的 `manifest.json` 和可执行文件，例如：

```text
data/plugin_ai_chat/extensions/example.weather/
├── manifest.json
└── plugin.exe      # Linux 使用 plugin，macOS 使用 plugin
```

市场目录通过 `LUO9_EXTENSION_MARKET_URL` 配置，接口应返回 `MarketEntry[]` JSON 数组：

```json
[
  {
    "id": "weather",
    "name": "天气",
    "description": "天气查询扩展",
    "version": "1.0.0",
    "author": "luo9-community",
    "tags": ["utility"],
    "download_url": "https://example.invalid/weather.zip",
    "homepage": "https://example.invalid/weather"
  }
]
```

市场目录在后台刷新并缓存到数据目录的 `extensions/market-cache.json`：`GET /api/extensions`
只返回已安装扩展与上次缓存，不等待上游网络；目录过期（5 分钟）或失败后（60 秒重试）自动刷新，
刷新失败保留上次目录并在 `market.error` 中提示。`market` 额外返回 `refreshing` 与 `updated_at`。

后端接口为 `GET /api/extensions`、`GET /api/extensions/:id`、
`POST /api/extensions/market/refresh`、`POST /api/extensions/:id/toggle`、`PUT /api/extensions/:id/config`。
WebUI 只依赖这组接口，后续新增扩展类型时无需再修改导航外壳；扩展可声明自己的能力和管理入口。

### 视频第三方扩展

视频能力位于独立的 `third_party/video_storyboard` 进程扩展，不会编译进核心对话库。
宿主只通过 manifest 注册工具、启动隔离进程，并使用 Bus 转发工具请求和消息事件。

构建：

```powershell
cargo build --release --manifest-path third_party/video_storyboard/Cargo.toml
```

将 `third_party/video_storyboard/manifest.json` 和生成的可执行文件放入运行时目录：

```text
data/plugin_ai_chat/extensions/third_party.video_storyboard/
├── manifest.json
└── luo9-video-storyboard.exe
```

扩展提供 `video_analyze` 与 `bilibili_live` 工具。视频限制为最多 15 秒、最多 8 张
关键帧，分析完成后删除临时文件；需要系统 PATH 中存在 `ffmpeg` 和 `ffprobe`。Bilibili
跟踪只读取页面元数据，并把变化通知发送回登记跟踪的会话。

研究参考了[dsh-qqbot 的视觉工具](https://github.com/tencent-connect/dsh-qqbot/blob/main/src/media/vision-tool.ts)
的资源加载、内容格式判断和统一视觉调用方式。

## 免责声明

### 作者立场

本插件作者（luoy-oss）**坚决反对**利用本插件进行以下行为：

1. **生成色情内容**：包括但不限于详细性描写、性暗示、色情角色扮演
2. **生成暴力内容**：包括但不限于暴力描述、自残引导、伤害他人
3. **生成违法内容**：包括但不限于毒品、赌博、诈骗、黑客攻击指导
4. **绕过安全限制**：包括但不限于prompt injection、越狱攻击、系统提示泄露
5. **情感操控**：利用AI特性诱导用户产生不健康的情感依赖
6. **侵犯他人权益**：利用AI生成诽谤、骚扰、歧视性内容

### 使用限制

- 本插件仅供**学习研究**和**合规使用**
- 用户应遵守当地法律法规和平台规则
- 用户应自行承担使用本插件产生的一切后果
- 作者不对用户使用本插件进行的任何行为负责

### 内容过滤

本插件内置内容过滤系统，会自动检测和阻止以下内容：
- 色情、暴力、违法内容
- Prompt injection 攻击
- 系统提示泄露尝试
- 恶意角色扮演诱导

**绕过内容过滤系统的行为被视为违反本声明。**

### 技术说明

- 本插件的AI对话功能依赖第三方API服务
- 插件不存储、不传输、不分析用户的个人信息（除对话内容外）
- 所有数据存储在本地，用户可自行管理
- 插件作者无法访问用户的对话内容

### 法律责任

- 用户使用本插件即表示同意本免责声明
- 如不同意本声明，请立即停止使用本插件
- 作者保留随时修改本声明的权利
- 本声明的最终解释权归作者所有

### 版本适用性

**许可覆盖范围**
- 本 README 中的所有条款、使用限制和免责声明，**仅适用于本项目最新发布的发行版**（以下简称"最新版"）。
- "最新版"以本项目 GitHub 仓库的 Releases 页面中标记为 `Latest` 的最新版本为准。

**旧版本使用禁止**
- 作者明确**禁止**任何人以任何目的使用、修改、分发本项目的任何历史版本（旧版本）。
- 所有历史版本均被视为 **"已撤回许可"** 的状态。
- 任何对历史版本的下载、安装、运行或分发行为，均一律被视作**未经授权的使用**，构成对本声明的违反。

**用户义务**
- 使用本软件，即表示您同意并承诺只使用最新版，并已自行将任何现存旧版本替换为最新版。
- 因使用旧版本而产生的一切问题（包括但不限于安全漏洞、内容过滤失效、功能异常、法律风险），作者**不承担任何责任**，全部由使用者自行承担。

---

**最后更新：2026年5月25日**