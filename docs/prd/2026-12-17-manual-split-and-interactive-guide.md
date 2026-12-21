# 用户手册三层拆分与交互式活手册升级 产品需求文档（PRD）

> **功能标识**：`manual-split-and-interactive-guide`  
> **创建日期**：`2026-12-17`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`（严格复用 `simmock-core` 既有契约，预留 `simmock-desktop` Markdown 标记兼容；本期不改动 `simmock-core` 与 `simmock-desktop` 代码）  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：
  当前服务端用户手册 [docs/user-manual.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.md)（共 3,815 行）和英文手册 `docs/user-manual.en.md` 同时承担了四项职责：① 前端帮助抽屉与页面 `?` 锚点文档；② 后端 [manual_rag.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/manual_rag.rs) 的 AI 问答检索语料；③ AI 助手输出口径与后端单元测试边界约束；④ 历史版本技术参考。这导致两类严重体验问题：
  1. **对真人用户不友好**：文档充斥大量机器约束与内部口径（例如统计"去重上限 1000 个"、分位值"按最近秩法计算"、"上一窗口无调用时不计算倍数"、"不追加 0 比 0 的对比段"、`grpc_spec.proto_asset_key` 字段名、旧版编排器内部代号等），同时还混杂了 450 余行旧版 93 语种与 288 方法 Faker 全表、过时的"表达式是 Python 语法"说明，以及第 2 章快速上手中 `${request.query.who || 'world'}` 等与当前内核不兼容的示例，阅读门槛极高；
  2. **对 AI 助手也不够精准**：问答检索会把悬浮球拖拽、侧栏悬停预览等纯 UI 交互噪音一并带入模型上下文；而规划器和模板生成器的硬语法规范（如 [compiler.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/compiler.rs) 中的 `SIMMOCK_TEMPLATE_SYNTAX_GUIDE`）散落在 Rust 字符串里，缺乏按意图分片挂载能力，常规 HTTP 任务与多协议/日志排障任务互相稀释上下文注意力。
- **目标用户与使用场景**：
  - **接口联调与研发人员**：通过 `?` 帮助图标或手册抽屉在 3 分钟内跑通首个 Mock、复制或试跑常用模板、用现成场景菜谱交给 AI 助手生成接口；
  - **测试与 QA 工程师**：按业务场景配置多条件路由、动态 Faker 数据、数据银行前置步骤及 GraphQL/SSE/WebSocket/gRPC 多协议规则；
  - **项目管理员与平台运维**：快速查找成员权限、审计回滚、数据源授权与环境配置指引；
  - **内置 AI 助手（系统内部消费方）**：按意图精准装配最小必要规范卡（Playbook），只在用户询问操作用法时检索精简用户手册并返回有效章节锚点。
- **核心价值与成功指标**：
  - **真人手册轻量化**：中英文用户手册正文从约 3,815 行精简重构至约 `1,200 ~ 1,600` 行，手写过时 Faker 大表（93 语种 / 288 方法）清零，过时脚本语法说明与内部口径清零；
  - **活示例可用率 `100%`**：手册内全部标记为 `live-template` 的模板示例 `100%` 通过真实 `simmock-template` 引擎渲染验证，用户在抽屉内点一下即可当场试跑；
  - **AI 上下文高信噪比**：普通 HTTP 创建或问答不注入 gRPC / SSE / WebSocket / 日志排查 Playbook，所有 AI 模板语法契约与编译校验规则保持单一真源；
  - **零锚点断裂**：前端全部现有静态/动态 `?` 帮助入口与既有 `ANCHOR_ALIASES` 保持 `100%` 可达。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）

1. **建立三层知识架构**：
   - **第 1 层（代码派生动态真源）**：全量内置模板函数与 12 语种 Faker 方法不再手写进 Markdown，继续由 `simmock-core` 与后端 `GET /api/template/functions`、`GET /api/template/faker/locales` 动态提供给编辑区函数库面板，并在 Rust 单测中锁定 AI 白名单与内核 catalog 一致；
   - **第 2 层（面向真人的场景化用户手册）**：重构 `docs/user-manual.md` 与 `docs/user-manual.en.md`，采用四大分组导航与「一句话说明 + 3 步操作 + 最小可用示例 + 进阶折叠」结构，新增「常见场景菜谱（Recipes）」；
   - **第 3 层（面向 AI 的模块化微型 Playbook）**：新增 `docs/ai-guide/*.md` 专题规范卡与后端装配器 `backend/src/ai/guide.rs`，按「通用语法协议层」与「服务端内部助手层」严格隔离，并与 `compiler.rs::SIMMOCK_TEMPLATE_SYNTAX_GUIDE` 统一真源，按请求意图动态拼装上下文。
2. **职责收口**：[manual_rag.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/manual_rag.rs) 专注检索面向真人的用户手册，用于在聊天问答时返回准确的用户操作引导与前端可点击锚点。
3. **升级 `ManualDrawer.vue` 交互体验**：
   - **活模板代码块（`live-template`）**：支持「复制」「试跑预览」「再次随机」交互，调用现有 `POST /api/template/preview` 当场渲染并展示结果或结构化错误信息；
   - **场景菜谱直达 AI（`ai-prompt`）**：支持「复制提示词」和「发给 AI 助手」，唤醒助手并预填提示词草稿（仅预填、不自动发送；已有未发送草稿时弹窗让用户选择替换、追加或取消）；
   - **渐进信息披露与分组目录**：支持 `<details>/<summary>` 清晰排版，搜索关键词命中折叠内部时自动展开定位；目录支持四大分组展示并保持拖拽调宽、悬停摘要等现有能力。
4. **外部 LLM / Agent 规范动态导出**：新增只读端点 `GET /llms.txt`、`GET /llms-full.txt` 与 `GET /llms/guides/{slug}.md`（`text/markdown; charset=utf-8`，支持环境变量 `SIMMOCK_PUBLIC_LLMS_TXT` 开关，默认开启），由 `guide.rs` 实时拼接通用模板语法、4 张独立协议卡与 `simmock-core` 实时函数/Faker/语种 catalog，**绝不暴露服务端内部助手专有规则**。
5. **无 CI 环境下的 `AGENTS.md` 本地同步硬规约与打包同步**：鉴于本仓库停用 GitHub Actions / CI、一切验证以本地实测为准，将「三层知识唯一编辑点 + 本地必跑同步验证命令」写入 [simmock-server/AGENTS.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/AGENTS.md)（同时清理其遗留的 `app/services/ai_knowledge.py` 陈旧引用），并同步更新 `Dockerfile` 复制 `docs/ai-guide/` 及新增手册 `live-template` 真实引擎本地验证单测。

### 2.2 明确非目标（Non-Goals）

- 本期**不修改** `simmock-core` 与 `simmock-desktop` 仓库的任何代码（桌面端仅在文档标记规范层面保持纯标准 Markdown 向下兼容；未来桌面端如需接入 AI 语法规范，应直接由 `simmock-core` 下发，不通过 HTTP 调用服务端 `/llms.txt`）；
- 本期**不新增或修改** PostgreSQL 数据库表结构与 DDL 迁移；
- 不在用户手册抽屉内实现完整接口/变量编辑器或请求调试器（轻量内联预览仅针对文档代码块本身，不替代 `ExampleEditor` 与 `TryRunner`）；
- 点击菜谱中的「发给 AI 助手」**只预填输入框草稿**，严禁自动发出请求或越过人工方案确认与操作权限门禁；
- `/llms.txt` 系列只读端点仅导出通用模板语法、12 语种/函数目录与多协议契约，**严禁暴露**服务端内部工作流编排工具、日志私有口径或任何项目/租户业务数据。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事

- **作为新接入项目的开发者**，我希望打开手册抽屉就能看到清晰分组的「快速上手与常见菜谱」，选中业务场景后直接点「发给 AI 助手」把结构化提示词带进输入框，以便快速知道如何向 AI 准确描述需求，而不是从 3,800 行说明书里大海捞针。
- **作为正在编写响应模板的联调工程师**，我希望在手册里看到动态模板示例时直接点击「试跑预览」或「再次随机」，当场验证 `${faker.*}`、`$if`、`${repeat(...)}` 和 `default()` 渲染出来的 JSON 长什么样，再一键复制进工作台，减少来回切换试错成本。
- **作为测试与管理员用户**，我希望查阅某个页面的 `?` 帮助按钮时直达简洁明了的步骤说明（细节放进折叠区），不被内部实现指标（如统计上限、分位算法）干扰，同时搜索关键词能自动展开被折叠的对应补充说明。
- **作为平台 AI 助手**，我希望系统只按当前对话意图注入所需的 Playbook（例如普通 HTTP 不注入 gRPC/SSE 规则，排障时才注入日志口径），仅在回答产品怎么用时才检索用户手册并返回可靠页面锚点。

### 3.2 端到端业务流程与状态机

```mermaid
flowchart TD
    A["三层知识源维护<br/>1. simmock-core Catalog<br/>2. docs/user-manual*.md<br/>3. docs/ai-guide/*.md"] --> B{"消费入口"}

    B -->|"用户打开手册 / 点 ? 图标"| C["GET /api/template/manual"]
    C --> D["ManualDrawer 渲染分组目录 + 正文 + details 折叠"]
    D --> E{"用户在抽屉内点击交互"}
    E -->|"点击 live-template 试跑/再随机"| F["POST /api/template/preview"]
    F -->|"校验通过"| G["代码块下方内联展示真实 JSON 预览"]
    F -->|"语法或网络异常"| H["展示结构化双语错误与重试按钮"]
    E -->|"点击 ai-prompt 发给 AI 助手"| I{"当前 AI 输入框是否已有草稿?"}
    I -->|"为空或已确认替换"| J["openAssistantWithDraft 预填草稿并聚焦输入框(不自动发送)"]
    I -->|"用户取消覆盖"| K["保持原草稿与抽屉状态不变"]

    B -->|"用户向 AI 助手提问或规划"| L["后端意图识别: 问答 / 模板 / 多协议 / 排障 / 规划"]
    L -->|"产品用法/界面指引"| M["manual_rag.rs 检索真人用户手册并返回锚点引用"]
    L -->|"生成/修改/排障任务"| N["guide.rs 双信号按需装配对应 Playbook 注入 Prompt"]

    B -->|"外部 Coding Agent / 脚本"| O["GET /llms.txt · /llms-full.txt · /llms/guides/{slug}.md"]
    O --> P["guide.rs 动态拼接通用语法/4 协议卡 + simmock-core 实时目录"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | **AI 指导手册分层与目录结构** | 在 `simmock-server/docs/ai-guide/` 下按「通用可复用层」与「服务端内部层」拆分为 8 份独立专题 Markdown 文件：<br>**A. 通用语法与协议层（可跨端复用，导出至 `/llms.txt`，严禁出现服务端内部工具名）**：<br>1. `template-syntax.md`：统一模板表达式语法、`request.*` 结构、空预览 `default(request.body, {}).get(...)` 兜底规则、JSON AST 指令（`$set`/`$if`/`$switch`/`$raw`/`${repeat(...)}`）及 `ScenarioStepSpec` 规则（全量函数与 Faker 方法清单由代码从 `simmock-core` 实时派生，不硬编码大表）；<br>2. `protocol-graphql.md`：GraphQL 接口与变量/查询匹配响应规范；<br>3. `protocol-sse.md`：SSE 流式事件帧 `sse_events` 必填字段与校验规范；<br>4. `protocol-ws.md`：WebSocket 双向三段式规则 `ws_rules` 规范；<br>5. `protocol-grpc.md`：gRPC 契约 `grpc_spec` 与 `.proto` 资产引用规范。<br>**B. 服务端内置助手专有层（仅内部注入，永不对外导出）**：<br>6. `log-diagnosis.md`：调用日志统计窗口（UTC 日/小时）、异常分类（4xx/5xx/504/502/未命中/规则失败）、样本限制（如 1000 IP 去重上限、P95/P99 样本口径、无基线对比规则）等原属于 §23.1 的机器口径；<br>7. `workflow-orchestration.md`：规划与确认流程、工具契约顺序、依赖引用、何种场景触发 `workflow.manual_checkpoint` 人工检查点；<br>8. `data-bank-and-steps.md`：数据银行查询/写入参数、`pre_steps` / `post_steps` 合法类型（禁止自造 `script` 类型）、变量作用域隔离。<br>新增后端模块 `backend/src/ai/guide.rs`：`include_str!` 编译期嵌入兜底 + 运行时优先读取 `/app/docs/ai-guide/` 或相对目录，并更新 `Dockerfile` 打包 `COPY docs/ai-guide /app/docs/ai-guide`。 |
| `FR-02` | **AI Prompt 真源统一、双信号按需注入与 Phase 1 实测对照** | `guide.rs` 提供 `assemble_ai_guides(intent)` 接口：<br>- `compiler.rs` 中的 `SIMMOCK_TEMPLATE_SYNTAX_GUIDE` 直接由 `docs/ai-guide/template-syntax.md` 经 `guide.rs` 统一提供，或由单测严格断言两者逐字同源，消除两处各自修改导致漂移；<br>- **双信号按需注入**：协议规范同时依据 ① 用户输入语义同义词（如"流式/推送/event-stream"→ SSE、"长连接/双向"→ WS、"proto/protobuf"→ gRPC）与 ② 当前页面 `page_state.protocol` 或 `probe` 探查出的目标接口真实 `protocol` 字段按需拼接；普通 HTTP 请求 **0 额外协议 Token**；仅在日志排查请求挂载 `log-diagnosis`，仅在规划与数据源步骤场景挂载 `workflow-orchestration` / `data-bank-and-steps`；<br>- **Phase 1 实测对照门禁**：`guide.rs` 接入后使用当前可用模型实测 3 组代表用例（普通 HTTP / 纯 SSE / HTTP+gRPC 复合），对比「按需单卡注入」与「全协议合并注入」的实际 `prompt_tokens`、耗时与首轮编译通过率并留存记录。 |
| `FR-03` | **`manual_rag.rs` 职责收敛** | `backend/src/ai/manual_rag.rs` 仅索引和检索面向真人的中英文用户手册（`docs/user-manual.md` 与 `docs/user-manual.en.md`）；去除为迎合旧版 AI 规则硬拼的内部口径段落，保留 `ManualCitationHit` 结构（`anchor` / `title` / `locale` / `excerpt`）、中英文双语匹配与同义词组（`TERM_GROUPS`），确保助手回答"在哪配 / 怎么用"时给出真实可读的摘要与准确锚点。 |
| `FR-04` | **中英文用户手册内容重构与瘦身** | 重写并同步中英文 `docs/user-manual.md` 与 `docs/user-manual.en.md`：<br>1. **逻辑四分组导航**：<br>   - **快速开始与常见菜谱**：术语速览、3 分钟跑通首个 Mock、常见场景菜谱（8~10 个）；<br>   - **核心使用**：工作台、接口与多响应模板、匹配条件与算子、响应头、模板语法与变量、动态函数速览、试一试与联调透传、多协议支持、调用日志排查；<br>   - **AI 助手用法**：能帮我做什么、怎么向 AI 提好需求、方案确认与人工接力配合方式、操作权限与常见疑问（剔除全部内部算法/去重上限/版本代号描述）；<br>   - **团队协作与运维**：项目管理、成员权限、数据银行与资源库、导入导出、审计与还原、账户与授权、系统设置与命令行契约校验。<br>2. **清除误导与冗余**：删除手写 93 语种与 288 方法 Faker 全表（改为高频 15~20 个示例 + 引导使用编辑器函数库面板 / 12 语种说明）；删除"表达式是 Python 语法"等历史表述；修正快速上手示例中的 `\|\|` 为合法语法（如 `${default(request.query.who, 'world')}`）；<br>3. **渐进写作格式**：核心小节遵循「一句话作用 → 3 步操作 → 最小示例」，细节规则与边界坑收进 `<details><summary>进阶说明 / 注意事项</summary>...</details>`；<br>4. **锚点 `100%` 兼容**：所有已有页面 `?` 静态/动态 `anchor`、AI 问答常用锚点及 `manualSlug.ts` 中的 `ANCHOR_ALIASES` 映射必须继续命中对应章节标题的 `（anchor-slug）`。 |
| `FR-05` | **活模板代码块（`live-template`）交互预览** | 约定纯标准 Markdown 向下兼容的围栏标记：<br>- 代码块语言头使用 ```` ```json live-template ````（或 ```` ```text live-template ```` 用于纯文本响应）；可选在首行/前置 HTML 注释中声明精简预览上下文（如 `<!-- live-ctx: {"query":{"who":"alice"}} -->`，缺省为空请求上下文）；<br>- `ManualDrawer.vue` 渲染代码块后，识别 `live-template` 标记并挂载紧凑操作条：「复制」「试跑预览」「再次随机」（若文本含 `faker.` 或 `random_` / `uuid` 则高亮「再次随机」）；<br>- 点击「试跑预览 / 再次随机」时调用现有 `previewTemplate`（`POST /api/template/preview`），传入该块源码与声明的示例上下文（无上下文时传空请求 `{}`），在代码块下方就地展开渲染结果面板（含「收起结果」「复制结果」）；<br>- **关键约束**：内联试跑严格只读展示，**不修改**用户当前打开的 `ExampleEditor` 草稿，也不触发数据库写入。 |
| `FR-06` | **常见场景菜谱与「发给 AI 助手」直达** | 在用户手册「常见场景菜谱」及其他合适小节中提供 8~10 个覆盖高频诉求的菜谱（如：分页查询列表、按入参分多响应、模拟慢接口与错误码、跨接口单据关联、未命中透传录制、数据银行前置读写、SSE 流式对话、WebSocket 双向规则、gRPC 契约创建）；<br>- 提示词代码块采用标准 Markdown 围栏 ```` ```text ai-prompt ````，前端为其渲染「复制提示词」和「发给 AI 助手」两个动作按钮；<br>- 在 [frontend/src/stores/assistant.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/stores/assistant.ts) 新增 `openAssistantWithDraft(prompt: string)`（经 [AiAssistantDock.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/assistant/AiAssistantDock.vue) 消费）：<br>  1. 自动打开 AI 助手面板（若未开启则展开）；<br>  2. 若当前助手草稿框为空，直接填入提示词并聚焦输入框，**不自动提交**，方便用户按自身字段/路径微调后按发送；<br>  3. 若当前草稿框已有未发送文本，**弹窗让用户确认**，明确提供「替换草稿」「追加到末尾」「取消」三个选项，绝不静默覆盖。 |
| `FR-07` | **渐进折叠与目录分组导航** | - **正文折叠区样式与搜索联动**：为 `ManualDrawer.vue` 中的 `<details>` / `<summary>` 提供与当前 UI 一致的卡片化浅底边框样式；当用户在抽屉左侧输入搜索词并点击结果跳转到某个位于 `<details>` 内部的命中位置时，自动展开该 `<details>` 并滚动到可见区域；<br>- **目录一级分组导航**：在 [manualNav.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/utils/manualNav.ts) 与 `ManualDrawer.vue` 中支持基于文档结构或章节映射的四大分组标题（例如按固定章节分隔注释或文档分组头渲染轻量化分组标签），不改变原有 `h2 -> h3` 二级缩进、章节折叠记忆、悬停纯文本预览与拖拽调宽逻辑，确保现有 `manual-drawer-nav.test.mts` 保持通过并扩展分组测试。 |
| `FR-08` | **活示例引擎本地校验与守护测试联动** | - **新增手册代码真实渲染校验**：新增后端单测扫描中英文 `user-manual*.md` 中所有 `live-template` 代码块及其可选 `live-ctx` 上下文，逐个送入真实 `simmock-template` 引擎渲染，断言零语法错误、零 `template.undefined_variable` 报错（确保本地每次验证都能及时拦住失效示例）；并补充单测锁定 `docs/ai-guide/*.md` 字符预算上限与协议清单完整性；<br>- **守护测试同步清单**：明确逐一核查并更新以下绑定当前手册结构或文本的既有本地守护与 E2E 测试，确保只更新因"去 AI 化/瘦身"而有意的章节结构调整，不放宽产品契约判据：<br>  - `frontend/scripts/user-manual-i18n.test.mts`（中英标题与 slug 严格对齐 + 静态 `anchor=` 全可达）<br>  - `frontend/scripts/user-manual-markdown.test.mts`（渲染安全、表格横向滚动包裹、无残余未闭合标记）<br>  - `frontend/scripts/user-manual-vars-semantics.test.mts`（变量与 `default()` 兜底语义段对齐）<br>  - `frontend/scripts/manual-drawer-nav.test.mts`（目录树构建、分组、预览剥离 HTML/围栏、宽度边界）<br>  - `frontend/scripts/ai-assistant-task-focus.test.mts`、`ai-permissions-close-style.test.mts`、`match-ops.test.mts`、`multi-protocol-core.test.mts`、`system-settings-outbound.test.mts`、`glossary-bans.test.mts`<br>  - `scripts/audit_manual.py`（调整对内部 AI 段落的强匹配要求为同时校验 `docs/ai-guide/` + 用户手册核心锚点）<br>  - `backend/tests/ai_providers_and_assistant_e2e.rs`（`manual_rag` 引用锚点存在于精简后的中英文手册中） |
| `FR-09` | **外部 LLM / Agent 动态规范端点（`/llms.txt` 系列）** | 提供面向外部 Coding Agent（Cursor / Claude Code / Codex / OpenAPI 工具等）的只读规范端点，响应 `Content-Type: text/markdown; charset=utf-8`：<br>- `GET /llms.txt`：精简索引（遵循 `llmstxt.org` 约定），包含 SimMock 定位简介、最核心 5 条语法铁律、12 语种提示，以及 `/llms-full.txt` 和 5 份单卡直链；<br>- `GET /llms-full.txt`：由 `guide.rs` 实时动态拼装：**`template-syntax.md` + `simmock-core` 代码实时派生目录（遍历 `builtin_function_catalog()`、`EMBEDDED_LOCALES`、`faker` 方法清单）+ 4 张协议卡（`protocol-{graphql,sse,ws,grpc}.md`）**；内核增减函数/Faker 方法时零手写自动同步；<br>- `GET /llms/guides/{slug}.md`：仅白名单放行 `template-syntax`、`protocol-graphql`、`protocol-sse`、`protocol-ws`、`protocol-grpc`；其余内部名（如 `log-diagnosis`、`workflow-orchestration`、`data-bank-and-steps`）或路径穿越字符一律返回 `404`；<br>- 环境开关 `SIMMOCK_PUBLIC_LLMS_TXT`（默认 `true`；设为 `false` 时上述 3 个路由统一返回 `404` 以便高敏内网一键关闭）。 |
| `FR-10` | **`AGENTS.md` 无 CI 本地文档同步硬规约** | 鉴于本项目已停用 CI、全部校验由 Agent 在本地执行 DoD 门禁，必须同步更新 [simmock-server/AGENTS.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/AGENTS.md) 的「用户手册同步」章节（替换掉历史遗留的 `app/services/ai_knowledge.py` 陈旧描述），固化为强制执行条款：<br>1. **改动映射矩阵**：① 改模板函数 / Faker 方法 → 只改 `simmock-core`，函数目录与 `/llms-full.txt` 自动派生；② 改模板语法 / 多协议字段 / AI 约束 → 只改 `docs/ai-guide/*.md` 对应卡片（内置 AI 与 `/llms.txt` 同源复用）；③ 改页面交互 / 新增功能 / 改界面示例 → 同步更新 `docs/user-manual.md` 与 `docs/user-manual.en.md` 对应章节；<br>2. **本地必跑验证清单**：凡涉及上述任意改动，DoD 审验必跑后端手册/AI 指南单测（`guide` + `live-template` 真引擎校验）、前端手册测试集（`user-manual-i18n` / `markdown` / `vars-semantics` / `manual-drawer-nav`）及 `scripts/audit_manual.py`；仅改代码未同步对应文件或未附实测通过输出，DoD 判定为未完成。 |

### 4.1 桌面端交互规格（`simmock-desktop`，SimMock 五区工作台布局）

- 本期 `simmock-desktop` **不涉及代码修改**；
- `live-template`、`ai-prompt`、`live-ctx` HTML 注释及 `<details>` 折叠块均遵循**纯标准 CommonMark / GFM 向下兼容约定**：在尚未升级交互渲染器的桌面端或 GitHub Markdown 预览中，仍能正常渲染为清晰可读的代码块与折叠区，不出现专有 JSX 或失效语法，方便后续桌面端按相同协议复用。

### 4.2 服务端与团队协作规格（`simmock-server`）

- **页面入口与权限可见性**：所有已登录用户（含管理员、负责人、成员、访客）均可打开全局手册抽屉或页面 `?` 图标，阅读对应语言的用户手册并试跑纯模板 `live-template` 预览（无项目写操作）；
- **与 AI 助手权限衔接**：所有已登录用户点「发给 AI 助手」均可预填提示词草稿，但是否允许最终执行写项目/查数据源动作仍严格受现有 `user_ai_permissions` 门禁控制（无写权限时遵循现有只读提示，不绕过权限边界）；
- **动态函数与语种全表收口**：用户手册在动态数据章节明确引导用户点击模板编辑器的「函数库」查看全量函数与 12 语种 Faker 方法（由后端 `GET /api/template/functions` 和 `GET /api/template/faker/locales` 从 `simmock-core` 实时下发）。

### 4.3 CLI 行为规格（`simmock-cli`）

- 本期**不新增或变更**任何 `simmock-cli` 命令、参数与退出码。

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）

- 涉及 crate：`simmock-template`、`simmock-faker`（**仅作为运行时函数目录与引擎真源只读消费，本期零代码改动**）。
- `schemas/simmock-project.schema.json`、`contracts.ts`、Canonical Hash 与双向同步逻辑均**无变更**。

### 5.2 桌面端宿主与存储（`simmock-desktop`）

- 本期**零代码改动**；纯文本工作区、应用私有 SQLite (WAL) 与 OS 钥匙串凭据槽位均无变动。

### 5.3 服务端存储与接口（`simmock-server`）

- **PostgreSQL 表结构与 DDL 变动**：**无变动**（不新增表或列，`simmock_schema.sql` 无需修改）。
- **新增 / 调整资产与模块**：
  - 新增文档目录：`simmock-server/docs/ai-guide/`（内含专题 `.md` Playbook 文件）；
  - 新增后端模块：`simmock-server/backend/src/ai/guide.rs`（加载、缓存与按意图装配 AI Playbook）；
  - 调整 `Dockerfile`：`COPY docs/user-manual.md docs/user-manual.en.md /app/docs/` 补充复制 `docs/ai-guide/` 至 `/app/docs/ai-guide/`。
- **HTTP API 契约**（全部复用现有干净命名路由与外部规范只读端点，无破坏性变更）：
  - `GET /api/template/manual?lang=zh|en`：继续返回精简重构后的中/英文用户手册 Markdown，**不返回** `docs/ai-guide/` 内部规则；
  - `POST /api/template/preview`：供手册抽屉内 `live-template` 代码块按需发起只读试跑预览（传入 `template` + 示例请求上下文，不绑定真实敏感环境变量或外部数据源写动作）；
  - `GET /api/template/functions` & `GET /api/template/faker/locales`：继续提供全量函数与 12 语种 Faker 动态目录；
  - `GET /llms.txt`、`GET /llms-full.txt`、`GET /llms/guides/{slug}.md`：只读导出外部 LLM 规范（`text/markdown; charset=utf-8`），仅包含通用模板/协议卡与 `simmock-core` 动态目录，受 `SIMMOCK_PUBLIC_LLMS_TXT` 开关控制。

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **空值 / 非法代码 / 上下文缺失** | `live-template` 代码块未声明 `live-ctx`、或包含损坏 JSON、或渲染触发 `template.undefined_variable` | 未声明 `live-ctx` 时默认按空请求 `{}` 渲染；若渲染失败，后端返回结构化 200/422 校验错误，抽屉卡片内展示明确双语原因与建议，提供「收起/重试」而非弹窗报错或崩溃 |
| **草稿覆盖冲突** | 用户已经在 AI 助手输入框写了未发送消息，又点击手册菜谱里的「发给 AI 助手」 | 不得静默覆盖！弹窗让用户确认：「当前 AI 输入框已有未发送内容，请选择操作」，提供「替换草稿」「追加到末尾」「取消」三种选择 |
| **AI 未配置或无写权限** | 游客或尚未配置 AI 模型密钥的用户点击「发给 AI 助手」 | 仍可打开助手并预填草稿（方便复制或查看），面板内复用现有模型未配置提示/操作权限引导，不报错崩溃 |
| **旧 `?` 锚点 / 书签跳转** | 页面已有 `anchor="..."` 或用户收藏的旧章节链接 | 通过保留各章核心 `（slug）` 标记 + `manualSlug.ts` `ANCHOR_ALIASES` 兜底解析，精确滚动到目标章节；若未命中则平滑回退到手册顶部并提示（不白屏） |
| **折叠区搜索定位** | 搜索关键字命中位于 `<details>` 折叠块内部的标题或正文 | 点击搜索结果跳转时，自动将所属 `<details>` 的 `open` 属性置为 `true` 再执行滚动高亮 |
| **网络失败 / 预览超时** | 手册点击「试跑预览」时后端暂不可用或请求被用户关闭抽屉取消 | 抽屉关闭时立即通过 `AbortController` 取消在途请求；网络异常时在对应代码块下方展示可重试错误条，不影响手册其他章节阅读 |
| **Markdown 与交互块 XSS 防护** | 文档或预览返回结果中出现 `<script>`、事件属性或特殊 HTML 字符 | 沿用安全 Markdown 渲染配置与纯文本插值，所有按钮标签、`ai-prompt` 文本、`live-template` 返回结果统一走 DOM 安全文本渲染或转义输出，严禁拼接未转义 HTML |
| **外部 `/llms/guides` 非法访问** | 请求内部 slug（如 `log-diagnosis`、`workflow-orchestration`）、路径穿越 `../`，或环境变量 `SIMMOCK_PUBLIC_LLMS_TXT=false` | 严格白名单匹配 5 个对外安全 slug，其余任何路径、内部卡名称或关闭开关时统一返回标准 `404`（不泄露内部文件名或服务端工具说明） |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：用户手册与 `docs/ai-guide/*.md` 中涉及 Token、数据库密码、密钥等处全部使用安全占位符（如 `<API_TOKEN>`、`example-secret`）；手册内 `live-template` 调用 `POST /api/template/preview` 时**不传递**生产/测试项目下的敏感变量或凭据上下文。
- **`/llms.txt` 公开端点最小暴露面**：仅提供只读通用模板语法、12 语种/内置函数列表与 4 种协议数据结构，**绝不包含**服务端内部编排工具名、数据库表名、日志排查规则或任何租户/项目业务数据；支持 `SIMMOCK_PUBLIC_LLMS_TXT=false` 一键关闭。
- **权限与 RBAC 矩阵（`simmock-server`）**：
  - 平台管理员 / 项目负责人 / 项目管理员 / 成员 / 访客：均已认证可访问 `GET /api/template/manual` 与手册内纯模板 `POST /api/template/preview`；
  - 针对写操作能力：手册仅把示范提示词预填进 AI 助手输入框，实际规划与执行严格继续遵守用户账号的操作权限开关与项目成员 RBAC。
- **出站与防自循环安全**：手册 `live-template` 若包含模拟逻辑调用预览接口，继续由服务端 `ServerStrictPolicy` 兜底保护，禁止出站探测内网或云元数据地址。
- **性能与资源护栏**：
  - `docs/ai-guide/*.md` 通过 `include_str!` / `OnceLock` 在进程内仅解析一次，**零高频磁盘 IO**；
  - AI 对话与规划按意图动态拼接对应 Playbook，减少冗余提示词 Token 消耗（目标常见普通 HTTP 请求减少约 `40%+` 无关协议/日志规则注入）；
  - `ManualDrawer.vue` 中所有 `live-template` 预览采用**按需点击触发（Lazy Preview）**，打开抽屉时绝不自动批量并发调用 `/api/template/preview`。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T1`（不修改 `simmock-core` 模板引擎/匹配算法或数据库 DDL；改动集中在文档拆分、AI Playbook 意图装配、`compiler.rs` 提示词同源衔接、`/llms.txt` 只读导出及前端抽屉交互。按 `T1` 门禁执行独立对抗审阅 + 本地全量后端/前端实测 + 真实浏览器联调验收；不使用外部 CI）。
- **Golden Tests 说明**：不改动 `simmock-core/golden_tests/`（本期零修改 `simmock-core`）；在 `simmock-server` 侧新增手册 `live-template` 块真实引擎渲染测试作为本地文档回归基线。
- **端到端验收清单（全部本地实测）**：
  - [ ] **Phase 1（AI 指导手册抽离 + `/llms.txt` + 实测对照）**：`docs/ai-guide/`（5 张通用卡 + 3 张内部卡）与 `backend/src/ai/guide.rs` 落地，与 `compiler.rs::SIMMOCK_TEMPLATE_SYNTAX_GUIDE` 保持单一真源；`GET /llms.txt`、`GET /llms-full.txt`、`GET /llms/guides/{slug}.md` 实测通过（内部卡/非法 slug 与开关关闭返回 `404`）；`cargo clippy --all-targets -- -D warnings` 退出码 `0`；`cargo test -- --test-threads=1` 全绿；完成 3 用例模型对比实测（普通 HTTP / 纯 SSE / HTTP+gRPC）验证按需注入 Token 收益与通过率。
  - [ ] **Phase 2（真人用户手册重构 + 本地防腐烂门禁 + `AGENTS.md` 同步规约）**：中英文 `docs/user-manual.md` 与 `docs/user-manual.en.md` 完成四大分组瘦身重写（约 1,200~1,600 行，无过时 Python/93 语种 Faker 表/内部口径残留）；全部 `live-template` 块通过真实引擎渲染校验；`scripts/audit_manual.py` 及 `frontend/scripts/*.test.mts` 全绿；[simmock-server/AGENTS.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/AGENTS.md) 完成三层同步矩阵与本地必跑命令更新。
  - [ ] **Phase 3（交互升级与真实浏览器验收）**：`frontend` 执行 `vue-tsc --noEmit` 与 `npm run build` 全绿；启动真实 `:8000` 后端 + `:5173` 前端实测验证：
    1. 点击工作台/编辑器各 `?` 图标准确跳到对应重写章节；
    2. 在手册内点击任意 `live-template` 块的「试跑预览 / 再次随机」正确显示渲染 JSON，点「复制」正常；
    3. 搜索折叠区内容后点击结果自动展开对应 `<details>`；
    4. 点击菜谱的「发给 AI 助手」在空草稿下直接预填并聚焦，在已有草稿下正确弹出「替换 / 追加 / 取消」确认且不会自动发送；
    5. 向 AI 助手询问「如何配置前置步骤」仍正常检索用户手册并返回可点击锚点引用。

---

## 9. 依赖、风险与分阶段交付计划

### 9.1 分阶段交付计划

1. **阶段 1 — AI 指导手册拆分、后端按需装配、`/llms.txt` 与实测对照**：
   - 搭建 `docs/ai-guide/` 8 张专题卡（5 张通用层 + 3 张服务端内部层）+ `backend/src/ai/guide.rs` + `Dockerfile` 同步；
   - 改造 `compiler.rs`、`planner.rs`、`ai_assistant.rs` 按双信号按需调用 `guide.rs`，新增 `GET /llms.txt`、`GET /llms-full.txt`、`GET /llms/guides/{slug}.md` 路由；
   - 完成阶段单测、全量后端测试及 3 用例真实 LLM Token/一次通过率对照实测。
2. **阶段 2 — 中英文用户手册重构、活示例门禁与 `AGENTS.md` 同步落地**：
   - 依据新四分组信息架构重写 `docs/user-manual.md` 与 `docs/user-manual.en.md`，补齐 8~10 个带 `ai-prompt` 的场景菜谱与经验证的 `live-template` 代码块；
   - 落地手册 `live-template` 真实引擎本地校验单测，同步更新现有前端守护脚本、`scripts/audit_manual.py` 及 [simmock-server/AGENTS.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/AGENTS.md) 文档同步门禁。
3. **阶段 3 — 手册抽屉交互升级与端到端验收**：
   - 升级 [ManualDrawer.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/ManualDrawer.vue)、[manualNav.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/utils/manualNav.ts)、[assistant.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/stores/assistant.ts) 与 [AiAssistantDock.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/assistant/AiAssistantDock.vue) 及中英文 i18n 文案；
   - 完成全量类型检查、构建、守护测试及真实浏览器端到端联调闭环。

### 9.2 已知风险与缓解措施

- **风险 1：现有大量前端守护测试直接匹配 `user-manual.md` 原文段落或章节数**  
  *缓解*：在 Phase 2 动笔重写前先完整盘点全部引用 `user-manual*.md` 的 10 个脚本及后端 E2E 的具体断言点，区分「必须保留的功能/锚点契约」与「纯章节编号/旧文案依赖」，逐个对照更新并通过测试门禁。
- **风险 2：`ManualDrawer.vue` 中 `marked` HTML 输出后挂载按钮可能引入事件泄漏或搜索定位偏移**  
  *缓解*：使用统一的容器事件委托（或轻量渲染后挂载）处理 `live-template` / `ai-prompt` 按钮，所有异步预览绑定 `AbortController`，抽屉关闭时统一清理；定位前先同步展开祖先 `<details>` 再调用滚动。

### 9.3 已锁版决议记录（Locked Decisions）

1. **多协议 AI Playbook 组织粒度**：拆成 **4 个独立协议文件**（`protocol-graphql.md`、`protocol-sse.md`、`protocol-ws.md`、`protocol-grpc.md`）并配合「用户语义 + 探查/页面协议」双信号按需注入；Phase 1 完成后用当前模型做一次按需 vs 全量的真实 `prompt_tokens` 与一次通过率实测对照。
2. **外部 LLM 规范导出（`/llms.txt` 系列）**：本期一并交付 `GET /llms.txt`、`GET /llms-full.txt`、`GET /llms/guides/{slug}.md`（支持 `SIMMOCK_PUBLIC_LLMS_TXT` 开关），严格只导出通用模板语法、4 协议卡与 `simmock-core` 实时派生目录，不暴露服务端内部工作流/日志规则；`simmock-desktop` 未来不跨端调用服务端，需用时由 `simmock-core` 直接内置。
3. **已有草稿时「发给 AI 助手」交互**：采用**弹窗确认**（提供「替换草稿」「追加到末尾」「取消」），只预填草稿不自动提交。
4. **无 CI 环境下的长期文档同步机制**：不依赖 CI，将「三层唯一编辑点映射矩阵 + 本地必跑同步验证命令」写入 [simmock-server/AGENTS.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/AGENTS.md) 作为后续所有改动强制执行的 DoD 规范。
