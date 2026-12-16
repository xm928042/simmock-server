# AI 助手编排引擎 Phase 1 实施计划

> **For agentic workers:** 本计划用于指导编码代理按批次落地 Phase 1（真流式多模型底座、只读探查、多协议强类型编译、LLM 工作流编排、5 协议核心工具、前后端协议对齐与端到端测试）。每批完成后由主控代理审计 diff 并运行验证门禁。

**Goal:** 彻底替换 `simmock-server` 中硬编码的假规划器和伪 SSE 通道，落地真流式多模型兼容层、快路径意图分流、受控只读探查代理、`simmock-core` 预校验自修编译器、真两阶段大纲/重排、5 协议核心工具与前后端状态/表单/会话隔离对齐，使 AI 助手恢复可用并支持多协议。

**Architecture:** 在 `backend/src/ai/` 下按单一职责拆分 `stream.rs`、`probe.rs`、`compiler.rs`、`planner.rs`、`forms.rs`，复用 `simmock-core` 的 `SseClient`、`TemplateEngine`、`StubCandidate`/`MatchMode`、`validate_sql_access` 与 `ProtocolKind`/`GrpcMethodSpec`/`SseEventSpec`/`WsRulesSpec`。`http_app.rs` 在真实 TCP 请求入口将流式 AI 端点直连 `BoxBody` 零缓冲增量通道，同时保持 `SimMockHttpService`（`Full<Bytes>`）兼容既有测试集。

**Tech Stack:** Rust (`hyper 1`, `http-body-util::StreamBody`, `tokio::sync::mpsc`, `sqlx 0.8`, `serde_json`, `simmock-template`, `simmock-matcher`, `simmock-protocol`, `simmock-runner`) + PostgreSQL 16。

**Spec:** [2026-12-16-ai-assistant-orchestration-and-multiproto.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/prd/2026-12-16-ai-assistant-orchestration-and-multiproto.md)

## Global Constraints

- **零范围外修改**：严禁修改 `simmock-core/`、`simmock-desktop/`、`simmock_schema.sql` 或 `backend/migrations/`。
- **零新外部依赖**：严禁在 `backend/Cargo.toml` 新增 crate。
- **安全与编译红线**：遵守 `#![forbid(unsafe_code)]`，`cargo clippy --all-targets -- -D warnings` 必须 0 警告；所有错误信息与进度提示使用清晰简体中文/双语 `ServerError`。
- **命名红线**：严禁在新增模块、结构体、函数、路由、文档中引入 `v1`/`v2`/`v3` 版本后缀。
- **不自动 commit**：所有改动留在工作区，由主控代理完成审核与全量测试后再统一处理。
- **测试数据库**：使用运行中的测试库 `SIMMOCK_TEST_DB_URL="postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test"`。

## Review Focus

1. **流式超时与内存泄漏**：SSE 生产者必须随 `mpsc::Sender` 关闭或客户端断连（`tx.send(...).await.is_err()`）立即终止 15s 心跳任务与上游流式请求，防止后台悬空任务。
2. **多模型兼容边界**：DeepSeek 等推理模型返回 `delta.reasoning_content` / `<think>...</think>` 或 Markdown 围栏包裹的 JSON、或不支持 `tools` / `response_format` 时必须平滑降级与抽取，不得报 `ai_upstream_invalid`。
3. **只读探查 Secret 零泄露**：`probe.rs` 的 `list_project_datasources` 与 `get_project_overview` 绝不能返回数据源密码、连接串或 `is_secret = true` 的变量明文。
4. **状态枚举与既有测试兼容性**：统一使用前端契约状态名（步骤 `completed`、任务 `needs_clarification`/`awaiting_reconciliation`/`awaiting_plan_confirmation`），同步更新 `ai_workflow_engine_e2e.rs` 对应枚举断言，不得放宽任何 TOCTOU、4-Digest、Scope Epoch 或 LIFO Undo 安全断言。
5. **非 LLM 显式步骤测试兼容**：当 `POST /api/ai/workflows/plan` 显式传入 `steps` 数组时直接编译校验这些确定性步骤，确保状态机自动化测试稳定可重复。

---

## Batch 1A: 真 `BoxBody` SSE 流式通道与多模型兼容层

### Task 1A.1: 新建 `backend/src/ai/stream.rs`
- **Files:**
  - Create: `backend/src/ai/stream.rs`
  - Modify: `backend/src/ai/mod.rs`（导出 `pub mod stream;`）
- **Interfaces:**
  - `pub struct SseFrameSender`（包装 `mpsc::Sender<Result<hyper::body::Frame<Bytes>, Infallible>>`）
  - `pub async fn send_event(&self, event: &str, data: &Value) -> bool`（`false` 表示对端已断开）
  - `pub async fn send_keepalive(&self) -> bool`（发送 `b": keepalive\n\n"`）
  - `pub fn spawn_sse_stream<F, Fut>(producer: F) -> Response<BoxBody>`：
    - 建立有界 `mpsc::channel(64)`；
    - 启动 15s 心跳循环（通过 `tokio::select!` 在任务完成通知或通道关闭时退出）；
    - 返回 `Response<BoxBody>`，Header 包含 `Content-Type: text/event-stream; charset=utf-8`、`Cache-Control: no-cache`、`X-Accel-Buffering: no`。
  - `pub async fn collect_box_body_to_full(resp: Response<BoxBody>) -> Response<Full<Bytes>>`（供 `SimMockHttpService` Tower 兼容路径复用同一套处理器）。

### Task 1A.2: 升级 `backend/src/ai/provider.rs` 流式与推理模型兼容能力
- **Files:**
  - Modify: `backend/src/ai/provider.rs`
- **Interfaces:**
  - `pub struct ProviderStreamChunk { pub delta: Option<String>, pub reasoning: Option<String> }`
  - `pub fn strip_thinking_blocks(raw: &str) -> String`（移除 `<think>...</think>` 段）
  - `pub fn extract_json_value(raw: &str) -> Result<Value, ServerError>`（剥离思考段、提取 Markdown 围栏或平衡 `{...}`/`[...]`、容错清理对象/数组尾逗号）
  - `pub async fn invoke_provider_stream(...) -> Result<ProviderCompletionOutput, ServerError>`：
    - 发送 `"stream": true`（对 `openai_chat` 发送 `stream_options: { include_usage: true }`，若上游返回 400/422 提示未知字段则自动不带 `stream_options` 重试一次）；
    - 复用 `simmock_runner::SseClient::from_http_client(http_client).execute_streaming(sse_req, Some(sse_tx))`（`max_events: Some(100_000)`，`max_response_bytes: Some(8 * 1024 * 1024)`）；
    - 增量提取 `choices[0].delta.content`、`choices[0].delta.reasoning_content` 与 `response.output_text.delta`，经 `scrub_ai_secrets` 脱敏后发送 `ProviderStreamChunk`；
    - 若上游不支持流式直接返回非 2xx 或纯 JSON，自动回退 `invoke_provider_completion` 并在成功时发出文本块。
  - `pub async fn invoke_provider_messages(...) -> Result<ProviderJsonOrToolOutput, ServerError>`：
    - 支持多轮对话消息数组与可选 `tools: Option<&[Value]>`；
    - 若上游不支持 `tools` 或 `response_format` 返回 400/422，自动降级为纯文本结构化提示重试一次。

### Task 1A.3: 升级 `backend/src/http_app.rs` 与 `backend/src/routers/ai_assistant.rs` 真流式分发
- **Files:**
  - Modify: `backend/src/http_app.rs`
  - Modify: `backend/src/routers/ai_assistant.rs`
- **Behavior:**
  - 在 `handle_incoming_request` 中，于调用 `SimMockHttpService::dispatch_parts` 之前，识别 4 条流式 AI 路由直接分发至 `BoxBody` 异步流式处理器（附带 `x-request-id` 头与审计日志，取消整包 `200s` 硬截断超时，由供应商 `timeout_s` 与心跳/取消语义控制）：
    - `POST /api/ai/assistant/stream`
    - `POST /api/ai/workflows/plan/stream`
    - `POST /api/ai/workflows/tasks/{task_id}/outline/confirm/stream`
    - `POST /api/ai/workflows/tasks/{task_id}/outline/revise/stream`
  - `SimMockHttpService::dispatch_parts` 针对这 4 条路径复用相同的流式逻辑并通过 `collect_box_body_to_full` 转为 `Response<Full<Bytes>>`，保证已有测试与真实流式完全同源。
  - `ai_assistant::stream_assistant_chat_stream`：先原子落库会话、用户消息与图片绑定，随后在 `spawn_sse_stream` 中先发 `open`，再通过 `invoke_provider_stream` 逐块下发 `delta` 事件，最后落库 `assistant` 消息、调用 `record_ai_usage` 并下发 `done`（含 `conversation_id`、`model`、`budget`、`usage`）。

---

## Batch 1B: 只读探查、多协议编译、LLM 编排器与 5 协议工具/表单对齐

### Task 1B.1: 新建 `backend/src/ai/probe.rs`
- **Files:**
  - Create: `backend/src/ai/probe.rs`
- **Interfaces:**
  - `pub enum FastPathIntent { Navigate { route_name: &'static str, label_zh: &'static str, label_en: &'static str }, CapabilityOverview, CallLogHint, None }`
  - `pub fn classify_fast_path(message: &str) -> FastPathIntent`（与前端 `assistantIntents.ts` 的 `NAV_ROUTES`/`NAV_VERBS` 及能力总览/日志规则对齐）
  - 只读探查函数（全部受 `authorize_project_access(..., ProjectRole::Viewer)` 约束，严禁返回 Secret）：
    - `list_accessible_projects`
    - `get_project_overview`
    - `get_api_detail`
    - `list_project_datasources`（仅 `id`, `name`, `db_type`）
    - `list_project_assets`（仅 `id`, `name`, `mime`, `filename`, `is_proto`）
    - `list_bank_operations`
    - `get_session_created_resources`（查询同会话已完成工作流步骤产出的项目/目录/接口/示例）
  - `pub fn probe_tool_schemas() -> Vec<Value>` & `pub async fn execute_probe_tool(...) -> Result<Value, String>`。

### Task 1B.2: 新建 `backend/src/ai/compiler.rs`
- **Files:**
  - Create: `backend/src/ai/compiler.rs`
- **Interfaces:**
  - `pub struct CompileIssue { pub step_key: Option<String>, pub field: String, pub message_zh: String, pub message_en: String }`
  - `pub struct CompiledStepMeta { pub step_key: String, pub title: String, pub preview: String, pub rationale: String }`
  - `pub fn compile_and_validate_steps(steps: &[PlannedStepInput], meta: &[CompiledStepMeta]) -> Result<(), Vec<CompileIssue>>`：
    - 校验 `tool_name` 在 `VALID_WORKFLOW_TOOLS` 内；
    - 校验 `protocol` 合法性（`http`/`graphql`/`sse`/`websocket`/`grpc`）及各协议字段：
      - `create_api`/`update_api`：使用 `routers::apis::validate_api_path` 校验路径，校验 `grpc_spec`（`service`/`method_name`/`call_type`）；
      - `create_example`/`update_example`：校验 `status_code`（`100..=599`）、使用 `simmock_template::TemplateEngine` 对含 `${...}`/`$if`/`$set`/`$switch`/`$raw` 的 `response_body` 做预校验、校验 `sse_events` 数组（每帧 `delay_ms <= 30_000` 与 `data` 模板语法）、校验 `ws_rules`（`on_connect`/`on_message`/`interval_push`、`delay_ms <= 30_000`、`interval_ms` `10..=30_000`、`base64:` 合法性与模板语法）、使用 `simmock_matcher` 校验 `match_headers`/`match_query`/`match_body`/`match_path_params`；
      - `create_bank_operation`：使用 `simmock_runner::validate_sql_access(&sql, false)` 校验只读 SQL；
    - 校验 DAG 无环与 `$ref:<step_key>.output.<field>` 前向引用合法性。

### Task 1B.3: 升级 `backend/src/ai/workflow.rs` 状态对齐、权限矩阵与 5 协议执行工具
- **Files:**
  - Modify: `backend/src/ai/workflow.rs`
- **Changes:**
  - **状态枚举全量对齐前端**：
    - 步骤状态：`succeeded` -> `completed`；保留 `pending`、`awaiting_approval`、`waiting_manual`、`running`、`completed`、`skipped`、`blocked`、`failed`、`cancelled`。
    - 任务状态：`awaiting_clarification` -> `needs_clarification`，`awaiting_reconcile` -> `awaiting_reconciliation`；支持 `awaiting_outline`、`needs_clarification`、`awaiting_approval`、`awaiting_checkpoint`、`running`、`paused`、`replanning`、`awaiting_plan_confirmation`、`awaiting_reconciliation`、`completed`、`failed`、`cancelled`、`cancelling`、`cancelled_with_effect`。
  - **`compute_allowed_actions` 修复**：
    - `awaiting_approval`：允许 `approve`、`reject`、`edit`、`cancel`（可执行时允许 `run`；不在此状态暴露 `pause`）；
    - `running`/`queued`：允许 `run`、`pause`、`cancel`；
    - `failed`/`blocked`：存在失败/阻塞步骤时允许 `retry`、`edit`、`reject`、`cancel`；
    - `awaiting_plan_confirmation`（以及含 `proposed_plan_json` 的 `replanning`）：允许 `replan_confirm`、`replan_reject`、`cancel`；
    - `awaiting_checkpoint`：允许 `checkpoint_continue`、`checkpoint_skip`、`cancel`。
  - **工具集扩展（Phase 1 核心写工具 + 逆向 Undo + Live Snapshot）**：
    - `create_project`（写入 `simmock_projects` + `simmock_project_members` owner；允许任务级 `project_id: None` 且下游步骤用 `$ref:step_1.output.project_id`）、`update_project`、`delete_project`（`per_action`）；
    - `create_directory`、`update_directory`、`delete_directory`；
    - `create_api`、`update_api`、`delete_api`（全字段：`protocol`, `method`, `path`, `match_type`, `priority`, `name`, `description`, `pre_steps`, `post_steps`, `grpc_spec`, `assertions`, `canonical_hash`）；
    - `create_example`、`update_example`、`delete_example`（全字段：`match_headers`, `match_query`, `match_body`, `match_mode`, `match_path_params`, `pre_steps`, `status_code`, `response_headers`, `response_body`, `response_format`, `response_delay`, `delay_strategy`, `delay_min`, `delay_max`, `is_default`, `sse_events`, `ws_rules`）；
    - `create_bank_operation`（支持 `timeout_ms`, `max_rows`, `description`, `capture_rules`）。
  - 注意：`create_api` / `create_example` / `create_directory` / `create_bank_operation` 必须支持在单一步骤输入中通过 `$ref:step_x.output.project_id` 动态绑定新建项目！

### Task 1B.4: 新建 `backend/src/ai/forms.rs` 与 `backend/src/ai/planner.rs`
- **Files:**
  - Create: `backend/src/ai/forms.rs`
  - Create: `backend/src/ai/planner.rs`
  - Modify: `backend/src/ai/mod.rs`（导出 `compiler`, `forms`, `planner`, `probe`, `stream`）
- **Behavior:**
  - `forms.rs`：
    - `build_step_form(pool, project_id, step, plan_step_meta) -> Value`：按工具与协议生成前端 `V2StepForm`（`tool`, `fields`, `key_values`, `targets`）；`create_bank_operation` 提供项目数据源下拉选项（无数据源时返回空 `options`）；`sse_events` / `ws_rules` / `grpc_spec` 在 `key_values` 提供中文可读摘要，在 `fields` 提供可编辑/可折叠 `code` 字段。
    - `compute_step_impact(pool, project_id, step) -> Option<Value>`：为更新/删除步骤查询真实目标名称与前置/后置引用关系。
  - `planner.rs`：
    - 实现 `orchestrate_workflow_plan(...)`：快路径拦截 → 权限检查与裁剪 → 有界只读探查（`<= 5` 轮）→ LLM 规划与两阶段大纲判定（`>= 3` 步、跨资源域或含人工检查点出中文 `outline`，简单单域直出步骤）→ `compiler.rs` 校验 + 最多 `2` 轮精确自修。
    - 实现 `compile_outline_with_llm(...)`、`revise_outline_with_llm(...)`、`replan_task_with_llm(...)`（绝不写死 `step_1`/`Generated 2-step...`，保留 `completed` 步骤不改动，产出 `new`/`changed`/`kept` 变更集）。
    - 全程向可选 `SseFrameSender` 推送中文阶段进度（如「正在查看项目与数据源…」「正在拆解执行方案…」「正在校验响应模板与协议参数…」）。

---

## Batch 1C: 路由器接线、异步重排、状态机兼容与 E2E 全量验证

### Task 1C.1: 改造 `backend/src/routers/ai_workflows.rs`
- **Files:**
  - Modify: `backend/src/routers/ai_workflows.rs`
- **Changes:**
  - `PlanWorkflowRequest` 兼容前端字段：`selected_config_id`, `locale`, `image_ids`, `page_state`, `orchestrate`。
  - `list_workflow_tasks`：支持 `?conversation_id=`（校验 UUID）精确过滤，彻底杜绝跨会话串扰。
  - `create_workflow_task_internal`：仅当显式传入 `body.steps` 时走确定性步骤构建；否则调用 `planner::orchestrate_workflow_plan`。当判定为 `FallbackToChat`（如快路径问答/导航/全权限拒绝）时，返回 `task: null` + 对应 `boundary`/`permission_denied`/`permission_message`/`generation`/`kind`（同步写入必要的权限拒绝历史消息，避免前端吞掉或错乱）。
  - `assemble_task_payload`：为所有 `awaiting_approval` 步骤实时计算并补齐非空 `approval_digest`（调用 `compute_step_four_digests`），同步挂载 `form`、`impact` 与对齐 `plan.steps[]` 富元信息（`step_id`, `tool`, `title`, `preview`, `rationale`）。
  - `confirm_outline_internal` & `revise_outline_internal`：真流式调用 `planner::compile_outline_with_llm` 与 `planner::revise_outline_with_llm`（保留显式 `steps` 测试任务向后兼容）。
  - `reject_workflow_step`：切为 `replanning` 后立即派发后台 `tokio::spawn` 异步重排任务推进至 `awaiting_plan_confirmation`；`run_replan` 保持幂等兼容（已完成则直接返回当前任务）。
  - `plan_workflow_stream`、`confirm_outline_stream`、`revise_outline_stream` 返回 `Response<BoxBody>` 真流式 SSE。

### Task 1C.2: 更新并扩充 E2E 测试
- **Files:**
  - Modify: `backend/tests/ai_workflow_engine_e2e.rs`
  - Modify: `backend/tests/ai_providers_and_assistant_e2e.rs`
- **Tests:**
  - 对齐既有状态机断言（`completed`、`needs_clarification`、`awaiting_reconciliation`、`awaiting_plan_confirmation`），**保留全部安全/并发/4-Digest/TOCTOU/LIFO Undo 测试语义**。
  - 基于本地 Mock OpenAI/DeepSeek SSE 服务 + 真实 PostgreSQL 16 新增 Phase 1 E2E 用例：
    1. 真流式 `POST /api/ai/assistant/stream`（含 DeepSeek `reasoning_content` 剥离与增量 `delta`）；
    2. 快路径意图路由（导航/能力总览零 LLM 调用返回 `task: null`）；
    3. LLM 编排「创建一个项目 + 5 协议接口（HTTP/GraphQL/SSE/WebSocket/gRPC）」：验证中文大纲、大纲修订、大纲确认、非空 `approval_digest`、`form`/`impact`、跨步骤 `$ref:step_1.output.project_id` 审批执行与 LIFO 撤回；
    4. `GET /api/ai/workflows/tasks?conversation_id=...` 会话任务隔离；
    5. 编译器预校验与 2 轮自修（首次 LLM 输出超限 SSE `delay_ms: 99999`，收到编译报错后第二轮修正为 `500` 并成功）；
    6. Fail-closed 权限拒绝返回 `permission_denied` 与人工步骤；
    7. 服务端异步驳回重排收敛为 `awaiting_plan_confirmation` 且保持 `completed` 步骤不动。

### Task 1C.3: 全量验证门禁
- `cd /Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend`
- `cargo clippy --all-targets -- -D warnings`
- `SIMMOCK_TEST_DB_URL="postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test" cargo test --test ai_providers_and_assistant_e2e --test ai_workflow_engine_e2e -- --test-threads=1`
- `SIMMOCK_TEST_DB_URL="postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test" cargo test -- --test-threads=1`
