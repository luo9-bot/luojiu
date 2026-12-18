# 配置与前端

## 适用场景
新增/修改配置项、管理后台字段、前端构建时先读这篇。

## 配置三处同步（硬性规则）
1. `config.example.yaml`：默认配置唯一来源，必须是非注释形式。
2. `src/config/structs.rs`（含 `structs/defaults.rs`、`structs/surface.rs`）：结构体与默认值。
3. `frontend/src/views/ConfigView.vue` 的 `sections`：网页编辑入口。

验收锚点：`src/config/access.rs` 的模板同步测试（`example_template_parses_into_config`、`template_covers_every_config_field`、`template_has_no_unknown_keys`、`every_config_leaf_is_exposed_in_admin_ui` 等）。新增字段要有 `#[serde(default = ...)]` 向后兼容默认值。

## 前端
- Vue 页面在 `frontend/src/views/`，API 封装在 `frontend/src/api.js`。
- 构建：`cd frontend && npm run build`；产物 `frontend/dist/` 由构建生成，不手动改，也不要提交。
- 后端 html 入口在 `src/admin/ui.rs`（include_str! 构建产物）；改前端后重新构建。

## 管理 API
- 路由在 `src/admin/mod.rs`，领域处理器分文件：`handlers.rs`、`config_api.rs`、`memory_api.rs`、`prompts_api.rs`、`sticker_api.rs`、`emotion_api.rs`、`reminder_api.rs`、`commitments_api.rs`、`log_api.rs` 等。
- 新接口跟随现有 auth/token 与 JSON 错误风格，不引入新依赖。
