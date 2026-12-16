# 服务端前端多协议工作台实施计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 为 `simmock-server/frontend` 全面补齐 `graphql`、`sse`、`websocket` 全链路（创建、编辑、克隆、在线试一试、调用日志筛选与展示）以及 `grpc` 配置态（`grpc_spec` 表单、`grpc-status` 头配置、`grpcurl` 命令导出与浏览器说明卡）支持，严格对齐「石墨图纸」浅/深双主题设计语言。

**Architecture:** 采用「壳层统一 + 协议自适应插槽」架构。保留 `WorkbenchView` → `ApiDetailView` → `ExampleEditor` / `TryRunner` 既有状态机、缓存、乐观锁与主题机制不变，把协议元信息、SSE 流解析抽离为纯 TS 工具模块（`protocolMeta.ts`、`sseParser.ts`），把复杂协议表单和调试控制台抽离为独立高内聚子组件（`ProtocolBadge.vue`、`GrpcSpecBar.vue`、`GraphqlMatchHelper.vue`、`SseEventsEditor.vue`、`WsRulesEditor.vue`、`TrySseTimeline.vue`、`TryWsConsole.vue`、`TryGrpcCard.vue`）。

**Tech Stack:** Vue 3 (`<script setup lang="ts">`)、TypeScript、Element Plus、Pinia、vue-i18n、Monaco Editor、Node `--experimental-strip-types` 守卫与单元测试、Vite 开发代理。

**Spec:**
- PRD: [2026-12-15-multi-protocol-workbench-ui.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/prd/2026-12-15-multi-protocol-workbench-ui.md)
- Design Spec: [2026-12-15-multi-protocol-workbench-ui-design.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/superpowers/specs/2026-12-15-multi-protocol-workbench-ui-design.md)

## Global Constraints

1. **零版本号红线**：新增文件名、类型名、变量名、文案及文档均不得引入版本号后缀。
2. **零硬编码中文与双语对齐**：所有用户可见字符串必须成对写入 `frontend/src/locales/zh-CN/` 与 `frontend/src/locales/en/`（并在 `zh-CN.ts` / `en.ts` 注册），通过 `no-hardcoded-cjk.test.mts`、`locales-parity.test.mts`、`i18n-key-usage.test.mts`。
3. **双主题 Token 唯一真源**：新增 `--mp-chip-proto-*` 与 `--mp-chip-proto-*-solid`（共 10 个）必须成对声明在 `theme.css :root` 与 `dark.css :root[data-theme="dark"]`（WCAG AA ≥ 4.5:1），并通过 `dark-theme.test.mts` 与 `chip-contrast.test.mts`。
4. **保留既有 Chip CSS 规则不删**：`DirectoryTree.vue` 的 `.method-*` 与 `LogListView.vue` / `LogDetailDrawer.vue` 的 `.m-*` 规则必须原样保留（`chip-contrast.test.mts` 硬性校验）；所有功能性徽标字号 ≥ `11px`。
5. **页头与请求卡形状守卫**：`ApiDetailView.vue` 禁止在 `el-select` 上使用内联 `style="width:..."`，`.path-input` / `.name-input` 保持 `flex: 1 1 auto; min-width: 0`（`header-grid-overflow.test.mts`）；`TryRequestCard.vue` 保留既有 4 插槽、`trc-*` 类及 `@change="commit"` 契约（`try-request-card-shape.test.mts`）。
6. **图标显式导入与安全渲染**：`<el-icon>` 内图标须显式 import（`icon-imports.test.mts`）；禁止对不可信响应载荷使用未转义 `v-html`。
7. **测试注册守卫**：新增 `frontend/scripts/*.test.mts` 必须同步注册到 `frontend/package.json` 的 `scripts.test`（`guards-registered.test.mts`）。
8. **工作区安全**：严禁执行 `git commit` / `git checkout` / `git reset`；所有开发态联调仅认 `5173` 端口。

## Review Focus

1. **协议切换状态错乱**：从 `sse`/`websocket`/`grpc` 切回 `http`（或跨协议切换）时，`applyApiToForm` 与 `savedBasicSnapshot` 必须同步重置，且底层已有 `sse_events` / `ws_rules` / `grpc_spec` 不得在用户未确认清空前被静默覆盖。
2. **SSE 分片与多行载荷解析错误**：单个 `Uint8Array` chunk 截断在半个 UTF-8 字符或半个 `data:` 行中间、`\r\n` 与 `\n` 混用、连续多个 `data:` 行未用 `\n` 拼接、或网关返回 `404` JSON 错误而非 `text/event-stream` 时，前端不能崩溃或吞字。
3. **WebSocket 卸载/关闭泄漏与编码边界**：关闭 `TryRunner` 抽屉、切换接口或点击「断开」时未销毁原生 `WebSocket` 实例或定时器；发送 `binary` 帧输入非法 `base64:` 时未拦截报错。
4. **延迟边界与 gRPC 路径规则**：SSE `delay_ms` / WS `reply_delay_ms` > `30000`、`interval_push.interval_ms` < `10` 或 > `30000` 应明确校验提示；`grpc` 路径保存时不得强制补前导 `/` 破坏服务端约定或忽略 `.proto` 资产为空的场景。
5. **克隆丢字段与旧数据兼容**：`cloneApi` / `cloneExample` 丢失 `sse_events` / `ws_rules` / `grpc_spec` / `protocol`；老数据 `sse_events: null`、`ws_rules: null`、`protocol: undefined` 必须安全降级为 `'http'` 与空数组/空对象默认值。

---

### Task 1: 数据契约、纯工具层、双主题 Token、双语词条与 Vite 代理

**Files:**
- Create: `frontend/src/utils/protocolMeta.ts`
- Create: `frontend/src/utils/sseParser.ts`
- Create: `frontend/src/locales/zh-CN/protocol.ts`
- Create: `frontend/src/locales/en/protocol.ts`
- Modify: `frontend/src/locales/zh-CN.ts`
- Modify: `frontend/src/locales/en.ts`
- Modify: `frontend/src/api/apis.ts`
- Modify: `frontend/src/api/examples.ts`
- Modify: `frontend/src/api/logs.ts`
- Modify: `frontend/src/utils/mockUrl.ts`
- Modify: `frontend/src/styles/theme.css`
- Modify: `frontend/src/styles/dark.css`
- Modify: `frontend/vite.config.ts`
- Modify: `frontend/scripts/chip-contrast.test.mts`
- Create: `frontend/scripts/multi-protocol-core.test.mts`
- Modify: `frontend/package.json`

**Interfaces:**
- Produces in `apis.ts`: `ApiProtocol`, `GrpcCallType`, `GrpcMethodSpec`, `ApiItem`（含 `protocol?: ApiProtocol | string`, `grpc_spec?: GrpcMethodSpec | null`）
- Produces in `examples.ts`: `SseEventSpec`, `WsFrameType`, `WsFrameSpec`, `WsOnMessageRule`, `WsIntervalPushSpec`, `WsRulesSpec`, `ApiExample`（含 `sse_events?: SseEventSpec[] | null`, `ws_rules?: WsRulesSpec | null`）
- Produces in `logs.ts`: `LogBrief.protocol?: string`
- Produces in `mockUrl.ts`: `buildProtocolMockUrl(project, apiPath, protocol?: string): string`
- Produces in `protocolMeta.ts`: `normalizeProtocol(raw?: string | null): ApiProtocol`, `PROTOCOL_OPTIONS`, `protocolBadgeText(protocol: ApiProtocol, method?: string): string`, `protocolDefaultMethod(protocol: ApiProtocol): HttpMethod`, `protocolAllowedMethods(protocol: ApiProtocol): HttpMethod[]`, `isMethodLocked(protocol: ApiProtocol): boolean`, `protocolPathPlaceholder(protocol: ApiProtocol): string`, `buildProtocolCopyCommand(opts: { protocol: ApiProtocol; method: string; url: string; headers?: [string, string][]; grpcSpec?: GrpcMethodSpec | null }): string`
- Produces in `sseParser.ts`: `ParsedSseFrame`, `createSseStreamParser()`（`feed(chunk: string): ParsedSseFrame[]`, `flush(): ParsedSseFrame[]`）, `formatSseWirePreview(events: SseEventSpec[]): string`

- [ ] **Step 1: 编写失败单测 `frontend/scripts/multi-protocol-core.test.mts`**
  - 覆盖：5 种协议标准化与别名（如 `ws` 归并边界）、`buildProtocolMockUrl` 将 `websocket` 转 `ws://`/`wss://`、`buildProtocolCopyCommand` 为 `graphql`/`sse`/`websocket`/`grpc` 生成正确命令、`createSseStreamParser` 处理分片 chunk/CRLF/多行 `data:`/注释行与 `flush()`、`cloneApi`/`cloneExample` 源码含 `sse_events`/`ws_rules`/`grpc_spec`、`vite.config.ts` 含 `ws: true`。
- [ ] **Step 2: 运行测试确认失败**
  - Run: `cd frontend && node --experimental-strip-types scripts/multi-protocol-core.test.mts`
  - Expected: FAIL（模块尚不存在）
- [ ] **Step 3: 完善 API 契约与克隆保真（`apis.ts`, `examples.ts`, `logs.ts`）与 `mockUrl.ts`、`vite.config.ts`**
  - 在 `cloneApi` 与 `cloneExample` 显式透传 `sse_events`、`ws_rules`、`protocol`、`grpc_spec`。
- [ ] **Step 4: 实现 `protocolMeta.ts` 与 `sseParser.ts`**
  - `buildProtocolCopyCommand` 对所有单引号做 POSIX shell 安全转义 `'\''`。
- [ ] **Step 5: 新增双语词条 `locales/{zh-CN,en}/protocol.ts` 并注册到 `zh-CN.ts` / `en.ts`**
  - 完整包含 Task 1~6 全部多协议文案键，确保中英文键完全对称。
- [ ] **Step 6: 在 `theme.css` 与 `dark.css` 成对补充 10 个 `--mp-chip-proto-*` 变量与全局 `.proto-tag` 类，更新 `chip-contrast.test.mts` 并把 `multi-protocol-core.test.mts` 注册到 `package.json`**
- [ ] **Step 7: 运行验证**
  - Run: `cd frontend && ./node_modules/.bin/vue-tsc --noEmit && node --experimental-strip-types scripts/multi-protocol-core.test.mts && node --experimental-strip-types scripts/dark-theme.test.mts && node --experimental-strip-types scripts/chip-contrast.test.mts && node --experimental-strip-types scripts/locales-parity.test.mts && node --experimental-strip-types scripts/no-hardcoded-cjk.test.mts && node --experimental-strip-types scripts/guards-registered.test.mts`
  - Expected: PASS

---

### Task 2: 统一协议徽标与目录树多协议创建/展示/检索

**Files:**
- Create: `frontend/src/components/workbench/ProtocolBadge.vue`
- Modify: `frontend/src/components/workbench/DirectoryTree.vue`
- Modify: `frontend/scripts/multi-protocol-core.test.mts`（补充目录树 `protocol:` 搜索分词与非 HTTP 创建形状检查）

**Interfaces:**
- Consumes: `ApiProtocol`, `normalizeProtocol`, `PROTOCOL_OPTIONS`, `protocolDefaultMethod`, `protocolAllowedMethods`, `isMethodLocked`, `protocolPathPlaceholder`
- Produces: `ProtocolBadge.vue`（props: `protocol?: string | null`, `method?: string | null`, `size?: 'sm' | 'md'`）

- [ ] **Step 1: 创建 `ProtocolBadge.vue`**
  - `http` 复用 `.m-tag` / `.m-${method.toLowerCase()}`；非 HTTP 渲染 `.proto-tag` / `.proto-${proto}`（`GQL` / `SSE` / `WS` / `gRPC`），保证字号 ≥ `11px`。
- [ ] **Step 2: 更新 `DirectoryTree.vue` 节点与新建接口弹窗**
  - `TreeNode` 接口新增 `protocol?: ApiProtocol`；树节点渲染 `ProtocolBadge`，保留原 `.method-*` CSS 规则不删；
  - 新建接口弹窗增加协议选择（`el-radio-group`）与联动 Method 选择框（WS 锁 `GET`，gRPC 锁 `POST`，SSE 仅 `GET`/`POST`）；提交时仅对非 `grpc` 的 `exact`/`template` 补前导 `/`；
  - `parseSearchTokens` 增加 `protocol:<val>`（支持 `ws`→`websocket`、`gql`→`graphql` 别名）过滤支持。
- [ ] **Step 3: 运行验证**
  - Run: `cd frontend && ./node_modules/.bin/vue-tsc --noEmit && node --experimental-strip-types scripts/multi-protocol-core.test.mts && node --experimental-strip-types scripts/chip-contrast.test.mts && node --experimental-strip-types scripts/dark-theme.test.mts && node --experimental-strip-types scripts/no-hardcoded-cjk.test.mts && node --experimental-strip-types scripts/i18n-key-usage.test.mts && node --experimental-strip-types scripts/icon-imports.test.mts`

---

### Task 3: 接口详情多协议切换、`GrpcSpecBar` 与命令复制

**Files:**
- Create: `frontend/src/components/workbench/GrpcSpecBar.vue`
- Modify: `frontend/src/views/ApiDetailView.vue`
- Modify: `frontend/scripts/multi-protocol-core.test.mts`（补充 `applyApiToForm`、`ApiDetailView` 无内联 select width 等断言）

**Interfaces:**
- Consumes: `GrpcMethodSpec`, `GrpcCallType`, `listAssets` from `@/api/assets`, `buildProtocolMockUrl`, `buildProtocolCopyCommand`
- Produces: `GrpcSpecBar.vue`（`v-model="grpcSpec"`, `projectId`, `readonly`, `@sync-path`）

- [ ] **Step 1: 创建 `GrpcSpecBar.vue`**
  - 自动拉取项目资产筛选 `.proto` 文件绑定 `proto_asset_key`（无资产时给引导提示），维护 `service`、`method_name`、四态 `call_type`（`el-radio-group`）及 `use_reflection` 开关，支持点击「同步路径」填充 `/service/method_name`；使用响应式 grid（`<= 900px` 无溢出）。
- [ ] **Step 2: 更新 `ApiDetailView.vue`**
  - 修复 `applyApiToForm()` 赋值 `protocol: normalizeProtocol(api.protocol)` 与 `grpc_spec: api.grpc_spec ?? null`；
  - `.ad-addr-row` 增加协议 `el-select`（使用 scoped class `.protocol-select` 控制宽度，禁写内联 `style`），切换协议时弹确认框，确认后自动校正默认 Method 并保留底层已有字段；
  - Method 选择框按 `protocolAllowedMethods(protocol)` 过滤并按 `isMethodLocked(protocol)` 禁用；
  - `protocol === 'grpc'` 时在 `.ad-meta-grid` 下方渲染 `GrpcSpecBar`；
  - Mock URL 使用 `buildProtocolMockUrl`；复制按钮文案按协议显示 `cURL` / `websocat` / `grpcurl` 并调用 `buildProtocolCopyCommand`；
  - 透传 `:api-protocol="form.protocol || 'http'"` 与 `:api-grpc-spec="form.grpc_spec ?? null"` 给 `ExampleEditor`。
- [ ] **Step 3: 运行验证**
  - Run: `cd frontend && ./node_modules/.bin/vue-tsc --noEmit && node --experimental-strip-types scripts/header-grid-overflow.test.mts && node --experimental-strip-types scripts/multi-protocol-core.test.mts && node --experimental-strip-types scripts/dark-theme.test.mts && node --experimental-strip-types scripts/no-hardcoded-cjk.test.mts && node --experimental-strip-types scripts/i18n-key-usage.test.mts && node --experimental-strip-types scripts/icon-imports.test.mts`

---

### Task 4: 响应模板编辑器多协议适配（GraphQL / SSE / WebSocket / gRPC）

**Files:**
- Create: `frontend/src/components/workbench/GraphqlMatchHelper.vue`
- Create: `frontend/src/components/workbench/SseEventsEditor.vue`
- Create: `frontend/src/components/workbench/WsRulesEditor.vue`
- Modify: `frontend/src/components/workbench/ExampleEditor.vue`
- Modify: `frontend/scripts/multi-protocol-core.test.mts`（补充 SSE wire preview 与 `ExampleEditor` 快照保真断言）

**Interfaces:**
- Consumes: `SseEventSpec`, `WsRulesSpec`, `formatSseWirePreview`, `localizedOperatorOptions`
- Produces: 三个独立受控子组件（均支持 `readonly?: boolean` 与 `v-model`）

- [ ] **Step 1: 创建 `GraphqlMatchHelper.vue`**
  - 从 `match_body` 读写 `operationName` 与 `variables.*`（`jsonpath:$.variables.*`），变更时回写同步不丢失其余匹配条件。
- [ ] **Step 2: 创建 `SseEventsEditor.vue`**
  - 帧列表增删与上下排序；每帧 `event`、`id`、`delay_ms`（`0~30000` 边界提示）与 `VarTextArea` 模板化 `data`；支持快速插入空白帧或完成标记帧。
- [ ] **Step 3: 创建 `WsRulesEditor.vue`**
  - 三段式面板切换：`on_connect`（帧列表 `text`/`binary` + 载荷）、`on_message`（`MatchOperator` + 匹配值 + `reply_delay_ms` `0~30000` + 多回复帧）、`interval_push`（开关 + `10~30000ms` 间隔 + 载荷模板）；显式说明 `binary` 帧支持 `base64:` 前缀。
- [ ] **Step 4: 更新 `ExampleEditor.vue`**
  - 接收 `apiProtocol` / `apiGrpcSpec`；`form` 与 `snapshotOf` 纳入 `sse_events` / `ws_rules`；`onSave` payload 提交 `sse_events` / `ws_rules`；
  - 匹配页签按协议挂载 `GraphqlMatchHelper` 或 `Sec-WebSocket-Protocol` 快捷条；
  - 响应页签按协议切换 `SseEventsEditor`（右侧预览使用 `formatSseWirePreview`）或 `WsRulesEditor`，gRPC 展示 `grpc-status`/`grpc-message` 快捷填写条，GraphQL 新建空白模板提供 `{"data":{},"errors":[]}`；
  - 透传 `apiProtocol` 与 `apiGrpcSpec` 给 `TryRunner`。
- [ ] **Step 5: 运行验证**
  - Run: `cd frontend && ./node_modules/.bin/vue-tsc --noEmit && node --experimental-strip-types scripts/multi-protocol-core.test.mts && node --experimental-strip-types scripts/dark-theme.test.mts && node --experimental-strip-types scripts/no-hardcoded-cjk.test.mts && node --experimental-strip-types scripts/i18n-key-usage.test.mts && node --experimental-strip-types scripts/icon-imports.test.mts && node --experimental-strip-types scripts/example-editor-page-state.test.mts && node --experimental-strip-types scripts/card-tabs-style.test.mts`

---

### Task 5: TryRunner 在线多协议调试（GraphQL / SSE / WebSocket / gRPC 引导）

**Files:**
- Create: `frontend/src/components/workbench/TrySseTimeline.vue`
- Create: `frontend/src/components/workbench/TryWsConsole.vue`
- Create: `frontend/src/components/workbench/TryGrpcCard.vue`
- Modify: `frontend/src/components/workbench/TryRunner.vue`
- Modify: `frontend/scripts/multi-protocol-core.test.mts`

**Interfaces:**
- Consumes: `createSseStreamParser`, `buildProtocolMockUrl`, `buildProtocolCopyCommand`, `ApiProtocol`, `GrpcMethodSpec`

- [ ] **Step 1: 创建 `TrySseTimeline.vue`**
  - 用 `fetch` + `ReadableStream` + `createSseStreamParser()` 增量接收事件帧（自动带上 `Accept: text/event-stream`），支持 `GET`/`POST` 与停止控制（`AbortController`），上限 500 帧防内存膨胀，关闭/卸载自动 abort；非流式错误 JSON 响应结构化提示。
- [ ] **Step 2: 创建 `TryWsConsole.vue`**
  - 使用浏览器原生 `WebSocket(wsUrl, subprotocols)` 建立双向连接，展示连接态、浏览器不支持自定义握手 Header 提示、支持发送 `text` 或 `binary`（校验 `base64:`），双向消息流上限 500 条，关闭/卸载自动 `ws.close()`。
- [ ] **Step 3: 创建 `TryGrpcCard.vue`**
  - 展示 gRPC 配置摘要、浏览器原生限制说明与一键复制 `grpcurl` 命令按钮。
- [ ] **Step 4: 更新 `TryRunner.vue`**
  - 接收 `apiProtocol` / `apiGrpcSpec`；为 `graphql` 提供 Query / Variables JSON / OperationName 调试表单并同步至 `localCtx.body` 发往现有请求链路；按协议分别挂载 `TrySseTimeline` / `TryWsConsole` / `TryGrpcCard`；抽屉关闭时安全清理流/连接句柄；**不破坏 `TryRequestCard.vue` 既有形状**。
- [ ] **Step 5: 运行验证**
  - Run: `cd frontend && ./node_modules/.bin/vue-tsc --noEmit && node --experimental-strip-types scripts/try-request-card-shape.test.mts && node --experimental-strip-types scripts/try-request-card.test.mts && node --experimental-strip-types scripts/dark-theme.test.mts && node --experimental-strip-types scripts/no-hardcoded-cjk.test.mts && node --experimental-strip-types scripts/i18n-key-usage.test.mts && node --experimental-strip-types scripts/icon-imports.test.mts`

---

### Task 6: 调用日志多协议筛选展示、用户手册同步与后端核查

**Files:**
- Modify: `frontend/src/views/LogListView.vue`
- Modify: `frontend/src/components/workbench/LogDetailDrawer.vue`
- Modify: `docs/user-manual.md`
- Modify: `docs/user-manual.en.md`
- Check: `backend/src/routers/examples.rs`（`match_test` 兼容性检查）

- [ ] **Step 1: 更新 `LogListView.vue` 与 `LogDetailDrawer.vue`**
  - 筛选栏新增 `protocol` 下拉（复用 `.page-filter-input` 与既有响应栅格，同步 URL 查询与 `onReset`）；表格与详情头使用 `ProtocolBadge`（同时保留原有 `.m-*` CSS 类以过 `chip-contrast.test.mts`）。
- [ ] **Step 2: 同步中英文用户手册 `docs/user-manual.md` 与 `docs/user-manual.en.md`**
  - 增补 GraphQL / SSE / WebSocket / gRPC 配置、规则语法、在线试一试与浏览器限制说明。
- [ ] **Step 3: 核查后端兼容性与跑全量构建/测试守卫**
  - Run: `cd frontend && ./node_modules/.bin/vue-tsc --noEmit && npm run build && node --experimental-strip-types scripts/user-manual-markdown.test.mts && node --experimental-strip-types scripts/user-manual-i18n.test.mts && node --experimental-strip-types scripts/query-bar-responsive.test.mts && node --experimental-strip-types scripts/dark-theme.test.mts && node --experimental-strip-types scripts/chip-contrast.test.mts && node --experimental-strip-types scripts/locales-parity.test.mts && node --experimental-strip-types scripts/no-hardcoded-cjk.test.mts && node --experimental-strip-types scripts/i18n-key-usage.test.mts && node --experimental-strip-types scripts/icon-imports.test.mts && node --experimental-strip-types scripts/guards-registered.test.mts && node --experimental-strip-types scripts/multi-protocol-core.test.mts`
