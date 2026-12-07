# 全栈 Rust AI 工作流引擎与团队协作台交互面板 产品需求文档（PRD）

> **功能标识**：`ai-workflow-engine`（干净命名，禁止附带任何数字版本后缀）  
> **创建日期**：`2026-12-07`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`（锁定上游共享内核 `simmock-core` 提交 `5c5f40e76239f9c724d425bcb2c7837937b89258`，复用 PostgreSQL 16 Domain 6 全量 19 张表）  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：`simmock-server` 已建成 PostgreSQL 16 43 表底座（含 Domain 6 共 19 张 AI 工作流域表）、单端口全协议 Mock 网关、数据银行托管与双轨双向同步，但后端尚无纯 Rust AI 工作流引擎，无法替代历史工作流设计中多供应商安全调度、上下文窗口预算控制、单次确认票据（Confirm Token）、多步规划（Outline/Plan/Reconcile/Replan）、4 摘要审批绑定（Approval Digest）以及作用域与世代副作用撤回状态机（Effect Scope/Generation Undo）；前端团队协作台也缺少对齐无版本 `/api/...` 的 AI 工作流工作区。
- **目标用户与使用场景**：
  - **系统超级管理员（`super_admin`）**：统一配置、测试与启停系统级 OpenAI 兼容多模型供应商（支持 `openai_chat` 与 `openai_responses`），按候选用户精确授予系统供应商访问权限，并可查阅全局 AI 用量与花费统计。
  - **团队开发者 / 项目成员（`Member+` / `Viewer+` / 个人用户）**：管理本人私有 AI 模型配置与默认选择（`default_ai_config_id`）、启用/停用个人对系统授权模型的偏好、开启四项按人 fail-closed 操作授权（`allow_create/allow_update/allow_delete/allow_datasource_query`）、发起图文多模态流式问答、通过一次性 Confirm Token 安全执行单步模板/项目/SQL/删除操作，以及驱动多步 AI 工作流的大纲确认、澄清补充、输入修订、审批签发、并发锁序执行、异常核对与 LIFO 作用域撤回。
- **核心价值与成功指标**：
  - 零外部新 crate 引入、零 DDL 变更，纯安全 Rust（`#[forbid(unsafe_code)]`）完全基于 PostgreSQL 16 Domain 6 表实现完整 AI 状态机；
  - 全部 API 路径严格使用干净无版本前缀 `/api/ai/...` 与 `/api/users/me/...`，拒绝 `smp_` 项目服务令牌越权调用 AI 接口；
  - AI 密钥统一采用 HKDF（域 `"ai-config"`）+ AES-256-GCM 上下文 AAD 密文存储，永不回传明文，并在出站 `RunnerHttpClient` 上强制注入 `ServerStrictPolicy` 防 SSRF 与上游错误脱敏；
  - 一次性 Confirm Token 绑定 Canonical 载荷摘要与数据库版本快照，单事务原子消费防并发重放与 TOCTOU 篡改；多步 Effect 执行严格受 `(user_id, effect_scope_key, epoch)` 独占锁与 4-Digest 审批记录约束。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. **OpenAI 兼容多供应商调度与秘钥保护**：支持 `system` 与 `personal` 双作用域 AI 配置、`default_ai_config_id` 默认偏好、用户授权候选与逐人偏好开关（`simmock_ai_config_user_grants` / `simmock_ai_config_user_prefs`）、模型探测、基于模型 `context_window` 与 `max_tokens` 的历史消息确定性裁剪预算，以及用量与成本入账（`simmock_ai_usage`）。
2. **会话管理、操作权限门禁、多模态图片与 SSE 对话**：完整实现会话 CRUD、按人四项权限（默认全关）、内容寻址 AI 图片上传/读取/删除（魔数校验防 SVG/HTML、TTL 与引用计数回收 `simmock_storage_objects`、`supports_vision` 与单消息上限门禁）及 SSE 流式问答（`POST /api/ai/assistant/stream`）。
3. **直连动作、会话能力授权与单次 Confirm Token 引擎**：实现 `template`、`project`、`delete` 与只读 `sql` 四类动作的预览摘要计算、按 `(user, conversation, capability, create|update)` 签发作用域授权（严禁预授权 `delete`）、CSPRNG 确认票据签发（`smct_`）与 `simmock_confirm_token_uses` 原子防重放消费、TOCTOU 校验及 `snapshot_before/after` 一次性撤回。
4. **多步 AI 工作流引擎（Planner / Reconcile / Replan / Approval / Effect Scope & Generation）**：完整打通 `plan` / `plan/stream`、`outline/confirm` & `revise`、乐观并发 `revision` 计划历史、`clarifications`、步骤输入微调清空过期审批、4 摘要绑定审批（`input/preview/target_snapshot/permission_snapshot`）、步骤驳回重排（`reject -> replan/run -> replan/confirm`）、Effect Scope 独占互斥锁与 DAG `$ref` 执行、`ambiguous` 外部状态核对（`reconcile`）与世代递增重试（`simmock_ai_workflow_effect_generations`），以及严格 `epoch` LIFO 副作用撤回。
5. **Vue 3 团队协作台 AI 工作流工作区**：新增无版本前端 API 客户端（`aiWorkflow.ts`）、状态辅助函数（`aiWorkflowState.ts`）、双语词条与 `AiWorkflowView.vue` 三标签工作台，100% 通过 `vue-tsc`、`vite build` 与前端守卫门禁（保持既有组件回归测试兼容）。

### 2.2 明确非目标（Non-Goals）
- 本期不修改 `simmock-core`、`simmock-desktop` 或 PostgreSQL DDL（全部表与索引已在 `0001_initial_schema.sql` Domain 6 就绪）；
- 不启用 JS 沙箱，前置/后置 SQL 操作仍受 `simmock_runner` 只读词法防写门禁与项目级 RBAC 约束；
- 不在本期删改旧前端 `AiAssistantDock.vue` 系列历史回归脚本赖以检验的静态锚点文件，新团队控制台视图以独立无版本路由增量交付。

---

## 3. 核心用户故事与端到端流程

```mermaid
flowchart LR
    Cfg["system / personal AI 配置<br/>(HKDF+AAD + ServerStrictPolicy)"] --> Budget["上下文裁剪预算 + 多模态图片校验"]
    Budget --> Chat["SSE 对话 / Workflows Plan"]
    Chat -->|"Confirm Token / 4-Digest 审批"| Guard{"权限 + RBAC + TOCTOU<br/>+ Scope Epoch 校验"}
    Guard -->|"通过"| Apply["原子执行 (Tool / Action)<br/>写 snapshot_before & snapshot_after"]
    Apply -->|"ambiguous"| Reconcile["reconcile + generation 递增重试"]
    Apply -->|"需撤回"| Undo["LIFO 作用域校验 + epoch++ 恢复快照"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | AI 配置、授权与用量 | 全部 AI 路由拦截 `smp_` 项目令牌（返回 `403`）。系统供应商（`super_admin`）支持 `/api/ai/providers` 全生命周期、`/default` 事务唯一默认切换、`/test` 模型探测、`/grant-candidates` 与 `/user-grants`；个人配置支持 `/api/users/me/ai-configs`、`/api/users/me/ai-config`（写入 `default_ai_config_id`）、`/api/users/me/granted-ai-configs`（`simmock_ai_config_user_prefs`）与 `/available-ai-configs`；`/api/ai/usage` 按用户隔离统计或供管理员查看。 |
| `FR-02` | 会话、权限与多模态图片 | `GET/PUT /api/ai/assistant/permissions`（默认四项全 `false` fail-closed）；会话 CRUD（校验用户归属，项目会话校验项目 `Viewer+`）及 `PUT .../model`；图片上传先校验 JWT、`ai.image_enabled` 与 `10 MiB` 上限，魔数验证 PNG/JPEG/WEBP/GIF（拒收 SVG/HTML），以 `source='db'` 去重写入 `simmock_storage_objects` 并绑定 TTL；`POST /api/ai/assistant/stream` 校验证据图片归属/过期/数量上限/`supports_vision`，经上下文预算裁剪后调用 OpenAI `/chat/completions` 或 `/responses` 并以 SSE 输出 `open`/`delta`/`done`。 |
| `FR-03` | 直连动作与 Confirm Token | `POST /api/ai/assistant/actions/grant` 仅允许 `create`/`update` 预授权（`delete` 恒为 `400`）；`/actions/preview` 计算 Canonical `payload_digest`（涵盖 `template`/`project`/`delete`/`sql` 四类目标）；`/actions/confirm-token` 校验摘要并签发 `smct_` 票据存 `simmock_confirm_token_bindings`（300s 过期 + `versions_json`）；`/actions/apply` 在单事务内先插入 `simmock_confirm_token_uses` 防止并发重放，再核对过期与 TOCTOU 版本并执行变更，记录 `simmock_ai_actions` 前后快照；`/actions/{id}/undo` 校验最新状态未漂移后回滚。 |
| `FR-04` | 多步工作流状态机 | `POST /api/ai/workflows/plan` 与 `/plan/stream` 生成结构化计划；支持 `outline/confirm`、`outline/revise`、`PUT /plan`（递增 `revision` 存 `simmock_ai_workflow_plan_history`）、`clarifications`、`PATCH /steps/{key}/input`（清空失效 `approval_digest`）；`approve` 写入 4-Digest（`input/preview/target_snapshot/permission_snapshot`）至 `simmock_ai_workflow_approval_records`；`run` 持任务租约、验证 4-Digest 与权限及 `(user_id, effect_scope_key)` 独占锁，支持 `$ref:<step_key>.output.<field>` 解析；`ambiguous` 状态阻断重跑直至 `reconcile` 并通过 `simmock_ai_workflow_effect_generations` 递增世代重试；`effects/{id}/undo` 严格校验 `active_effect_id IS NULL` 且 `effect.scope_epoch == scope.epoch` 方可 LIFO 撤回并递增 `epoch`；`reject -> replan/run -> replan/confirm` 保留已完成步骤生成新版计划；支持 `pause/resume/cancel`。 |
| `FR-05` | Vue 3 AI 工作流工作台 | 新增 `src/api/aiWorkflow.ts`、`src/utils/aiWorkflowState.ts`、`src/views/AiWorkflowView.vue` 及双语词条 `aiWorkflow.ts`，提供系统/个人供应商与权限配置、会话与图片对话、多步工作流规划/审批/执行/核对/撤回界面；全量使用 `userFacingErrorText` + `{ silent: true }` 防双弹窗。 |

---

## 5. 协议、数据契约与三仓职责分工

- **`simmock-core`**：锁定 `rev = "5c5f40e76239f9c724d425bcb2c7837937b89258"`，复用 `RunnerHttpClient`、`OutboundPolicy`/`ServerStrictPolicy`、`validate_sql_readonly` / 词法防写检查、`canonical_sha256`、`BilingualError`、`SimMockProjectEnvelope`/`ExampleStub`。
- **`simmock-server`**：纯安全 Rust 后端实现完整 AI 工作流状态机与 Vue 团队控制台页面，复用 `0001_initial_schema.sql` Domain 6 全量 19 张表与 `simmock_users.default_ai_config_id` / `simmock_storage_objects`。

---

## 6. 边界条件、异常处理与安全约束

- **密钥与出站安全**：AI API Key 使用 HKDF 域 `"ai-config"` + 上下文 AAD 加密；上游错误与结构化日志全部经 `scrub_text_with_secret_values` 脱敏；出站请求经 `RunnerHttpClient` 执行 `ServerStrictPolicy` 校验阻断内网探测与 DNS 重绑定；`allow_*` 权限默认全关且 `Member/Admin/Owner` 项目角色门禁不可绕过。
- **PostgreSQL 数值类型兼容**：所有 `NUMERIC(12, 6)` 字段（`input_price_per_1m`、`output_price_per_1m`、`cost_usd`）在 SQL 中统一显式强转为 `::double precision` 读取、`::numeric(12, 6)` 写入。
- **并发防重放与锁序**：Confirm Token 使用主键/唯一约束 `simmock_confirm_token_uses(token)` 抢占消费；Effect Scope 撤回与执行均以 `SELECT ... FOR UPDATE` 锁定作用域与步骤行防并发竞态。

---

## 7. 验收标准与测试矩阵

- **风险定档**：`T2`（AI API Key 加解密与 SSRF 出站防护、Confirm Token 并发防重放/TOCTOU、4-Digest 审批绑定、Effect Scope/Generation 撤回状态机、多模态魔数校验及前端构建守卫门禁）。
- **验收清单**：
  - [ ] `tests/ai_providers_and_assistant_e2e.rs`：Mock OpenAI HTTP 联调、系统/个人配置加解密与 `ServerStrictPolicy` 拦截、授权与偏好降级、上下文预算裁剪、用量入账、多模态图片上传与 SVG 拒绝、SSE 流式对话；
  - [ ] `tests/ai_workflow_engine_e2e.rs`：Confirm Token 并发重放/TOCTOU 篡改/删除不可预授权/只读 SQL 门禁/Action Undo 冲突拦截；多步工作流 Outline/Clarifications/Input 修订清零审批/4-Digest 防篡改与权限撤销重检/DAG `$ref` 执行/Ambiguous Reconcile + Generation 递增重试/Epoch LIFO 撤回/Replan 与 Cancel 状态机；
  - [ ] 脱离根 `.cargo/config.toml` 后 `--locked --offline` 全量执行 `cargo check --all-targets`、`cargo test -- --test-threads=1`、`cargo clippy --all-targets -- -D warnings` 全绿；
  - [ ] `simmock-server/frontend`：`vue-tsc --noEmit`、`npm run build`、`iter4b-ai-workflow.test.mts`、`iter4a3-console.test.mts` 及 12 项活跃前端守卫测试全绿。
