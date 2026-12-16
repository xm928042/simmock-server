# 服务端 AI 助手编排引擎重建、架构升级与多协议支持产品需求文档（PRD）

> **功能标识**：`ai-assistant-orchestration-and-multiproto`  
> **创建日期**：`2026-12-16`  
> **状态**：`待评审`  
> **涉及仓库**：`simmock-server`（复用上游 `simmock-core` 既有契约与校验能力，零修改）  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

### 1.1 现网不可用根因与功能断层

经对当前 `simmock-server` 前后端源码与 PostgreSQL Schema 的逐行核查，团队协作台前端（[AiAssistantDock.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/assistant/AiAssistantDock.vue)、[TaskStepCard.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/assistant/TaskStepCard.vue)、[StepInputForm.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/assistant/StepInputForm.vue)）与用户手册 [user-manual.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.md#L3487-L3700) 仍保持完整的任务卡、大纲确认、人工检查点、页面协同与日志排查交互契约，但 Rust 后端目前仅实现了一个“状态机空壳 + 硬编码假规划器”，导致 AI 助手在生产使用中完全不可用：

1. **工作流规划未调用大模型，硬编码假步骤**：
   - [ai_workflows.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/ai_workflows.rs#L331-L365) 全文件未调用 `invoke_provider_completion`，无论用户输入任何需求（例如「创建一个项目」），均走 [workflow.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/workflow.rs#L1540-L1591) 的 `synthesize_default_plan_from_message` 硬编码返回 `step_1`（`create_api`，路径写死 `/ai-generated`）与 `step_2`（`create_example`），摘要写死 `"Generated 2-step workflow plan for: ..."`。
   - 确认大纲（`outline/confirm`）、按意见调整大纲（`outline/revise`）与驳回重排（`replan/run`）同样未接入大模型与只读探查，仅在原文本后拼接 `(Revised: ...)` 或 `[Replanned]`。
2. **提问被一律截留为假任务卡，普通问答、页面协同与日志排查断链**：
   - 前端提问默认先请求规划接口并期望后端执行意图路由（普通问答、手册查询、页面跳转、模板/SQL 生成、日志排查应返回 `task: null` 转流式问答）。当前后端一律落库 2 步假任务卡，使所有非写操作全部卡死在假审批界面。
   - [ai_assistant.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/ai_assistant.rs#L1275-L1356) 的流式对话仅拼接一句 30 字固定提示词，未注入用户权限范围内的项目/接口目录、`context` 托盘、`page_state`、选区 `selection`、`generation_hint`、手册检索引用或调用日志事实。
3. **前后端协议与真流式链路错位**：
   - `GET /api/ai/workflows/tasks`（[ai_workflows.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/ai_workflows.rs#L480-L537)）忽略了 `conversation_id` 查询参数，导致不同会话的任务摘要互相串扰。
   - 任务与步骤状态命名不一致（后端使用 `succeeded`、`awaiting_clarification`、`awaiting_reconcile`，而前端状态机识别 `completed`、`needs_clarification`、`awaiting_reconciliation`、`awaiting_checkpoint`）；步骤载荷缺少前端依赖的 `form`、`impact`、中文 `title`/`preview`/`rationale`；[http_app.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/http_app.rs#L1221-L1330) 也缺少 `checkpoints/{step_key}/continue` 与 `skip` 路由。
   - [http_app.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/http_app.rs#L353-L615) 将所有 `/api/ai/...` 路由收口于 `Response<Full<Bytes>>` 整包缓冲返回（先等上游完整响应再一次性拼装 SSE 帧），不仅首包延迟极高、无法实时推送规划阶段进度与心跳保活，长任务还极易触发 200 秒网关超时。
4. **多协议能力缺口**：
   - 网关与接口管理（[apis.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/apis.rs)、[examples.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/examples.rs)）及协作台工作区（[multi-protocol-workbench-ui.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/prd/2026-12-15-multi-protocol-workbench-ui.md)）已全面支持 `http`、`graphql`、`sse`、`websocket`、`grpc` 五种协议，但当前 AI 工具集、模板生成、预校验、`try_send` 试运行与步骤表单投影仍完全停留在单一 HTTP 形态。

### 1.2 历史框架架构审计结论（保留精华 vs 升级重构）

| 维度 | 历史框架设计与现状评估 | 架构裁决（保留 / 升级）与质量提升方案 |
| :--- | :--- | :--- |
| **安全与状态机基座** | 账号级 4 项 fail-closed 操作开关、项目 RBAC 硬门、删除强制 `per_action`、4 摘要审批绑定（防 TOCTOU）、作用域独占锁与 LIFO 撤回、撤销豁免权限开关 | **全面保留**：该状态机在安全隔离与副作用可逆性上设计严谨，绝不退化或绕过。 |
| **意图路由与首包延迟** | 旧版采用“先调 `plan` 接口 → 判定为问答/生成返回 `task: null` → 前端销毁占位气泡再调 `/stream`”的两次串行往返架构 | **升级为「确定性快路径 + 单流统一入口」**：导航、能力总览、无模型日志事实摘要等确定性意图零 LLM 规划开销；通用流式规划端到端支持在单次 SSE 通道内直接输出进展事件、问答正文或任务卡，消除冗余网络往返。 |
| **SSE 传输形态** | `http_app.rs` 全量缓冲 `Full<Bytes>` 后伪装 SSE 吐出，[provider.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/provider.rs#L465-L620) 无真流式透传 | **升级为基于 `BoxBody` 的真流式增量通道**：LLM `stream: true` 逐片解析与转发 Token；规划与大纲阶段实时推送阶段状态，并按 `15s` 周期输出 SSE 心跳注释帧（`: keepalive`），防网关与反向代理超时断连。 |
| **LLM 规划与探查模式** | 旧版易陷入单次盲写 JSON Prompt 幻觉，且容易在跨步骤引用、模板语法、多协议字段与上下文边界上出错 | **升级为「受控只读探查 + 强类型计划编译器」**：规划期允许最多 5 轮受 RBAC 约束的只读 Tool Calling（列出项目/接口/示例/数据源/资源库/变量），再由强类型计划编译器调用 `simmock-core` 校验模板 AST、匹配规则与多协议字段，不通过时携带结构化错误自动自修（最多 2 轮）。 |
| **写路径与重排驱动** | 旧版并存独立直连写动作与工作流任务卡两套写审批机制；且 `replan` 依赖客户端 `setInterval` 轮询驱动 `/replan/run` | **写路径统一收口 + 服务端异步驱动**：新发起的写操作一律走工作流任务卡（仅保留编辑器/数据银行弹窗内的轻量草稿写回卡片）；步骤驳回重排后由服务端后台异步任务推进重排计算并收敛为 `awaiting_plan_confirmation`，前端仅作只读状态监听。 |
| **步骤表单真源与多协议** | 后端驱动 `build_step_form` 单一真源防前后端漂移值得保留，但仅支持平铺 HTTP 字段 | **扩展结构化多协议表单投影**：在保持后端单一真源的前提下，新增 `sse_events` 帧序列、`ws_rules` 三段式规则、`grpc_spec` 绑定与 GraphQL 匹配条件的结构化只读摘要及 JSON Schema 受控编辑态。 |
| **试运行与多协议覆盖** | 仅支持 HTTP `try_send` | **升级全协议 `try_send` 引擎**：支持 HTTP、GraphQL、SSE（有界帧采集）、WebSocket（握手+首轮收发采集）与 gRPC（契约校验+标准 `grpcurl` 命令生成），并统一写入 `simmock_request_logs.ai_step_id / ai_actor` 与 `simmock_audit_logs.detail` 归因。 |
| **大模型适配健壮性** | [provider.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/provider.rs#L364-L462) 仅处理标准 `content`，未处理 DeepSeek 等模型的 `reasoning_content` / `<think>` 标签与非严格 JSON 输出 | **新增模型兼容适配层**：分离思考流与正文流；在 `json_mode` 不可用或返回 Markdown 代码块/尾部多余文本时执行确定性 JSON 提取与修复；对不支持 Function Calling 的模型自动降级为结构化 XML/JSON 工具调用协议。 |

### 1.3 目标用户与核心成功指标

- **目标用户**：
  - **开发者（Member+）**：通过自然语言快速初始化多协议项目、批量编排 HTTP/GraphQL/SSE/WebSocket/gRPC 接口与动态模板、在编辑器中选区改写并一键回填。
  - **测试工程师（Member / Viewer）**：通过自然语言发起多协议接口「试一试」验证匹配与模板渲染、按跨项目调用日志做 P95/P99 与错误归因排查。
  - **项目负责人 / 平台管理员（Owner / Admin / super_admin）**：在大纲确认、4 摘要审批、人工接力检查点与操作权限门禁下安全可控地使用 AI 能力并完成全链路审计追责。
- **可量化成功指标**：
  - 全链路 **100%** 恢复用户手册 §23 所承诺的问答、导航、多协议规划、编辑写回、试一试与调用日志排查能力；
  - 确定性快路径（导航、能力说明、无模型日志摘要）端到端响应 `< 300ms`；流式问答首包（TTFT）在真实模型流式透传下 `< 2s`；
  - 由计划编译器前置拦截 `simmock-template` / `simmock-matcher` / 多协议结构错误，使审批通过后的步骤执行失败率降至最低，并保证 **0 例**跨会话任务串扰、**0 例** Secret 明文泄露、**0 例**未授权写操作落库。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）

1. **真流式多模型兼容底座**：基于 `BoxBody` 实现 `/api/ai/...` 真流式 SSE 推送与 15 秒心跳保活；兼容 OpenAI Chat/Responses、DeepSeek 推理模型（`reasoning_content`）及非严格 Tool Calling 模型。
2. **意图快路径与智能工作流编排引擎**：实现快路径分流 + 受控只读探查代理（`<= 5` 轮）+ 强类型计划编译器（含 `simmock-core` 预校验与 `<= 2` 轮自修）；实现真两阶段大纲确认/修订与服务端异步重排；全面对齐前后端状态枚举、会话任务隔离、`form` 与 `impact` 投影。
3. **全协议工具集与人工接力闭环**：补全项目、目录、5 协议接口（`http` / `graphql` / `sse` / `websocket` / `grpc`）、响应示例（含前后置步骤、SSE 事件流、WS 规则、GraphQL 匹配、gRPC 规范）、项目变量、资源库 URL 登记、数据银行操作（含前端弹窗 `prefill` 代填）及多协议「试一试」；补齐 `checkpoints/{step_key}/continue|skip` 人工检查点（数据源配置、`.proto`/二进制资产上传）及日志/审计 AI 归因留痕。
4. **问答协同与手册导航**：实现中英文用户手册分段检索与 `citations` 锚点定位、自然语言 `navigate` 页面跳转、跨页面上下文托盘与 `context_missing` 缺失提醒、编辑器选区/多协议模板生成与数据银行 SQL + 推荐变量草稿写回。
5. **跨项目调用日志诊断引擎**：实现零幻觉确定性统计（24 小时默认窗口、14 天按天截断、成功率与 5xx 错误率、均/最大/P95/P99 最近秩延迟与样本数、UTC 小时桶、Top 10 IP 与 1000 去重上限、协议/状态码过滤、6 类异常证据归类含 504 上游超时 vs 502 连接失败、相邻窗口同比），支持未配置模型时返回事实摘要。

### 2.2 明确非目标（Non-Goals）

- **不修改 `simmock-core` 与 `simmock-desktop`**：本期不改动 `simmock-core` 任何 crate、Schema 或 100+ Golden Tests；不涉及桌面端变更。
- **不做 PostgreSQL DDL 迁移**：本期完全复用现有 Domain 6（19 张 AI 表）、`simmock_request_logs`（含 `protocol`、`ai_step_id`、`ai_actor`）与 `simmock_audit_logs`（通过 `detail` JSONB 承载 AI 归因字段），不新增或改动数据库表结构。
- **不引入 JS 沙箱**：严守零 JS 沙箱红线，前后置步骤与响应模板全线使用 `simmock-template` 原生语法与数据银行步骤。
- **AI 不代传本地二进制文件**：`.proto` 与二进制资源文件仍须用户在资源库上传，AI 通过人工检查点引导跳转并在用户完成后继续编排。
- **浏览器端不直接发起 HTTP/2 gRPC 二进制帧**：gRPC 类型的 `try_send` 执行服务端契约校验与匹配试算并返回标准 `grpcurl` 调试命令，不引入额外 gRPC-Web 转换层。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事

- **US-01（自然语言创建多协议项目与接口）**：作为 **开发者**，我希望输入「创建一个订单服务，包含一个 SSE 流式推送接口和一个 WebSocket 聊天接口」，AI 先探查已有项目避免重名，复杂跨模块请求先给出清晰的中文执行方案大纲供我微调或确认，随后生成含真实路径、`sse_events` / `ws_rules` 的可执行步骤卡并在我逐项或批量批准后落库。
- **US-02（人工接力检查点续编）**：作为 **开发者**，当我要求「建一个 gRPC 接口并挂载订单 proto，再配一个从 MySQL 查订单的数据银行操作」时，AI 先执行可执行步骤并在需要上传 `.proto` 或配置数据源处暂停为人工接力检查点，提供直达入口；我配置完点击「我已完成，继续」后，AI 自动重新探查新资源并补齐后续步骤。
- **US-03（安全预览、改完再批与驳回重排）**：作为 **项目负责人**，我希望在任务卡的「将执行 / 关键值 / 目标对象 / 影响范围」中清晰看到每一步将改动的协议字段，点「查看与修改」编辑表单后直接批准生效；发现方案不妥时点「说明问题」，AI 异步重排并展示新增/调整/保留对比供我确认或保留原计划。
- **US-04（问答、手册引用与页面跳转）**：作为 **新成员**，当我问「SSE 事件流模板怎么写」或「去系统设置」，助手流式给出基于手册原文的解答并附带可点击定位的手册锚点 `citations`，或直接执行 `navigate` 跳转页面；即使尚未配置大模型，跳转与能力说明依然可用。
- **US-05（页面协同生成与选区写回）**：作为 **接口测试工程师**，当我在 SSE 响应模板编辑页选中一段内容并让 AI 生成 3 帧带 `${faker.*}` 的事件流时，可通过补充示例浮层附带期望格式，AI 生成经 `simmock-core` 校验通过的模板并给出「应用到编辑器 / 应用并试跑 / 应用并保存」或数据银行「填入表单 / 填入并试跑 / 添加推荐变量」操作。
- **US-06（多协议试一试与全链路日志/审计排查）**：作为 **测试工程师**，我可以让 AI 对刚创建的 HTTP/GraphQL/SSE/WebSocket 接口发起试运行并看到真实响应与流式帧回显（日志标注「AI 助手 + 用户名」），也可随时问「最近 24 小时哪个协议 504 最多，P95 延迟是多少」，获得有证据支撑的故障归因报告。

### 3.2 端到端业务流程与编排架构

```mermaid
flowchart TD
    In["用户输入 + context + page_state + image_ids"] --> Fast{"确定性快路径判定"}
    Fast -->|"导航意图 / 能力总览"| DirectOut["零模型开销：返回 navigate 或能力清单"]
    Fast -->|"无可用模型且为日志排查"| LogFact["确定性日志聚合：返回无模型事实摘要"]
    Fast -->|"需进入 AI 编排或问答"| Stream["开启 BoxBody 真流式 SSE + 15s 心跳"]
    Stream --> Route{"LLM 意图分流"}
    Route -->|"手册问答 / 通用解答"| QnA["注入手册段落 + 上下文 + 实时流式输出 + citations"]
    Route -->|"日志排查"| LogDiag["确定性聚合日志指标与异常归类 -> LLM 解读"]
    Route -->|"页面模板 / SQL 生成"| GenCard["结合选区与补充示例 -> 校验语法 -> 输出写回草稿卡"]
    Route -->|"写操作 / 多步编排 / 试一试"| PermCheck{"4 项操作权限与 RBAC 预检"}
    PermCheck -->|"未授权"| PermDeny["返回人工操作指引 + permission_denied 卡片"]
    PermCheck -->|"授权通过"| Probe["受控只读探查代理 (<= 5 轮, RBAC 隔离)"]
    Probe --> Compile["强类型计划编译器 + simmock-core 校验 (<= 2 轮自修)"]
    Compile --> Complexity{"简单单域 vs 复杂/跨模块/含人工配合"}
    Complexity -->|"复杂或含人工环节"| Outline["状态 awaiting_outline：等待确认或修订大纲"]
    Outline -->|"确认大纲"| StepsReady
    Complexity -->|"简单单域"| StepsReady["状态 awaiting_approval / needs_clarification"]
    StepsReady --> Gate{"4 摘要审批门 / 人工检查点"}
    Gate -->|"人工检查点"| Checkpoint["awaiting_checkpoint -> continue/skip 后自动复探查"]
    Checkpoint --> StepsReady
    Gate -->|"批准执行"| Exec["Effect Scope 独占锁执行 (含多协议 try_send 与双向归因)"]
    Gate -->|"驳回说明问题"| Replan["状态 replanning -> 服务端异步生成新提案待确认"]
    Exec -->|"需要撤回"| Undo["按 scope_epoch LIFO 撤回并恢复快照"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 真流式多模型兼容层 | 1. 在 [http_app.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/http_app.rs) 为流式 AI 端点提供基于 `BoxBody` 的真正流式响应通道，不再整包缓冲后才发送首帧。<br>2. 在 [provider.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/provider.rs) 新增真正流式请求执行器，向上游传递 `"stream": true`，使用边收边解帧的增量 SSE 解析器实时转发文本增量，并在上游等待或长规划期间每 `15s` 发射 `: keepalive\n\n` 心跳帧。<br>3. 兼容主流开源/商业推理模型（如 DeepSeek、Qwen、OpenAI Responses）：识别 `delta.reasoning_content` 与 `<think>...</think>`，在规划与 JSON 抽取时剥离思考标签，在对话流中按需透传或安全收口，绝不阻塞 JSON 编译器。<br>4. JSON 提取容错器支持剥离 Markdown 围栏（` ```json `）、前后解释性废话与常见尾逗号；Tool Calling 支持动态检测，若模型返回不支持 `tools` 错误则自动降级为结构化文本工具协议重试一次。 |
| `FR-02` | 统一意图路由与低延迟快路径 | 1. **零模型快路径**：前端与后端同源对齐 `NAV_ROUTES` / `NAV_VERBS`、能力总览与无模型日志诊断规则；命中确定性导航（无附图）直接返回 `navigate`；带图导航明确拦截并提示不支持附带图片；无模型配置时命中日志查询直接返回确定性事实摘要。<br>2. **统一路由判定**：进入 LLM 编排前先基于上下文、权限与用户消息进行精准意图分类（`answer` / `generate` / `execute` / `write`），明确区分“咨询怎么配 SSE”与“帮我创建一个 SSE 接口”。<br>3. **消除双请求冗余**：单次提问若前端先走 `/api/ai/workflows/plan/stream`，对明确可直接在规划响应收敛的边界提示（`boundary`）、权限拒绝对话（`permission_denied`）或轻量问答结果直接给出收敛态；对需逐字流式输出的问答与生成任务清晰透传分流信号，并保留前端既有 `generation` 补充示例浮层协议兼容。 |
| `FR-03` | 受控只读探查代理与强类型计划编译器 | 1. **只读探查工具集**（最多 `5` 轮，受当前用户 RBAC 与项目可见性严格约束）：`list_accessible_projects`、`get_project_overview`（含目录、5 协议接口摘要与变量列表）、`get_api_detail`（含 `grpc_spec`、前后置步骤与示例列表）、`list_project_datasources`（仅返回名称、类型、id，绝不返回密码或连接串）、`list_project_assets`（过滤 `.proto` 等文件清单）、`list_bank_operations`、`get_session_created_resources`（追踪本会话之前已建但尚未关闭的存活资源，支撑「在刚才建的接口上新增响应」原地更新）。<br>2. **强类型计划编译器**：大模型输出的每一步必须编译为受严格校验的强类型工具指令；引用校验强拦截上下文之外的实体（例外：当前停留页面的接口/模板及其直接引用的上游自动视为合法上下文，允许使用 `$ref:<step_key>.output.<field>`）。<br>3. **编译前预校验与自动自修（最多 `2` 轮）**：编译阶段即调用 `simmock-core` 校验所有模板语法（`simmock_template`）、匹配条件运算符（`simmock_matcher`）、只读 SQL 词法门禁（`validate_sql_access`）、SSE 延迟上限（`0..=30000ms`）、WS Base64/规则结构与 gRPC 路径格式；若任一项失败，将精准错误喂回 LLM 自动修复后再落库步骤。 |
| `FR-04` | 真两阶段大纲确认、修订与服务端异步重排 | 1. **两阶段分流判定**：简单单域单步或极低风险写请求（且无人工检查点）直接跳过大纲确认进入 `awaiting_approval`（或 `needs_clarification`）；涉及跨模块、批量创建/修改（`>= 2` 个资源域或 `>= 3` 步）或包含人工配合项的请求进入 `awaiting_outline`，由 LLM 生成中文结构化大纲（`goal`、`summary`、`can_auto_steps`、`manual_checkpoints`、`assumptions`、`questions`）。<br>2. **大纲确认与按意见调整**：`POST .../outline/confirm/stream` 基于锁定大纲与用户补充条件编译为详细步骤（支持流式推送进度阶段并保持 `15s` 心跳）；`POST .../outline/revise/stream` 将用户 `feedback` 注入上下文由 LLM 真实重算大纲并记录 `user_feedback_history`。<br>3. **服务端异步驳回重排**：用户提交 `steps/{step_key}/reject` 后任务进入 `replanning` 并在后端后台 `tokio::spawn` 异步任务中调用 LLM 结合 `succeeded` 已执行步骤快照生成新提案 `proposed_plan_json`（标记 `新增 / 调整 / 保留` 变更集及删除风险提示）并切换状态待确认；前端保留触发 `/replan/run` 的幂等兼容（若已在计算或已完成直接返回最新状态，避免重复触发与死循环轮询）。 |
| `FR-05` | 前后端任务状态机与协议全量对齐 | 1. **会话任务严格隔离**：`GET /api/ai/workflows/tasks` 支持并优先按 `?conversation_id=...` 过滤任务列表，仅返回当前会话归属的任务（无该参数时仍按用户隔离）。<br>2. **状态枚举全量对齐**：任务状态对齐前端契约 `awaiting_outline`、`needs_clarification`、`awaiting_approval`、`awaiting_checkpoint`、`running`、`paused`、`replanning`、`awaiting_plan_confirmation`、`awaiting_reconciliation`、`completed`、`failed`、`cancelled`、`cancelling`、`cancelled_with_effect`；步骤状态对齐 `pending`、`awaiting_approval`、`waiting_manual`、`running`、`completed`、`skipped`、`blocked`、`failed`、`cancelled`。<br>3. **步骤富文本与结构投影**：每个步骤返回中文自然语言 `title`（同步写入 `plan.steps[].title`、`preview`、`rationale`）、`form`（含 `fields`、`key_values`、`targets`）及 `impact`（目标名称、关联数量、引用该接口/示例的前后置步骤 `references`）；禁止向普通用户直接暴露 `step_1` 或 `create_api` 等内部标识作为标题。 |
| `FR-06` | 全量写工具集与 5 协议完整契约 | 扩充 [workflow.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/ai/workflow.rs) 工具执行集与逆向 Undo 逻辑，全部纳入 4 摘要审批、Effect Scope 锁与 `snapshot_before/after` 撤回：<br>1. **项目与目录**：`create_project`、`update_project`、`delete_project`（按权限）、`create_directory`、`update_directory`、`delete_directory`。<br>2. **多协议接口**：`create_api`、`update_api`、`delete_api`——完整支持 `protocol`（`http`/`graphql`/`sse`/`websocket`/`grpc`）、`method`、`path`（gRPC 遵循 `normalize_api_path` 不强制补 `/`）、`match_type`、`priority`、`pre_steps`、`post_steps`、`assertions` 与 `grpc_spec`（`proto_asset_key`、`service`、`method_name`、`call_type`、`use_reflection`）。<br>3. **多协议响应示例**：`create_example`、`update_example`、`delete_example`——完整支持 `match_headers`、`match_query`、`match_body`、`match_mode`、`match_path_params`、`pre_steps`、`status_code`、`response_headers`、`response_body`、`response_format`、`delay_strategy`、`response_delay`、`delay_min`/`delay_max`、`is_default`、**`sse_events`（帧数组：`event`/`id`/`delay_ms`/`data`）**与 **`ws_rules`（`on_connect`/`on_message`/`interval_push`）**；支持按协议自动设置合理默认值（如 GraphQL 默认 `POST` 与 `{"data":{},"errors":[]}`，SSE 默认 `GET` 与有效帧序列，WS 默认 `GET` 与 `ws_rules`，gRPC 默认 `POST` 与 `grpc-status` 头）。<br>4. **变量、资源链接与数据银行**：`upsert_project_variable` / `delete_project_variable`、`register_asset_url`（仅登记 `http(s)://` 外部资源引用，不抓取远端字节）、`create_bank_operation` / `update_bank_operation` / `delete_bank_operation`（含 `datasource_id`、`sql_text` 只读校验、`timeout_ms`、`max_rows`、`capture_rules`、`description`）。<br>5. **试运行**：`try_send`（详见 `FR-09`）。 |
| `FR-07` | 多协议步骤表单与可视化摘要 | 1. 后端统一构建 `V2StepForm`（`tool`、`fields`、`key_values`、`targets`），确保“用户看到/修改的字段”与“实际执行载荷”100% 同源，前端不维护第二份字段表。<br>2. 对 `sse_events`、`ws_rules`、`grpc_spec`、`pre_steps`、`match_body` 等结构化多协议字段：`key_values` 与 `targets` 使用人类可读中文摘要展示（如「SSE 帧数：3 帧」「WS 规则：建连 1 帧 / 消息规则 2 条」「数据源：{名称}」而非裸 UUID）；详情面板编辑态提供结构化校验与折叠 `code` 视图。<br>3. 对 `create_bank_operation` / `update_bank_operation`：`fields` 始终包含 `name`、`datasource_id`（附项目可选数据源列表 `{value, label}`，无数据源时返回空 options 并在卡片层阻止批准）、`sql_text`（`readonly_code` / `code`）、`timeout_ms`、`max_rows`，确保批准前可读性与数据银行弹窗代填闭环。 |
| `FR-08` | 人工接力检查点闭环 | 1. 当规划包含平台未授权 AI 直接写入的环节（例如 `configure_datasource` 配置数据库连接数据源、`upload_asset` 上传 `.proto` 契约或本地二进制资源、`external_setup`、`manual_verify`），编排器自动插入 `waiting_manual` 检查点并关联前端跳链动作类型。<br>2. 前置可执行步骤完成后，任务自动进入 `awaiting_checkpoint` 并在 `allowed_actions` 暴露 `checkpoint_continue`（与可选 `checkpoint_skip`）。<br>3. 新增路由 `POST .../checkpoints/{step_key}/continue` 与 `.../skip`：点击「我已完成，继续」时，后端重新探查项目最新的数据源与资源库（包含新上传的 `.proto` 文件或新配的数据源），结合用户补充 `note` 调用 LLM 续编后续待定步骤并绑定新资源 ID；点击「跳过此步继续」时将检查点置为 `skipped` 并评估跳过不依赖该前置条件的其余步骤。 |
| `FR-09` | 多协议「试一试（`try_send`）」与日志/审计 AI 归因 | 1. **进程内受控执行**：`try_send` 步骤批准后，后端在 `ServerStrictPolicy` 约束下进程内直接调用 Mock 网关调度逻辑（禁止绕过出站策略或硬编码自循环漏洞），按协议适配：<br>   - `http` / `graphql`：执行完整前置步骤、模板渲染与网关匹配，返回状态码、响应头与响应体摘要；<br>   - `sse`：启动流式请求并在有界上限内（最多 `50` 帧或 `10s` 总窗口，单帧延迟受 `30,000ms` 约束）采集事件帧序列回显；<br>   - `websocket`：进程内完成 WebSocket 规则握手与 `on_connect` / 可选测试消息 `on_message` 采集（有界窗口 `<= 5s`、`<= 20` 帧）；<br>   - `grpc`：校验项目 `.proto` 资产与 `grpc_spec` 契约完整性，执行匹配干跑并返回标准可复制的 `grpcurl -plaintext` 命令及预期响应结构。<br>2. **双渠道 AI 归因留痕**：<br>   - 网关调用日志：`try_send` 写入 `simmock_request_logs` 时显式填充 `ai_step_id = <step.id>` 与 `ai_actor = <发起用户名>`（与前端 [LogListView.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/views/LogListView.vue#L273-L280) 和 [LogDetailDrawer.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/LogDetailDrawer.vue#L22-L24) 契约对齐）。<br>   - 审计日志：所有由 AI 工作流执行的增删改均在 `simmock_audit_logs.detail` 写入 `ai_step_id` 与 `ai_actor`，并在 [audit.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/audit.rs) 列表/详情响应中顶层投影 `ai_step_id` 与 `ai_actor`，使审计页与项目设置审计表直接显示「AI 助手」标记，无需改动 DDL。 |
| `FR-10` | 权限门禁与拒绝降级 | 1. 严格执行个人 4 项操作开关（`allow_create`、`allow_update`、`allow_delete`、`allow_datasource_query`，默认全 `false`）+ 项目角色（`Member+` 可写、`Viewer` 仅读与发起 `try_send` 试运行），`super_admin` 不豁免账号级开关，删除类工具强制 `per_action` 逐项审批。<br>2. 在规划期检测到目标步骤所需开关关闭时：若整轮全被权限阻塞且无需建任务，返回详细人工操作指引 + `permission_denied` 动作数组，让用户看到「需要开启操作权限 / 去开启」并完整落库历史恢复；若部分步骤受阻而允许建任务卡，则在步骤摘要给出权限拒绝提示，开启权限后可直接重试该步骤。<br>3. `undo` 撤回操作不校验操作权限开关，只校验用户与项目归属、Effect Scope `epoch` 一致性与目标版本未漂移。 |
| `FR-11` | 手册检索引用与自然语言导航 | 1. **手册检索**：后端内嵌或受控加载中英文用户手册（[user-manual.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.md) 与 [user-manual.en.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.en.md)）按节切分的锚点索引；当问答涉及平台语法、Faker、模板、多协议配置、权限或操作步骤时，检索 Top-K 相关小节注入 Prompt，并在 `done.citations` 返回 `[{ anchor, title, snippet }]`（同步写入 `simmock_ai_messages.meta.citations` 供历史恢复）。<br>2. **页面跳转**：识别「打开审计」「去设置」「看项目列表」等意图时，返回 `navigate: { route_name, label, params? }` 并阻断带图导航请求。 |
| `FR-12` | 页面上下文、选区与编辑器/数据银行写回协同 | 1. 解析并利用前端传入的 `context`（`project_id`、`items` 含当前接口/页面/弹窗条目）、`page_state`（含 `kind`、当前模板正文的 `selection` 选区起止与文本、样例请求/响应、当前数据银行操作字段）与 `generation_hint`。<br>2. 对比 `context` 与模型实际用到的实体，返回 `plan.targets`、`plan.context_usage` 徽标与 `context_missing`（含 `kind="asset"` 触发本地素材上传引导卡）；严格遵守选区提示原则（注入“尽量只改选中区域”约束但不做服务端破坏性切片）。<br>3. 当处于编辑器或数据银行操作弹窗页面桥且请求为生成响应模板（涵盖 HTTP JSON/文本、GraphQL 响应、SSE 事件流 YAML/JSON 帧、WebSocket 规则）或生成 SQL 时：规划先探测输出 `generation` 预路由（供前端弹补充示例浮层），流式完成后在 `done.action` 输出页面写回动作卡（响应模板给出建议正文 + 校验状态；SQL 操作给出经过数据源只读校验的 SQL 与 `recommended_vars` 推荐变量），支持数据银行写操作批准后在当前弹窗打开时走 `prefill` 代填回执。 |
| `FR-13` | 调用日志聚合分析与异常排查引擎 | 在后端构建纯 Rust 确定性调用日志分析引擎（严禁靠大模型猜数字）：<br>1. **权限与时间范围**：跨当前用户有权查看的项目聚合（或按用户明确指定的当前项目/接口收窄），默认最近 `24` 小时；按天统计上限 `14` 天（超出截断并明确声明）。<br>2. **核心指标**：总调用量、成功率、5xx 错误率、平均延迟、最大延迟、**最近秩法计算的 P95 / P99 延迟与有效样本数**（无样本时明确声明无法计算，绝不拿 `0` 或平均值冒充）；按服务端 UTC 自然日与 UTC 小时汇总（跨日说明累计口径）。<br>3. **维度切片与归因**：支持按 `protocol`（`http`/`graphql`/`sse`/`websocket`/`grpc`）与状态码（如 `401`/`500`/`504`/`4xx`/`5xx`）过滤；统计 Top 10 客户端 IP（优先取受信任代理链解析结果，声明去重上限 `1000` 个及可伪造线索属性）；将异常精确归为 **6+ 类证据分类**（未匹配到接口、执行失败、上游依赖失败区分 `504 X-Mock-Fallback: timeout` 超时与 `502` 连接失败、示例配置的状态码、未记录失败规则的状态码、慢请求等），给出每类计数、占比、Top 3 集中接口及与紧邻上一等长窗口的环比/新出现异常变化（上窗 0 调用时不计算倍数）。<br>4. **无模型降级**：未配置可用 AI 模型时，仍通过 SSE 直接流式输出结构化事实摘要。 |
| `FR-14` | 前端协同升级与守卫兼容 | 1. 保持既有前端面板体验、瑞士图纸双主题与全部既有用户习惯；同步补齐与修复 `aiAssistantV2.ts` / `AiAssistantDock.vue` / `TaskStepCard.vue` / `StepInputForm.vue` 中的多协议字段渲染（SSE 帧列表、WS 规则摘要、gRPC 契约展示）、服务端异步重排状态收敛、`cancel` 取消流与后台任务同步取消。<br>2. 若因消除双请求或状态名对齐微调前端交互逻辑，必须同步更新并保证 `simmock-server/frontend/scripts/` 中所有活跃 AI 守卫脚本全绿。 |

### 4.1 桌面端交互规格（`simmock-desktop`）
- 本期不涉及桌面端变更。

### 4.2 服务端与团队协作规格（`simmock-server`）
- **权限可见性与多租户隔离**：
  - 所有 AI 会话、任务、步骤、授权与图片严格按 `user_id` 私有隔离（除管理员查看全局用量汇总外，任何用户不可查看他人会话、任务或个人 AI Key）；
  - 任务绑定的所有项目探查与写操作受实时项目成员角色校验；一旦用户在任务审批期间被降级为 `Viewer` 或移出项目，执行前 4 摘要重检立即拦截。
- **并发控制与幂等性**：
  - 维持行级悲观锁（`SELECT ... FOR UPDATE`）与任务乐观并发版本号（`revision`）；
  - 服务端异步 `replan` 任务使用原子状态转移抢占执行权，防止并发重复重排覆盖 `proposed_plan_json`；
  - 客户端流断开（用户点击「停止」或关闭页面）时，问答生成在后台已完整算出则照常入库历史；规划阶段支持通过任务取消释放资源。
- **审计与日志归因**：
  - 写步骤通过 `record_audit_log` 写入 `detail.ai_step_id` 与 `detail.ai_actor`；`try_send` 写入 `simmock_request_logs` 的 `ai_step_id` 与 `ai_actor`。

### 4.3 CLI 行为规格（`simmock-cli`）
- 本期不涉及 CLI 变更。

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）
- 本期 **零修改** `simmock-core` 代码与 `schemas/simmock-project.schema.json`。
- `simmock-server` 直接复用 `simmock-core` 既有能力完成编译期校验与执行期驱动：
  - **协议模型**（`simmock-protocol`）：`ProtocolKind`、`GrpcMethodSpec`、`SseEventSpec`、`WsRulesSpec`、`ExampleStub`、`canonical_sha256`；
  - **模板与 Faker 校验**（`simmock-template`、`simmock-faker`）：模板 AST 解析、内置函数签名与 `$set`/`$if`/`$switch`/`repeat()` 指令静态校验；
  - **匹配规则与只读 SQL 门禁**（`simmock-matcher`、`simmock-runner`）：运算符校验、`validate_sql_access(..., false)` 词法级防写检查、`RunnerHttpClient` + `ServerStrictPolicy` 出站防护。

### 5.2 桌面端宿主与存储（`simmock-desktop`）
- 本期无变更。

### 5.3 服务端存储与接口（`simmock-server`）

- **PostgreSQL DDL 变动**：**零 DDL 变动**。完整复用 [simmock_schema.sql](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/simmock_schema.sql) 现有表结构：
  - Domain 6 全量 19 张表（`simmock_ai_configs`、`simmock_user_ai_permissions`、`simmock_ai_conversations`、`simmock_ai_messages`、`simmock_ai_images`、`simmock_ai_workflow_tasks`、`simmock_ai_workflow_steps`、`simmock_ai_workflow_plan_history`、`simmock_ai_workflow_approval_records`、`simmock_ai_workflow_effect_scopes`、`simmock_ai_workflow_effects`、`simmock_ai_workflow_effect_generations` 等）；
  - Domain 5 `simmock_request_logs`（已含 `protocol`、`ai_step_id`、`ai_actor`）；
  - Domain 1 `simmock_audit_logs`（通过 `detail` JSONB 存储 `ai_step_id` / `ai_actor` 并在审计查询路由投影为响应字段）。

- **HTTP / SSE API 路由契约（干净无版本前缀）**：

| 路由 | 方法 | 契约说明与本轮补齐/修复要点 |
| :--- | :--- | :--- |
| `/api/ai/assistant/stream` | `POST` | **真流式 `BoxBody` SSE**：支持 `reasoning`（可选）、`open`、`delta`、`done`（含 `citations`、`navigate`、`action`、`usage`、`budget`）、`error`；注入手册检索、页面上下文/选区、多协议模板/SQL 生成与确定性日志排查引擎。 |
| `/api/ai/workflows/plan` & `/plan/stream` | `POST` | **真流式 `BoxBody` SSE + LLM 编排**：接入意图路由、权限裁剪、只读探查、强类型编译校验与两阶段大纲判定；推送阶段事件（探查/拆解/校验/复核）与 `15s` 心跳；返回 `task`（含 `outline`/`steps`/`form`/`impact`）或 `task: null`（携带 `boundary`/`permission_denied`/`generation`/`context_missing`）。 |
| `/api/ai/workflows/tasks` | `GET` | **修复会话隔离**：支持 `?conversation_id=` 与 `?project_ref=` 精准过滤，返回按前端状态枚举对齐的完整任务对象。 |
| `/api/ai/workflows/tasks/{task_id}/outline/confirm` & `/confirm/stream` | `POST` | **真流式 LLM 编译**：基于大纲 + 可选 `feedback` 调用模型生成可执行多协议步骤与 `simmock-core` 校验，状态推进为 `awaiting_approval` / `needs_clarification`。 |
| `/api/ai/workflows/tasks/{task_id}/outline/revise` & `/revise/stream` | `POST` | **真流式大纲修订**：将用户 `feedback` 传入 LLM 修订大纲步骤、人工检查点与默认约定，推进乐观锁 `revision`。 |
| `/api/ai/workflows/tasks/{task_id}/checkpoints/{step_key}/continue` | `POST` | **新增路由**：用户完成外部配置（数据源 / `.proto` 上传）后触发，自动重探查项目新资源并调用 LLM 续编后续待定步骤。 |
| `/api/ai/workflows/tasks/{task_id}/checkpoints/{step_key}/skip` | `POST` | **新增路由**：将人工检查点置为 `skipped`，评估并放行不依赖该前置条件的可执行步骤。 |
| `/api/ai/workflows/tasks/{task_id}/steps/{step_key}/reject` & `/replan/run` | `POST` | `reject` 置状态为 `replanning` 并派发服务端后台异步重排任务；`replan/run` 幂等返回重排结果或等待完成，最终收敛为 `awaiting_plan_confirmation`（供 `replan/confirm` / `replan/reject`）。 |
| `/api/ai/workflows/tasks/{task_id}/steps/{step_key}/approve` & `/run` | `POST` | 延续 4-Digest 审批与 Effect Scope 独占锁；扩展执行 5 协议完整工具集与多协议 `try_send`，并记录日志与审计 AI 归因。 |
| `/api/audit-logs` & `/api/projects/{project_ref}/audit-logs` | `GET` | 在序列化 DTO 中投影 `detail.ai_step_id` 与 `detail.ai_actor`，与 `simmock_audit_logs` 既有前端表格徽标对齐。 |

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **LLM 返回非法结构 / 推理标签混入** | DeepSeek 等模型在 JSON 外输出 `<think>` 或 Markdown 围栏、缺字段或无效 `$ref` | 剥离思考块并提取修复 JSON；强类型编译器拦截无效工具/字段并自动触发最多 `2` 轮带精确错误信息的 LLM 自修；仍失败则返回结构化 `422/502` 双语提示，不生成损坏任务。 |
| **模型不支持 Tool Calling / json_mode** | 某些第三方 OpenAI 兼容网关拒绝 `tools` 或 `response_format: json_object` | 自动降级为结构化文本工具协议重试；上游仍返回 `4xx/5xx` 时透传脱敏后的可读报错。 |
| **客户端中途点击停止或断连** | 规划流式途中取消请求、或在问答生成中取消 | 问答生成若已算完则记入历史；规划 SSE 断开立即中止上游等待，不残留半截脏步骤；工作流任务可通过 `cancel` 正确收敛。 |
| **跨会话任务串扰** | 同一用户在同一项目下连续开多个会话（如截图场景） | `GET /api/ai/workflows/tasks?conversation_id=...` 严格隔离；无 `conversation_id` 的全局查询仅作历史兼容，前端摘要条只渲染当前会话任务。 |
| **多协议字段超限与格式错误** | AI 生成或用户编辑 `sse_events.delay_ms > 30000`、WS `binary` 帧含无效 `base64:`、`grpc` 缺有效 `.proto` 资产 | 编译期与表单提交期强制限制延迟 `0..=30000`、校验 Base64；gRPC 无 `.proto` 允许保存草稿但会在规划/试运行提示先通过人工检查点上传 `.proto`。 |
| **项目无数据源时审批数据银行步骤** | 项目内无可用数据源，或任务审批期间数据源被删除 | 步骤表单 `datasource_id` 选项为空，卡片展示「项目还没有数据源，请先在项目设置中添加」并阻止批准；执行前 4 摘要重检拦截失效引用。 |
| **审批期间操作权限或项目角色被收回** | 批准后、执行前用户关闭了 `allow_create` 或被降级为 `Viewer` | `run` 阶段 4 摘要权限快照摘要重检失败，明确提示权限已变更需重新确认（或因权限不足阻塞），绝不越权写入。 |
| **人工检查点外部资源仍未配好** | 用户未实际创建数据源/上传 `.proto` 就点「我已完成，继续」 | 重探查后未发现所需资源，保持检查点待处理态或给出明确缺漏提示，不盲目推进会失败的步骤。 |
| **跨项目日志查询无样本 / 无基线 / 无模型** | 查询 P95 延迟但窗口内 0 条延迟样本；上一对比窗口 0 调用；用户未配任何模型 | P95/P99 明确声明「无样本无法计算」；环比明确说明「上一窗口无调用记录，不计算倍数」；无模型时流式输出确定性事实摘要而非报错阻塞。 |
| **上下文窗口超限与图片配额校验** | 对话历史过长或非视觉模型带图提问 | 严格按 `trim_chat_history_to_budget` 裁剪历史并在 `budget` 中标明；非视觉模型带图在写库前即拦截（`400`），避免产生孤儿消息。 |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：
  - AI 供应商 Key 维持 HKDF + AES-256-GCM 密文存储；上游报错、SSE 流内容、结构化日志、只读探查工具输出与步骤 `form` 均经 `scrub_text_with_secret_values` 脱敏。
  - 只读探查工具 `list_project_datasources` 严禁向 LLM Prompt 注入任何数据库连接串、用户名、密码或环境变量中的 Secret 键值。
- **权限与 RBAC 矩阵**：
  - 所有 `/api/ai/...` 路由强制拒绝 `smp_` 项目服务令牌（`403`）。
  - 4 项用户开关（`allow_create`、`allow_update`、`allow_delete`、`allow_datasource_query`）默认全关，所有用户（含 `super_admin`）一视同仁；项目写操作同步校验 `Member+`（创建/修改/删除）与 `Viewer+`（只读查询与发起 `try_send` 试运行）。
  - 删除工具恒为 `per_action`（不可会话预授权、不可批量自动批准）。
- **出站与防自循环安全**：
  - 调用外部大模型一律走 `RunnerHttpClient` + `ServerStrictPolicy`（拦截内网、回环、云元数据与 DNS 重绑定）。
  - `try_send` 工具进程内直接分发至网关本地处理函数，遵循网关既有 `OutboundPolicy` 与 `MAX_GATEWAY_DELAY_MS`（`30,000ms`）硬上限，不构造环回外部请求绕过安全门。
- **性能与资源护栏**：
  - **探查与自修有界**：只读探查 `<= 5` 轮，计划自修 `<= 2` 轮，单次探查列表默认分页截断（如接口列表上限 `100` 条、示例每接口上限 `20` 条），防止超大项目撑爆上下文窗口。
  - **流式内存与超时**：`BoxBody` SSE 通道增量吐片，避免大文本在服务端二次整包拼接；每 `15s` 发射 `: keepalive` 保活，总请求看门狗上调或采用活跃流式空闲超时管理（避免长规划/多轮工具调用被固定 `200s` 整包超时误杀）。
  - **`try_send` 有界采集**：SSE 试运行最多采集 `50` 帧或 `10s`；WebSocket 试运行最多 `5s` 或 `20` 帧，超限自动截断收尾并提示。
  - **日志分析护栏**：默认 `24h`、按天最多 `14` 天，客户端 IP 去重统计上限 `1000` 个，数据库聚合尽量通过 PostgreSQL SQL 聚合（`COUNT` / `PERCENTILE_DISC` / `date_trunc`）下推执行，避免把百万行日志拉入 Rust 内存。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T2`（涉及 AI 编排判定层、4 摘要与 RBAC 安全边界、出站策略、多协议网关 `try_send`、日志与审计真实数据流及前端守卫门禁）。按 [AGENTS.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/AGENTS.md) 门禁执行独立对抗审阅（3～5 轮止损，清零 P0/P1/P2）与全量自动化验证。
- **Golden Tests 增量用例**：本期不修改 `simmock-core`，保持 `simmock-core/golden_tests/` 现有 100+ 用例 100% 原样全绿。
- **端到端验收清单**：
  - [ ] **Rust 后端 E2E（Mock 多协议/推理大模型 + 真实 PostgreSQL 16）**：
    - 真流式 `BoxBody` SSE 首包与 `15s` 心跳、DeepSeek `reasoning_content` 剥离与 Tool Calling 降级实测通过；
    - 意图分流（快路径导航/能力总览/问答/模板生成/日志诊断/多步编排）、只读探查（含会话新建资源追踪）、`simmock-core` 校验自修、两阶段大纲确认/修订与服务端异步重排实测通过；
    - 全量 5 协议工具（`http`/`graphql`/`sse`/`websocket`/`grpc`）创建、更新、4 摘要审批、Effect Scope LIFO 撤回、`checkpoints/{step_key}/continue|skip` 实测通过；
    - 多协议 `try_send` 与 `simmock_request_logs` / `simmock_audit_logs` AI 归因留痕实测通过；
    - 跨项目调用日志聚合引擎（UTC 分日/分时、最近秩 P95/P99、Top IP、6 类异常归因含 504 vs 502、相邻窗口对比、无模型降级）实测通过；
    - `cargo check --all-targets --locked --offline`、`cargo clippy --all-targets -- -D warnings`、`cargo test -- --test-threads=1` 全绿。
  - [ ] **前端构建与守卫验证**：
    - `vue-tsc --noEmit`、`npm run build`、全量 `npm test`（`node scripts/run-all-guards.mjs`）全绿。
  - [ ] **真实浏览器联调实测（唯一入口 `http://localhost:5173`）**：
    - 复现用户原截图场景「创建一个项目」及多协议接口创建（GraphQL/SSE/WS/gRPC），验证大纲确认、步骤表单编辑、审批执行、手工检查点续编、页面自动刷新与草稿保护、试一试与日志/审计「AI 助手」徽标全部可用；
    - 验证普通问答附带手册 `citations` 跳转、页面 `navigate`、编辑器选区生成写回、数据银行弹窗 `prefill` + 推荐变量与日志异常排查对话。
  - [ ] **文档同步**：
    - 同步核查并更新 [user-manual.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.md) 与 [user-manual.en.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.en.md) 中涉及多协议 AI 编排与新交互细节的段落。

---

## 9. 依赖、风险与拓扑交付计划

### 9.1 拓扑交付计划（4 阶段渐进交付）

1. **Phase 1 — 编排底座与多协议核心闭环（立即可用基线）**：
   - 完成 `http_app.rs` `BoxBody` 真流式 SSE + 15s 心跳、`provider.rs` 流式/推理模型/Tool Calling 兼容层；
   - 实现意图路由与快路径、只读探查代理（`<= 5` 轮）、强类型计划编译器（含 `simmock-core` 预校验与 `<= 2` 轮自修）、真两阶段大纲确认/修订与服务端异步重排；
   - 补齐 `conversation_id` 任务隔离、状态枚举对齐、中文标题/表单/影响范围投影，以及项目/目录/5 协议接口与示例工具集，打通核心「对话 → 规划 → 审批 → 落库」闭环。
2. **Phase 2 — 全量工具、人工检查点、多协议 `try_send` 与双通道归因**：
   - 补全变量、资源 URL、数据银行 CRUD（含弹窗 `prefill` 对齐）；
   - 新增 `checkpoints/{step_key}/continue|skip` 路由与数据源/`.proto` 重探查续编；
   - 实现 5 协议 `try_send` 进程内试运行，并打通 `simmock_request_logs` 与 `simmock_audit_logs` 的 AI 归因留痕与审计 DTO 投影。
3. **Phase 3 — 问答协同、手册引用、页面跳转与编辑器写回**：
   - 实现中英文用户手册分段检索与 `citations`、自然语言 `navigate` 跳转；
   - 接入 `context` 托盘、`context_missing`、选区 `selection`、`generation_hint` 浮层及多协议模板/SQL 生成写回与推荐变量卡片；
   - 同步更新前端 `TaskStepCard.vue` / `StepInputForm.vue` / `AiAssistantDock.vue` 多协议字段呈现与所有相关守卫脚本。
4. **Phase 4 — 调用日志聚合诊断引擎与全量验收交付**：
   - 实现跨项目调用日志分析与 6+ 类异常证据归因引擎（含无模型降级摘要）；
   - 完成中英文手册同步、3～5 轮独立对抗审修、全量后端/前端自动化测试与 `http://localhost:5173` 真实浏览器端到端验收。

### 9.2 已知风险与缓解措施

- **模型能力差异风险**：不同用户在个人/系统配置中挂载的模型（如 `deepseek-v4.1-flash`、小参数开源模型、标准 GPT 模型）对 JSON Schema 与 Tool Calling 遵守度差异较大。
  - **缓解**：通过强类型计划编译器 + JSON 容错剥离 + 2 轮精确错误反馈自修 + Tool Calling 自动文本降级兜底，不把模型稳定性寄托在“一次生成完美 JSON”上。
- **前端守卫脚本耦合风险**：`simmock-server/frontend/scripts/` 中存在大量针对 AI 助手文案、状态枚举与组件结构的静态/纯函数守卫。
  - **缓解**：凡修改前端状态机或消息协议时，先核查对应 `.test.mts` 守卫脚本并同步更新断言，确保 `run-all-guards.mjs` 全绿。
- **单文件复杂度膨胀风险**：当前 `ai_workflows.rs` 已达 2,760 行、`AiAssistantDock.vue` 达 2,412 行。
  - **缓解**：将新增 Rust 模块按职责拆分为独立子模块（`backend/src/ai/planner.rs`、`probe.rs`、`compiler.rs`、`forms.rs`、`manual_rag.rs`、`log_analyzer.rs`、`try_send.rs`、`stream.rs`），严禁继续向单一文件堆叠代码。

### 9.3 待评审确认项（Open Questions）

1. **交付节奏确认**：是否同意按上述 **4 个阶段（Phase 1 → Phase 4）顺序推进、逐阶段验证通过后合入**，优先在 Phase 1 立即解除「创建项目 / 多协议接口不可用」的阻塞？
2. **老版本直连写动作去留**：本 PRD 建议将写操作统一收口到「工作流任务卡（支持简单单域自动跳过大纲直接进入步骤审批）」，仅保留编辑器/数据银行弹窗内的轻量草稿写回卡片，不再恢复老版本独立平行的第二套直连写动作体系——是否同意该架构精简？
3. **无模型配置时的降级边界**：除已明确的「页面导航、能力总览、调用日志事实摘要」外，是否还有其他确定性查询需要在未配模型时放行？
