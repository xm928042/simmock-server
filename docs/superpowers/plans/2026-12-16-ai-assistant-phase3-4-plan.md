# AI 助手编排引擎 Phase 3 & Phase 4 实施计划

> **For agentic workers:** 本计划指导编码代理按 Batch 3（Phase 3：手册检索引用、自然语言导航、页面上下文/选区与多协议模板/SQL 写回卡、前端表单多语言对齐）与 Batch 4（Phase 4：跨项目调用日志聚合分析与异常归因引擎、用户手册同步、端到端测试）完成全部剩余阶段交付。

**Spec:** [2026-12-16-ai-assistant-orchestration-and-multiproto.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/prd/2026-12-16-ai-assistant-orchestration-and-multiproto.md)

## Global Constraints

- 零范围外修改：`simmock-core/`、`simmock-desktop/`、`simmock_schema.sql`、`backend/migrations/`、`backend/Cargo.toml` 严禁改动。
- `#![forbid(unsafe_code)]`，`cargo clippy --all-targets -- -D warnings` 必须 0 警告；禁止 `v1`/`v2`/`v3` 版本后缀；禁止 git commit。
- 前端多语言规则：`frontend/src/locales/zh-CN/aiAssistant.ts` 与 `en/aiAssistant.ts` 键集合必须严格 1:1 一致。
- 测试库：`SIMMOCK_TEST_DB_URL="postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test"`。

---

## Batch 3 (Phase 3): 手册检索、导航、上下文/选区、模板/SQL 写回卡与前端词条对齐

1. **新建 `backend/src/ai/manual_rag.rs`**（在 `ai/mod.rs` 导出 `pub mod manual_rag;`）：
   - 按 `routers/template.rs::manual` 路径优先级加载并缓存中英文用户手册；
   - 按 `##` / `###` 切分小节，解析括号内锚点（如 `### 23.2 授权边界（ai-assistant-scope）` -> `anchor: "ai-assistant-scope"`，`title: "23.2 授权边界"`）；
   - `search_manual_sections(query, locale, top_k)`：中英文关键词 + 中文二元组混合打分（覆盖多协议 `graphql`/`sse`/`websocket`/`grpc`、模板/Faker/前置步骤/数据银行/权限/日志），返回最多 3 条超过相关性阈值的 `[{ anchor, title, locale }]` 与原文摘录。
2. **升级 `backend/src/routers/ai_assistant.rs` 与 `backend/src/ai/planner.rs`**：
   - `StreamChatRequest` 增补 `page_state`、`generation_hint`、`target_client_id`、`target_example_id`；
   - **确定性快路径**（无模型配置也可执行）：
     - `FastPathIntent::Navigate`：带图报 `400`；无图持久化会话/消息（`meta.navigate = { "route": route_name }`）并流式返回 `done.navigate = { "route": route_name }`；
     - `FastPathIntent::CapabilityOverview`：无模型时流式输出中英双语全协议能力总览；
   - **生成预路由与缺失素材检测**（`planner.rs`）：
     - `page_state.kind` 为 `example_editor`/`template` 的生成改写请求返回 `FallbackToChat { generation: { capability: "generate_template", page_kind: "example_editor" }, kind: "generate" }`；
     - `page_state.kind` 为 `bank_op` 的 SQL 生成改写请求返回 `FallbackToChat { generation: { capability: "generate_sql", page_kind: "bank_op" }, kind: "generate" }`；
     - 消息显式提及未上传本地文件（含 `.proto`/`.png`/`.pdf` 等）且项目资源库未找到时，写入 `context_missing: [{ kind: "asset", name }]`；
   - **上下文、选区、手册引用与写回动作卡**（`stream_assistant_chat_box`）：
     - System Prompt 注入用户有权访问的项目/接口摘要、`context.items`、Top-K 手册小节（输出 `done.citations` 与持久化 `meta.citations`）、`page_state`（含接口 `protocol`/`method`/`path`、模板正文/帧/规则、`selection` 及「本次修改尽量只改选中区域」约束、`generation_hint`）；
     - 模板写回：用 `simmock_template::TemplateEngine` 对生成的 JSON/文本/SSE/WS 模板校验（最多自修 2 轮），输出 `done.action`（`kind: "diff"`, `capability: "response_template"`, `payload_kind: "response_body"`, `apply_target: "example_editor"`, `before`, `after`, `render_ok`, `syntax_notes`, `sample_output`, `explain`, `attempts`），历史持久化 `meta.kind = "action_card"`（不持久化可执行写回动作体）；
     - SQL 写回：强制校验 `allow_datasource_query`（关闭时给人工指引 + `permission_denied: ["datasource_query"]`），用 `validate_sql_access(&sql, false)` 校验（最多自修 2 轮），抽取 `capture_suggestions: [{ var, path }]`，输出 `done.action`（`kind: "diff"`, `capability: "sql"`, `payload_kind: "sql"`, `apply_target: "bank_op"`, `before`, `after`, `run_ok`, `capture_suggestions`, `explain`, `attempts`）。
3. **前端表单多语言词条 1:1 对齐**：
   - 核对 `backend/src/ai/forms.rs` 输出的所有 `aiAssistant.form.*` 键，补齐 `frontend/src/locales/zh-CN/aiAssistant.ts` 与 `en/aiAssistant.ts` 缺失键并运行 `vue-tsc` 及 `ai-assistant-dock.test.mts` / `ai-assistant-task-form.test.mts`。
4. **Phase 3 E2E 测试**（`ai_providers_and_assistant_e2e.rs`）：覆盖无模型导航（含带图 400）、无模型能力总览、手册检索 `citations`、模板生成预路由+选区+`simmock-template` 自修写回卡、SQL 生成+`capture_suggestions` 写回卡及 `allow_datasource_query=false` 拦截。

---

## Batch 4 (Phase 4): 跨项目调用日志诊断引擎、手册同步与全量验证

1. **新建 `backend/src/ai/log_analyzer.rs`**（在 `ai/mod.rs` 导出 `pub mod log_analyzer;`）：
   - 解析时间窗口（默认 `24h`，按天截断 `14` 天）、`protocol`、`status_codes`/`4xx`/`5xx`、项目/接口显式收窄语义（「这个项目/接口」才收窄，默认跨所有 `Viewer+` 有权项目聚合）；
   - 计算精确指标：调用总量、成功率、5xx 错误率、平均/最大/最近秩 P95 & P99 延迟与有效样本数（0 样本时明确声明无法计算）、UTC 分日（+ Top 3 接口/项目）与 UTC 分时（>24h 标明累计）、Top 10 IP（去重上限 1000 并声明 XFF 线索边界）；
   - 7 类证据归类：`unmatched`、`execution_failed`、`upstream_timeout`（504 / `x-mock-fallback=timeout`）、`upstream_connect_failed`（502）、`example_configured_status`（有 `example_id` 且无失败规则，标注可能有意配置）、`unrecorded_rule_status`、`slow_request`；给出每类次数/占比/状态码/规则/首末时间及规则类 Top 3 集中接口；
   - 相邻等长窗口同比（环比变化/倍数，上窗为 0 不算倍数，双窗为 0 省略对比段）；
   - 实现 `render_log_report_markdown`。
2. **接入 `ai_assistant.rs`**：命中 `CallLogHint` 时执行确定性聚合；无模型直接流式输出事实摘要，有模型时注入权威事实报告由 LLM 解读（严禁编造数字或臆测示例状态码业务原因）。
3. **Phase 4 E2E 测试**（`ai_providers_and_assistant_e2e.rs`）+ **同步中英文用户手册**（`docs/user-manual.md` & `docs/user-manual.en.md` §23）。
