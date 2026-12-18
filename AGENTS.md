# 仓库协作规则

- 项目硬性规则、构建方式与已知陷阱见 `CLAUDE.md`。
- `docs/` 下的任何内容都只留在本机，**永远不要加入版本库，也不要推送**。
  - 不要对 `docs/` 下文件执行 `git add` / `git add -f` / 提交。
  - 特性设计、验收记录、todo 等文档可以写在本地 `docs/`，但不得进入 commit。
  - 提交前用 `git status` 与 `git diff --cached --name-only` 核对，确保没有 `docs/` 路径。
- 不要通过新增 if 分支、兼容层或开关参数打补丁；完整实现、删除或替换。
- 改动需同步 `config.example.yaml`、`src/config/structs.rs` 与 `frontend/src/views/ConfigView.vue`。
- 修改 `defaults/*.prompt` 必须把旧文本归档到 `defaults/legacy/` 并写入 `src/prompt/manager.rs` 的历史版本。
- 1ms 主循环里禁止阻塞调用。
- 注释、日志、错误信息与 commit message 使用中文。
