# 手册模板试跑增强与 Faker 语种默认规则统一 产品需求文档（PRD）

> **功能标识**：`manual-preview-and-faker-locale-unification`  
> **创建日期**：`2026-12-21`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`（不涉及 `simmock-core` 与 `simmock-desktop`，零 DDL 变动）  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：
  1. 用户手册抽屉中的交互式 `live-template` 卡片出于安全隔离不传 `project_id`，且 `POST /api/template/preview` 当前不支持显式 `faker_locale`，导致无论用户在英文界面还是其他地域偏好下试跑模板，生成的姓名/城市/电话始终是简体中文（`zh_CN`）。
  2. 卡片顶部仅展示不可交互的静态标签 `带示例入参`（英文 `With sample input`），用户看不到本次试跑携带的请求方法、路径、Query、Headers、Body 或等价 `cURL` 命令，也无法查看推导出的响应头和生效的 `Faker` 语种。
  3. Web 端新建项目虽然底层已通过 `defaultFakerLocale()` 在英文界面自动传入 `en`、中文界面自动传入 `zh_CN`，但新建项目弹窗未展示「假数据语言（`faker_locale`）」字段；同时后端 AI 助手创建项目表单与执行逻辑在未传 `faker_locale` 时固定回落 `zh_CN`，导致各入口默认规则割裂。
- **目标用户与使用场景**：开发者、测试工程师与团队成员在浏览用户手册调试模板、创建新项目或通过 AI 助手建项目时，需要清晰感知并按需控制假数据语种与示例请求上下文。
- **核心价值与成功指标**：
  - 手册试跑、Web 新建项目、AI 助手建项目三处统一遵循「中文界面默认 `zh_CN`、英文界面默认 `en`」单一真源；
  - 手册每张 `live-template` 卡片支持 12 种内置语种实时切换重跑、展开查看请求参数与复制等价 `cURL`，以及切换 `响应体 / 响应头` 查看预览元信息；
  - 零 `project_id` / `api_id` 泄露风险、零 `.innerHTML` 拼接动态输出、零数据库 DDL 变更。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. `POST /api/template/preview` 支持可选 `faker_locale` 字段（无 `project_id` 时仍不读取任何项目持久变量），并在响应中回显规范化 `faker_locale`、`content_type` 与推导的 `response_headers`。
2. 用户手册抽屉 `ManualDrawer.vue` 的 `live-template` 卡片顶部：
   - 将静态 `带示例入参` 升级为可展开/收起按钮（有示例入参显示 `查看请求示例`，无入参显示 `默认空请求`）；
   - 增加 12 种内置语种选择器（默认取 `defaultFakerLocale()`），切换后若预览结果已打开则自动用新语种重跑；
   - 提供可展开的请求详情面板（`请求参数` / `cURL 示例` 两个 Tab + 一键复制 `cURL`）；
   - 预览结果区增加 `响应体` / `响应头` 切换，展示推导的 `Content-Type`、额外静态响应头、生效语种、渲染模式与纯模板试跑说明。
3. 新建项目弹窗 `ProjectListView.vue` 显式暴露「假数据语言（`faker_locale`）」下拉框，复用 `ProjectSettingsView.vue` 同款搜索高亮、自称提示与折叠态回显逻辑，默认填入 `defaultFakerLocale()`。
4. AI 助手工作流 `create_project` 的表单投影与执行兜底在未显式提供 `faker_locale` 时，依据任务会话语言推导默认语种（英文会话 -> `en`，其余 -> `zh_CN`）。

### 2.2 明确非目标（Non-Goals）
- 不修改 `simmock-core` 共享内核或既有 100+ Golden Tests。
- 不修改 `simmock-desktop` 桌面端项目创建与默认语种逻辑（留作后续独立迭代）。
- 不调整 `simmock_projects` 或其他 PostgreSQL 表结构 DDL。
- 手册试跑不经过真实 Mock 网关路由，不模拟网关鉴权、限流、真实网络延迟或持久变量读写。
- 不改变既有英文默认 `en`（中性英语）约定为 `en_US`。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事
- 作为英文界面用户，我希望在用户手册点「运行预览」时默认生成中性英语（`en`）假数据，并能切换至 `ja_JP`、`en_US`、`zh_CN` 等 12 种语种实时对比输出，以便直观理解多语种 Faker 能力。
- 作为正在学习模板语法的开发者，我希望点击卡片上的「查看请求示例」查看 `Method`、`Path`、`Query`、`Headers`、`Body` 与等价 `cURL`，以便知道如何发请求触发该模板。
- 作为查看预览结果的开发者，我希望切换「响应头」标签查看推导的 `Content-Type`、渲染模式与实际生效的 `Faker` 语种，以便明确区分模板试跑与真实网关响应。
- 作为创建项目的团队成员，我希望在「新建项目」弹窗与 AI 助手确认卡中直接看到并修改默认 `faker_locale`（中文界面默认 `zh_CN`、英文界面默认 `en`），无需建完再进入项目设置修改。

### 3.2 端到端业务流程与状态机

```mermaid
flowchart TD
    A["用户打开手册抽屉 / 新建项目弹窗"] --> B["读取当前界面语言 defaultFakerLocale()"]
    B --> C{"操作入口"}
    C -->|"手册卡片展开请求示例"| D["渲染请求参数 Tab / 等价 cURL Tab（支持一键复制）"]
    C -->|"手册卡片切换语种"| E["更新卡片 selectedLocale"]
    E --> F{"结果区是否已展示"}
    F -->|"是"| G["携 faker_locale 调用 POST /api/template/preview"]
    F -->|"否"| H["待用户点击运行预览"]
    C -->|"手册卡片点击运行预览"| G
    G --> I["后端校验并规范化语种（绝不读取项目持久变量）"]
    I --> J{"模板求值"}
    J -->|"成功"| K["回显 output + faker_locale + content_type + response_headers"]
    J -->|"失败"| L["返回双语错误 + faker_locale"]
    C -->|"新建项目弹窗提交"| M["提交显式选择的 faker_locale 创建项目"]
    C -->|"AI 助手建项目"| N["未传 faker_locale 时按 task_locale 推导默认 en / zh_CN"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 后端预览接口 | `POST /api/template/preview` 新增可选 `faker_locale?: string`。校验长度 `<= 16` 字符（超长返回 400 双语错误）。优先级：`explicit faker_locale` -> `project.faker_locale`（仅传了 `project_id` 且有权限时）-> `None`（由 `simmock_faker::locales::resolve_locale` 解析，默认 `zh_CN`，未知码回退 `en`）。成功响应附加 `faker_locale`、`content_type`、`response_headers`；错误响应附加 `faker_locale`。 |
| `FR-02` | 手册卡片语种切换 | `ManualDrawer.vue` 的 `live-template` 卡片头部展示 12 种内置语种 `<select>`，初始值为 `defaultFakerLocale()`；抽屉打开时拉取 `GET /api/template/faker/locales` 更新列表，失败保留与内核一致的 12 语种兜底表。切换语种后同步刷新已展开请求面板中的语种行，且若结果槽位已打开则立即自动重跑。 |
| `FR-03` | 手册请求详情与 cURL | 静态 `liveCtxHint` 升级为可点击按钮（有 `ctxJson` 文案为 `查看请求示例`，否则为 `默认空请求`）。展开面板含 `请求参数` 与 `cURL 示例` 两个 Tab：参数 Tab 展示推导的 Method/Path、协议（若有）、当前语种、Query、Headers、Path params、Body（合法 JSON 自动美化）；cURL Tab 生成 POSIX 单引号安全转义的多行 `curl` 命令并提供一键复制，JSON body 缺 `Content-Type` 时自动补全。 |
| `FR-04` | 手册响应体 / 响应头切换 | 预览结果栏左侧提供 `响应体` / `响应头` 切换按钮与当前生效语种胶囊。`响应体` Tab 以 `textContent` 安全渲染格式化输出；`响应头` Tab 展示推导的 `Content-Type` 与额外 `response_headers`、生效语种、渲染模式与「纯模板试跑未经过真实网关」提示。`复制结果` 按当前激活 Tab 复制对应内容。失败态也保留生效语种胶囊，便于识别 `cn_only` 方法限制错误。 |
| `FR-05` | 新建项目弹窗语种选择 | `ProjectListView.vue` 新建项目弹窗增加「假数据语言」下拉框，挂载时即加载 `GET /api/template/faker/locales`（失败回落 12 语种兜底列表），打开弹窗时重置为 `defaultFakerLocale()` 并清空搜索词。支持中/英显示名、代码、自称搜索与高亮，折叠态按 `selectedLocaleLabel(value)` 解析，严禁双编码回显。 |
| `FR-06` | AI 助手建项目默认语种 | `simmock-server/backend/src/ai/workflow.rs` 提供 `default_faker_locale_for_ui(ui_locale: Option<&str>) -> &'static str`（`en*` -> `"en"`，其余 -> `"zh_CN"`）。`build_step_form_with_locale` 与 `execute_workflow_tool_tx_with_locale` 在 `create_project` 缺少有效 `faker_locale` 时使用会话语言推导的默认值；原无 locale 签名保留委托以兼容既有调用。 |

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）
- **本期无改动**：直接复用现有 `simmock_faker::locales::{EMBEDDED_LOCALES, resolve_locale}`。

### 5.2 桌面端宿主与存储（`simmock-desktop`）
- **本期无改动**。

### 5.3 服务端存储与接口（`simmock-server`）
- **PostgreSQL DDL**：无表结构变更，无需迁移脚本与 `simmock_schema.sql` 改动。
- **HTTP API 契约（向后兼容增量字段）**：
  - `POST /api/template/preview`
    - 新增可选请求字段：`faker_locale?: string`
    - 新增响应字段：
      - 成功态：`faker_locale: string`、`content_type: string`、`response_headers: Record<string, string>`
      - 失败态：`faker_locale?: string`
- **前端契约（`src/api/template.ts`）**：
  - `RequestCtx` 增加可选 `protocol?: string`
  - `PreviewResult` 增加可选 `faker_locale`、`content_type`、`response_headers`
  - `previewTemplate` 入参增加可选 `faker_locale?: string | null`

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **超长 / 未知 `faker_locale`** | `faker_locale` 超过 16 字符或传 `"xx_YY"` | 超长返回 400 双语校验错误；合法长度但未知代码由 `resolve_locale` 平滑回退 `en` 并回显 `"en"` |
| **非 `zh_CN` 调 `cn_only` 方法** | 中文手册 Recipe 1 切换至 `en` 后执行 `faker.mobile()` | 预览槽位展示内核双语错误与生效语种标签，运行按钮恢复可点击状态，不卡死 |
| **损坏的 `live-ctx` JSON** | `<!-- live-ctx: {broken -->` | 展开/试跑均返回清晰双语提示，不发起无效预览请求 |
| **无 `live-ctx` 的卡片** | 文档内未标注示例入参的代码块 | 头部显示 `默认空请求`，参数面板说明按空 GET 请求试跑，cURL 正确生成 GET 命令 |
| **竞态 / 取消** | 快速切换语种、关闭抽屉、切换界面语言 | `AbortController` + `liveRunSeq` 丢弃过期响应，关闭/切换语言时彻底清空临时状态 |
| **cURL 特殊字符** | query / header / body 中含单引号 `'`、中文、空格 | 使用 POSIX 单引号安全转义（`'` -> `'\''`）与 `URLSearchParams` 编码 |
| **语种清单接口失败** | `/api/template/faker/locales` 网络异常 | 手册抽屉与新建项目弹窗均回落 12 语种内置兜底表，不阻断操作 |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露与变量隔离**：`ManualDrawer.vue` 调用 `previewTemplate` 时**严禁**传入 `project_id` 或 `api_id`，仅显式传 `faker_locale` 与白名单 `RequestCtx`；`parseLiveCtxToRequest` 继续显式剥离 `project_id` / `api_id`。
- **XSS 防护**：`ManualDrawer.vue` 严禁使用 `.innerHTML` 拼接动态输出；预览结果、请求详情、cURL、响应头与错误文本全部走 DOM API + `textContent`，静态 HTML 属性走 `escapeHtmlFull`。
- **权限与 RBAC**：复用既有登录态与模板工具限流，不扩大任何接口权限边界；`create_project` 权限不变。
- **性能与资源护栏**：语种列表在抽屉打开/页面挂载时仅拉取一次；在途预览请求可取消，不引入后台轮询。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T1`（单审 + 前后端自动化全绿，最多 3 轮审修，P0/P1/P2 清零即停）。
- **端到端验收清单**：
  - [ ] 后端 `cargo check --all-targets` 与 `cargo test --lib` 全绿（含 `build_preview_response_headers`、显式 `faker_locale` 渲染、`default_faker_locale_for_ui` 单测）
  - [ ] 前端 `./node_modules/.bin/vue-tsc --noEmit && npm run build` 全绿
  - [ ] `manual-drawer-interactive.test.mts` 全绿（覆盖新纯函数与组件安全接线）
  - [ ] `project-faker-locale-i18n.test.mts` 全绿（覆盖 `ProjectSettingsView.vue` 与 `ProjectListView.vue` 接线）
  - [ ] `glossary-bans.test.mts`、`user-manual-i18n.test.mts`、`error-text-usage.test.mts` 全绿
  - [ ] 手册卡片 `zh-CN`/`en` 键集合完全对等，无禁用译名

---

## 9. 依赖、风险与拓扑交付计划

- **交付顺序**（单仓 `simmock-server`）：
  1. 锁版 PRD 落盘；
  2. 后端 `template.rs`、`ai/workflow.rs`、`ai/forms.rs`、`routers/ai_workflows.rs` 与单测；
  3. 前端 `api/template.ts`、`utils/manualInteractive.ts`、双语文案 `locales/{zh-CN,en}/{workbench,projects}.ts`、`ManualDrawer.vue`、`ProjectListView.vue`；
  4. 守卫测试扩展、全量验证与 T1 对抗自审。
- **已知风险与缓解措施**：
  - 中文手册 Recipe 1 含 `faker.mobile()`（`cn_only`），用户在中文手册切换非 `zh_CN` 语种时会触发内核错误 —— 本期在错误栏清晰展示双语报错与当前语种，属预期行为且可引导用户理解 `cn_only` 规则。
  - 英文手册 `user-manual.en.md` Recipe 1 使用通用 `faker.phone()`，在 `en`、`ja_JP`、`zh_CN` 等全部 12 种语种下均可直接跑通。
- **待决问题（Open Questions）**：无（默认英文继续使用中性英语 `en`，范围限定 `simmock-server`）。
