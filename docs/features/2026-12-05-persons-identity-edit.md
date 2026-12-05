# 人物档案：认人视图与称呼纠错

- 日期：2026-12-05
- 方向：分清每个人是谁
- 状态：已实现（验收结果见文末）

## 1. 这个方向已经有什么

动手前先核对现状，避免重复造：

| 已有实现 | 位置 | 作用 |
|----------|------|------|
| QQ 号作为身份锚点 | voice::speak_group、conversation::handler、mind::social | 每条消息/每次转述都带 [QQ:uid\|名字]，同名或改昵称都靠 QQ 区分 |
| 平台展示属性 | person_info::store、update_qq_identity | 记录 QQ 昵称与每群群名片；可变展示属性不覆盖长期认知 |
| 她的认知名 | mind::persons + data/mind/seeds.json | 创作者可播种 display_name/address；她叫谁什么，以这里优先 |
| 认人相关注入 | mind::persons::context_block、get_identity_label | 把"她认识的人"和结构化身份标签递进提示词 |

结论：**提示词主链路上的"区分同一个人"已经实现**，本次不做重复建设。
未覆盖的点是：她的 mind::persons 档案只有读取接口，运营既看不出"她认得的这个名字对应平台上是谁"，
也无法纠正她叫错的名字——只能手改 data/mind/ 下的 JSON，而且档案已存在时创作者种子会被遮蔽。

## 2. 候选切片

### 候选 A（选中）人物档案认人视图 + 称呼纠错

- 用户可见行为：WebUI「心灵 → 人物档案」每张卡显示平台 QQ 昵称；点「纠正称呼」可改
  "她认得的名字 / 她叫 TA 的称呼"，保存后下一轮对话立即按新名字称呼与识人。
- 涉及文件：src/mind/persons.rs、src/admin/handlers.rs、src/admin/mod.rs、
  frontend/src/views/MindMemoryView.vue、README.md、SYSTEM_OVERVIEW.md。
- 配置项变化：无。
- 预计改动量：约 260 行（后端 90 / 前端 120 / 文档与测试 50）。
- 风险：低。只改 identity 两个字段，印象/感觉仍由她亲笔维护；写盘复用 persons::save（原子写）。
- 为什么选它：这是该方向唯一"缺失的能力"而不是"更好的措辞"——运营有了核对与纠错的入口，
  她叫错人之后不再需要停机手改 JSON。

### 候选 B 群常客名册（本次不做）

- 用户可见行为：群聊提示词里多一行"这个群里你见过的人"，覆盖本轮没说话的人。
- 涉及文件：src/mind/social/mod.rs 及测试。
- 配置项变化：无。预计改动量：约 150 行。
- 风险：中。需要在 Participant 里增加持久化名字字段（旧状态文件兼容），
  名册的 TTL 与"群里的势"的注意力衰减是两套语义，容易把感知层与长期档案混在一起。
- 先不做的原因：收益依赖提示词里多一行是否真被使用，可观测性弱；本轮先补可验证的管理闭环。

### 候选 C 改名留痕（本次不做）

- 用户可见行为：群名片/QQ 昵称变化时，她"注意到你改名了"，身份标签保留曾用名。
- 涉及文件：src/person_info/store.rs、src/person_info/mod.rs、src/mind/persons.rs。
- 配置项变化：无。预计改动量：约 180 行。
- 风险：低，但价值有限：QQ 锚点已经保证改名不会导致认错人，这一项只是增加"察觉改名"的余韵。
- 先不做的原因：属于候选 A 之上的体验增强，等认人闭环稳定后再做。

## 3. 本次设计（候选 A）

### 目标

让"她认得的这个人是谁"对运营可见、可纠：平台昵称与她的认知名并排展示，
称呼错误可在管理台改正，并且改正立即进入下一轮提示词。

### 用户可见行为

1. 「人物档案」卡片新增一行 QQ 昵称：xxx（来自 person_info，不是她的认知）。
2. 卡片新增「纠正称呼」：两个输入框（她认得的名字、她叫 TA 的称呼），保存后原地刷新。
3. 保存后她下一条消息里的身份标签使用新名字；印象、感觉、相处模式、想说的话、共同经历都不被触碰。
4. 清空某项即表示这一项不下判断，回落到群名片/QQ 昵称（既有 get_display_name 顺序）。

### 配置项

无新增配置项。理由：这是管理台的纠正入口，不是运行时行为开关；加开关会出现
"配置说开着但档案没改"的两套真相，违背单项能力只有一条生效路径的原则。

### 接口

- GET /api/mind/persons：每项新增 platform（QQ 昵称 / 群名片 / know_since，可为 null）。
- PUT /api/mind/persons/:uid：body {"display_name"?: string, "address"?: string}，
  至少给一个字段；返回写后的 file。uid 非法或字段缺失返回 400。

### 涉及模块

| 模块 | 改动 |
|------|------|
| mind::persons | 新增 normalize_name_field（去空白、压缩空白、截 24 字）与 update_identity（只写 display_name/address） |
| admin::handlers | handle_mind 接收 body；persons 增加 PUT 分支与 GET 的 platform 字段 |
| admin::mod | 路由把 body 传给 handle_mind |
| MindMemoryView.vue | 平台昵称展示 + 内联纠错表单 |
| 文档 | 本文件、README.md、SYSTEM_OVERVIEW.md |

### 验收标准

1. PUT /api/mind/persons/:uid 写入后，GET /api/mind/persons 立即返回新名字。
2. 同一条消息处理链路上，get_display_name 按 mind::persons 优先返回新名字；
   impression/my_feeling/mode/want_to_say/memories 保持不变。
3. 名字字段去空白、压缩连续空白、截断到 24 字；空串合法（表示回落到平台展示名）。
4. uid 为 0 / 非数字 / 缺少字段 → 400，不写盘。
5. cargo check、cargo test、cd frontend && npm run build 通过。

## 4. 刻意不做

- 不提供印象 / 感觉 / 相处模式的编辑：那是她亲笔的主观认知（maintenance.rs 的睡前整理写入，
  且逐字段过沉淀滤壳），运营能改的就只是"这是谁"。
- 不做档案合并、删除、批量导入：没有真实需求，且会破坏 uid ↔ 档案的一对一。
- 不做改名历史（候选 C），留作后续切片。
