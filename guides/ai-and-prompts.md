# AI 调用与提示词

## 适用场景
改模型调用、工具循环、提示词、识图、模型路由时先读这篇。

## 调用链
- 所有模型请求统一走 `src/ai/client.rs::chat_completion`（重试、熔断、用量统计）。
- 请求发出后的超时不重发；429/503 带 `Retry-After` 时 8 秒内原地等待，更久则熔断到点（上限 300 秒）。
- `analyze` / `analyze_with_tools` 必须显式给 `ModelTier`：判断她说不说、说什么的用 `Main`，后台整理用 `Fast`。
- `src/ai/provider.rs` 提供 `chat` / `analyze` / `analyze_with_tools` 等单轮调用；语音与回神走 `src/ai/tool_loop.rs::run_tool_loop`。
- 当前轮图片通过 `ChatMessage::user_with_images` 变成 content parts；纯文本仍是字符串。

## 提示词
- 内置提示词在 `defaults/*.prompt`；用户可覆盖到 `prompts/`。
- `src/prompt/manager.rs` 的 `defaults()` 是 `(名字, 当前内容, 历史版本列表)`；修改 `defaults/*.prompt` 必须把被替换的旧文本存到 `defaults/legacy/` 并追加进历史列表，否则已部署实例会把旧内置文本当“用户自定义”、永远不升级。
- `defaults/voice.prompt` 是群聊/私聊表达主提示，`defaults/core_rules.prompt` 是输出规范；两者措辞直接影响真人感。

## 工具循环
- `run_tool_loop` 把工具结果以文本形式回传（不依赖 tool role）；一次响应只处理第一个工具调用。
- 纯文本响应即发言，空响应/`finish` 是合法沉默；泄漏的工具调用文字会被 `ai/guard.rs` 拦下。
- 工具调用参数必须是完整 JSON 对象；`finish_reason="length"` 或参数截断/非对象会被拒绝执行并回传纠正提示（最多 2 次），不再当 `{}` 静默执行；`analyze_with_tools` 同样拒绝截断输出，不补全半截 JSON。
- `send_sticker` 已接入表情包系统；群聊/私聊都能用，发完可补文字也可直接结束。

## 视觉
- `vision` 配置控制识图门控、表情包描述、后台图片记忆沉淀与兼容视觉 API。
- 普通图片对话由主模型直接看图；不要把图片先转述成文字再塞进对话。
- 图片大小受 `vision.max_image_bytes` 限制；NapCat 仅远端路径时需 `enableLocalFile2Url`。
