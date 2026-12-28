# 群聊、图片与表情包

## 适用场景
改群聊/私聊回复决策、图片理解、表情包、多轮历史、门控或回复节律时先读这篇。

## 相关文件
- `src/conversation/perception.rs`：CQ 消息段转写；普通图片占位 `[图片]`；引用回复按本会话最近消息台账渲染成 `[回复 说话人：正文]`（查不到退回 `[回复]`）。
- `src/recall.rs`：最近消息台账（内存 30 分钟、最多 4096 条），撤回摘除与引用解析共用；撤回即从台账移除。
- `src/conversation/observe.rs`：感知成品；普通图片保留图片源，表情包走缓存描述；图片描述后台异步沉淀记忆。
- `src/conversation/image_context.rs`：最近图片台账（内存、30 分钟、每会话 8 条）；指代时重新附上原图。
- `src/conversation/turn.rs`：批次焦点（谁在说话、谁在叫她）。
- `src/conversation/handler.rs`：配额、焦点、沉默冷却、说话管线与回复落地；`renumber_group_images` 做群聊图片全局编号。
- `src/voice/mod.rs`：组装当前轮文本、图片源、最近经历，调用工具循环。
- `src/ai/types.rs` / `tool_loop.rs`：多模态消息结构与当前轮图片分段。
- `src/vision/mod.rs`：QQ 图片下载、格式验证、data URL、表情包视觉接口。
- `src/sticker/`：表情包注册、缓存描述、选图、发送。

## 关键约定
- 图片和文本走同一条处理链：感知 → 话题/焦点 → `speak_score` → 模型阅读 → 决定说或沉默。
- 普通图片占位是 `[图片N]`，并附实际图片内容；表情包是 `[表情包: 描述]`，不冒充图片。
- 群聊同批多人发图按整批全局编号，每张 image_url 前也会插 `[图片N]` 标签。
- 图片本身也是内容，不能因为是纯图片就绕过模型或当噪声。
- 引用回复按 `(会话, 消息号)` 查 `recall.rs` 台账（私聊/群聊/不同群互不串线）；正文折叠空白、方括号换全角、最多展示 60 字，说话人最多 24 字；过期、撤回、没有消息号或查不到时保留 `[回复]`。
- 回复去重与最近表情包台账在进程级共享，跨线程有效；`send_sticker` 排除最近 300 秒内发过的哈希，避免连续发同一张。
- 群聊引用回复由 `conversation/quote.rs` 决定（同批其后的别人消息 + 生成期间新到消息 ≥ `quote_after_messages`），发送前确认目标仍在 `recall.rs` 台账。
- 内联图片在 `vision/downscale.rs` 按 `vision.detail` 缩放；动作旁白在 `voice/asides.rs` 剔除。
- AI 回复保留模型的自然短气泡：用 `|^|`/换行分开的短句不会被硬并成一条长消息；单个气泡超过 `style.max_reply_chars` 才按标点自然断句，最多 4 条；每条收起句尾续接标点（逗号/顿号/分号），超量合并保留内部逗号。系统消息与提醒仍按 `|^|`/换行原样分段。

## 回复节律
- 初始图片批次可以过 `speak_gate`；她刚说完后，社交风险与连续发言惩罚会压低分数，避免对刷图一直回复。
- 沉默后 `silence_cooldown_secs`（默认 90 秒）内不重复权衡；点名/@/跟进可穿透。
- 默认配额按 5 分钟分段限制回复总量，防止无限刷屏。
- 别人发表情包/图片、气氛合适时，模型可偶尔调用 `send_sticker` 跟进；不必每轮都发。

## 验证
- `cargo test --lib conversation::`、`cargo test --lib mind::social`、`cargo test --lib vision`、`cargo test --lib sticker`。
- 真实 API 验证时用裁剪好的图片和实际 `defaults/voice.prompt`、`core_rules.prompt`，不要只用简化 system prompt。