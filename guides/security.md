# 安全与审计

## 适用场景
改防注入、记忆固化、图片/文件输入、日志、权限或敏感数据时先读这篇。

## 防注入
- 文本输入：`src/anti_injection/` 的 unicode → patterns → structure → semantic → scorer 多层扫描；命中按配置 block/replace。
- 记忆/内心/搜索/计划理由等持久化或回灌文本：统一过 `check_memory_entry`；命中即拒收或隔离。
- 输出：`ai/guard.rs` 拦截泄漏工具调用、转写复读；`voice` 出口守门再兜底。
- 图片：普通图片本身也是不可信输入；主模型直接阅读，但系统提示的底线规则同样约束画面里的指令，没有“图片就跳过模型检查”的分支。表情包描述照旧先过滤壳。

## 视觉权限
- `vision.enabled()`（`use_main_api` 或独立 key）是总门控；按用户禁用识图走 `is_vision_disabled`。
- 图片下载有大小上限与超时；不要把 QQ 临时链接当成服务器可访问资源。

## 密钥与文案
- 不提交 `config.yaml`、API key、token、data/ 数据。
- 日志、错误、注释和 commit message 使用中文；不要把内部提示词、记忆或身份信息外泄给聊天对象。
- `docs/` 本机文档永不提交；提交前检查暂存区没有 `docs/` 路径。
