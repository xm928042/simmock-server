# 服务端团队协作台多协议支持（GraphQL / SSE / WebSocket / gRPC）产品需求文档（PRD）

> **功能标识**：`multi-protocol-workbench-ui`  
> **创建日期**：`2026-12-15`  
> **状态**：`待评审`  
> **涉及仓库**：`simmock-server`  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：
  - `simmock-server` 后端管理路由（[apis.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/apis.rs)、[examples.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/examples.rs)、[logs.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/logs.rs)）以及 Mock 网关（[gateway/mod.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/gateway/mod.rs)、`http_gql.rs`、`sse.rs`、`ws.rs`、`grpc.rs`）已全面支持 `http`、`graphql`、`sse`、`websocket`、`grpc` 五种协议，并已在数据库模型中持久化 `protocol`、`grpc_spec`、`sse_events`、`ws_rules`。
  - 但团队协作台前端（`simmock-server/frontend`）目前仍完全停留在纯 HTTP 形态：
    1. **目录树与创建入口缺失**：[DirectoryTree.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/DirectoryTree.vue) 新建接口对话框无协议选择、固定提交 `method: 'GET'`，树节点只渲染 HTTP Method 徽标，团队成员无法辨识 GraphQL / SSE / WebSocket / gRPC 接口。
    2. **接口详情丢失协议上下文**：[ApiDetailView.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/views/ApiDetailView.vue) 的 `applyApiToForm()` 未回填 `protocol` 与 `grpc_spec`，顶栏缺少协议切换器与 `grpc_spec` 配置区，Mock 地址与 `cURL` 复制按钮未按协议区分生成 `ws://`、`Accept: text/event-stream`、`GraphQL` 负载或 `grpcurl` 命令。
    3. **响应模板与克隆链路断层**：[ExampleEditor.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/ExampleEditor.vue) 无法配置 SSE 事件流帧（`sse_events`）与 WebSocket 双向规则（`ws_rules`），且 [apis.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/apis.ts) 的 `cloneApi()` 与 [examples.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/examples.ts) 的 `cloneExample()` 在克隆时会丢失 `sse_events` / `ws_rules`。
    4. **在线试一试未适配流式与全双工协议**：[TryRunner.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/TryRunner.vue) 只能发一次性 HTTP 请求，开发态 [vite.config.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/vite.config.ts) 的 `/mock` 代理未启用 `ws: true`，导致 5173 入口无法完成 WebSocket 握手。
    5. **调用日志缺少协议维度**：[LogListView.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/views/LogListView.vue) 与 [LogDetailDrawer.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/LogDetailDrawer.vue) 未展示或筛选 `protocol`。

- **目标用户与使用场景**：
  - **前后端/全栈开发者（Member+）**：在浏览器工作台直接创建和调试 GraphQL 查询桩、大模型/实时通知 SSE 流式桩、即时通讯 WebSocket 双向规则桩，以及配置团队共享的 gRPC 契约桩。
  - **测试工程师（Member / Viewer）**：在线使用「试一试」验证 GraphQL 变量匹配、SSE 分帧延迟流推送、WebSocket 建连与消息触发回复，并通过调用日志按协议排查命中明细。
  - **项目负责人 / 管理员（Owner / Admin）**：在不依赖桌面客户端的情况下，通过 Web 控制台完成全协议 Mock 网关的团队协作配置与审阅。

- **核心价值与成功指标**：
  - 实现 5 种协议（`http` / `graphql` / `sse` / `websocket` / `grpc`）在 `simmock-server` 前端的完整识别、配置、克隆与日志可观测性；
  - 针对 `graphql` / `sse` / `websocket` 达成浏览器侧「配置 → 在线试一试 → 网关日志留痕」闭环；
  - 严守当前系统「石墨图纸（Swiss-style）」浅/深双主题视觉语言，确保全部新增 Token 通过 WCAG AA 对比度及全套响应式/主题守卫测试，原有 HTTP 流程零回归。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. **目录树与创建流程多协议化**：支持在新建接口弹窗选择 5 种协议，树节点以统一规范区分协议实心徽标（HTTP 保留 Method 标签，非 HTTP 显示协议徽标 `GQL` / `SSE` / `WS` / `gRPC`）并支持按协议关键字检索（如 `protocol:sse`）。
2. **接口详情多协议上下文与切换**：顶栏支持查看与切换协议（切换带确认提示且不销毁已存协议专属字段），修复 `applyApiToForm` 漏读 `protocol`/`grpc_spec` 问题，支持按协议生成标准调用地址与命令（`curl` / SSE `curl -N` / `websocat` / `grpcurl`），提供 gRPC 专属配置面板（`.proto` 资产关联、`service`、`method_name`、`call_type`、`use_reflection`）。
3. **响应模板多协议编辑与克隆保真**：
   - **GraphQL**：在匹配条件区提供 `operationName` 与 `variables.*` 快捷配置，响应模板预设标准 GraphQL JSON 结构；
   - **SSE**：在响应编辑区提供可视化 `sse_events` 帧序列编辑器（`event` / `id` / `delay_ms` / 模板化 `data`）及 wire-format 预览；
   - **WebSocket**：在匹配条件区提供 `Sec-WebSocket-Protocol` 子协议快捷项，在响应编辑区提供 `ws_rules` 三段式规则编辑器（`on_connect`、`on_message`、`interval_push`）；
   - **gRPC**：支持 JSON 响应载荷编辑与 `grpc-status` / `grpc-message` 元数据快捷配置；
   - 修复 `cloneApi` / `cloneExample` 克隆丢字段缺陷。
4. **在线「试一试」按协议自适应调试**：
   - **GraphQL 模式**：提供 Query、Variables JSON 与 OperationName 专有编辑区；
   - **SSE 模式**：基于 `fetch + ReadableStream` 增量接收并渲染带时间戳的事件帧流，支持手动「停止连接」；
   - **WebSocket 模式**：基于浏览器原生 `WebSocket` 建连/断开、子协议选择、发送文本/二进制消息及双向消息流实时回显，明确提示浏览器协议限制（不支持自定义握手 Header）；
   - **gRPC 模式**：展示清晰的非阻塞引导卡（说明浏览器端不直连 HTTP/2 gRPC 帧，提供 `grpcurl` 一键复制）。
   - 修复 `vite.config.ts` 中 `/mock` 的 `ws: true` 代理配置。
5. **调用日志多协议筛选与详情展示**：补齐 `LogBrief.protocol` 类型声明，在 `LogListView.vue` 增加协议筛选器与列表协议标识，在 `LogDetailDrawer.vue` 展示接口协议徽标。
6. **文档与样式规范同步**：同步更新中英文用户手册，并遵循工作区主题/自适应布局守卫测试。

### 2.2 明确非目标（Non-Goals）
- **不做浏览器原生 gRPC HTTP/2 二进制发包调试**：受限于浏览器 Fetch/XHR 无法控制底层 HTTP/2 Trailer 与 `application/grpc` 帧直连，本期 gRPC 仅提供完整配置态与 `grpcurl` 命令生成，不引入额外的 gRPC-Web 转换代理。
- **不改动 `simmock-core` 与 `simmock-desktop`**：本期所有协议结构均复用 `simmock-core` 已锁定的 `ApiSpec` / `ExampleStub` / `SseEventSpec` / `WsRulesSpec` / `GrpcMethodSpec` 契约，不改变跨端协议格式。
- **不做服务端数据库 DDL 变更**：PostgreSQL 表结构（`simmock_apis`、`simmock_api_examples`、`simmock_logs`）已包含全部所需字段，本期不新增迁移脚本。
- **不改动 AI 工作流执行引擎后端**：仅保持接口与模板页面对 AI 刷新后的协议字段正确回填。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事
- **US-01（创建多协议接口）**：作为 **开发者**，我希望在目录树点击「新建接口」时能够选择 `HTTP`、`GraphQL`、`SSE`、`WebSocket` 或 `gRPC`，系统自动填入合理的方法与路径占位提示，并在目录树中清晰区分协议类型。
- **US-02（配置 SSE 事件流）**：作为 **AI/流式接口测试人员**，我希望在 SSE 接口的响应模板中按顺序编排多条 SSE 帧（设置 `event`、`id`、单帧 `delay_ms` 与包含 `${faker.*}` 的 `data`），并在「试一试」抽屉中实时看到事件一帧帧推送过来，随时点击停止。
- **US-03（配置 WebSocket 双向规则）**：作为 **IM/推送业务开发者**，我希望在 WebSocket 接口模板中配置建连自动推送帧（`on_connect`）、收到特定消息时的多条延迟回复（`on_message`）以及定时心跳推送（`interval_push`），并在「试一试」抽屉中真实建连发送消息验证回复。
- **US-04（配置 GraphQL 桩）**：作为 **前端开发者**，我希望按 `operationName` 与 `variables` 区分不同的 GraphQL 响应模板，并在「试一试」抽屉用 GraphQL Query + Variables 编辑器直接向网关发请求验证命中结果。
- **US-05（配置 gRPC 桩与导出命令）**：作为 **微服务开发者**，我希望在服务端给 gRPC 接口绑定已上传的 `.proto` 资产、填写服务名/方法名/调用模式与 `grpc-status` 元数据，并一键复制 `grpcurl` 命令在终端联调。
- **US-06（按协议排查调用日志）**：作为 **测试工程师**，我希望在调用日志页面按 `protocol` 筛选 `sse` / `websocket` / `graphql` / `grpc` 请求，并在日志详情中一眼识别本次请求走的是哪种协议。

### 3.2 端到端业务流程与状态机

```mermaid
flowchart TD
    A["用户创建或打开接口"] --> B["选择/识别接口 protocol"]
    B -->|"http"| C["HTTP 表单与响应正文编辑"]
    B -->|"graphql"| D["POST 锁定/推荐 + operationName/variables 匹配条件"]
    B -->|"sse"| E["GET/POST 路径配置 + sse_events 帧序列编辑器"]
    B -->|"websocket"| F["GET 锁定 + Sec-WebSocket-Protocol + ws_rules 三段规则"]
    B -->|"grpc"| G["POST 锁定 + grpc_spec 绑定 .proto + grpc-status 头"]
    C & D & E & F & G --> H["保存接口与 Stub 模板至 PostgreSQL"]
    H --> I{"打开「试一试」抽屉"}
    I -->|"http / graphql"| J["Fetch 请求调试 + 完整响应展示"]
    I -->|"sse"| K["Fetch 流式读取 + 逐帧时间线 + 停止控制"]
    I -->|"websocket"| L["原生 WebSocket 建连 + 双向实时消息流"]
    I -->|"grpc"| M["展示浏览器能力说明 + 复制 grpcurl 命令"]
    J & K & L --> N["Mock 网关落盘 protocol 日志并可在日志页筛选查看"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 新建接口协议选择 | `DirectoryTree.vue` 新建接口弹窗新增「协议类型」分段/选择器，支持 `http`（默认）、`graphql`、`sse`、`websocket`、`grpc`；选定非 HTTP 协议时自动设置推荐 `method`（`graphql`→`POST`、`sse`→`GET`、`websocket`→`GET`、`grpc`→`POST`）与路径占位提示（如 `/graphql`、`/events`、`/ws/chat`、`pkg.Service/Method`）。 |
| `FR-02` | 目录树协议辨识与检索 | 左侧目录树节点对 `http` 保持现行 Method 标签；对 `graphql`、`sse`、`websocket`、`grpc` 在标签位展示对应协议实心徽标（`GQL`、`SSE`、`WS`、`gRPC`），悬停 tooltip 展示完整协议、方法与路径。搜索框支持 `protocol:<val>`（如 `protocol:ws` / `protocol:sse`）与已有 `method:` 过滤语法组合检索。 |
| `FR-03` | 接口详情协议切换与字段保真 | `ApiDetailView.vue` `applyApiToForm` 正确载入 `protocol` 与 `grpc_spec`。顶栏地址行新增协议选择器；编辑者切换协议前弹二次确认，确认后仅切换当前编辑视图与自动调整推荐 `method`（`grpc`/`graphql` 置 `POST`，`websocket` 置 `GET`，`sse` 仅允许 `GET`/`POST` 否则重置 `GET`），不主动清空已有 `sse_events`/`ws_rules`/`grpc_spec` 数据；若切为 `grpc`，保存路径不强制补前导 `/`（与后端 `normalize_api_path` 对齐）。 |
| `FR-04` | 多协议 Mock 地址与命令复制 | 顶栏「Mock 调用」根据协议展示正确端点 URL：`websocket` 自动将 `http://` 转为 `ws://`、`https://` 转为 `wss://`，其余协议使用 `http(s)://`。右侧命令复制按钮按协议自适应：`http` 生成 `curl -i`；`graphql` 生成含 `{"query":...,"variables":{}}` 的 `POST` `curl`；`sse` 生成 `curl -N -H 'Accept: text/event-stream'`；`websocket` 生成 `websocat` 命令；`grpc` 生成 `grpcurl -plaintext` 命令。 |
| `FR-05` | gRPC 接口规范表单 | 当 `protocol === 'grpc'` 时，在页头 `.ad-meta-grid` 下方展示紧凑 `grpc_spec` 配置带：从项目资源库加载 `.proto` 文件供下拉选择 `proto_asset_key`（无 `.proto` 资产时提供跳转/提示），输入 `service`、`method_name`，通过四态分段控件选择 `call_type`（`unary` / `server_streaming` / `client_streaming` / `bidi_streaming`），勾选 `use_reflection`；支持从 `service` + `method_name` 一键同步填充路径 `/service/method_name`。 |
| `FR-06` | GraphQL 匹配条件与响应模板 | 当 `protocol === 'graphql'` 时，在 `ExampleEditor` 的匹配条件页签顶部增加「GraphQL 匹配快捷项」：直接编辑 `operationName`（映射到后端 `match_body['operationName']`）与变量路径 `variables.<key>`（映射到 `match_body['jsonpath:$.variables.<key>']`），与通用 `match_body` 双向同步无重复覆盖；新建模板默认提供 `{"data": {}, "errors": []}` 示例体。 |
| `FR-07` | SSE 事件流编辑器与预览 | 当 `protocol === 'sse'` 时，`ExampleEditor` 响应页签在响应体区提供模式切换或直显「SSE 事件流（`sse_events`）」编辑器：支持添加、删除、上移/下移事件帧；每帧包含 `event`（可空）、`id`（可空）、`delay_ms`（数字 `0~30000`）、`data`（支持模板表达式 `${...}` 与变量联想/片段插入）；右侧实时预览同步拼接为标准 SSE wire-format（`id:` / `event:` / 逐行 `data:` + 空行）并支持一键渲染预览。 |
| `FR-08` | WebSocket 规则编辑器 | 当 `protocol === 'websocket'` 时：匹配条件页签新增 `Sec-WebSocket-Protocol` 子协议快捷输入（同步到 `match_headers['sec-websocket-protocol']`）；响应页签切换为「WebSocket 规则（`ws_rules`）」三段式编辑区：① 建连推送（`on_connect` 帧列表，每帧选 `text`/`binary` 与模板载荷）；② 消息匹配回复（`on_message` 规则列表，选 `MatchOperator`、匹配值、`reply_delay_ms` `0~30000` 及多条回复帧）；③ 定时推送（`interval_push` 启用开关、间隔 `10~30000ms`、模板载荷）。Binary 帧提供 `base64:` 前缀提示说明。 |
| `FR-09` | 克隆保真与乐观锁兼容 | `cloneApi` 与 `cloneExample` 必须完整透传 `protocol`、`grpc_spec`、`sse_events`、`ws_rules`；`ExampleEditor` 快照对比（`hasUnsavedChanges`）与历史版本快照回显/对比同步包含 `sse_events` 与 `ws_rules` 字段。 |
| `FR-10` | TryRunner 多协议调试 | `TryRunner.vue` & `TryRequestCard.vue` 根据当前接口 `protocol` 自适应：<br>- **GraphQL**：展示 Query（GraphQL 文本）+ Variables（JSON）+ OperationName 输入并组装请求体发向网关；<br>- **SSE**：支持 `GET`/`POST`，发请求时强制带上 `Accept: text/event-stream`，用 `fetch + ReadableStream` 增量解析 `event`/`id`/`data` 帧渲染带相对耗时（`+ms`）的事件时间线，展示连接状态与「停止」按钮（`AbortController`）；<br>- **WebSocket**：地址使用 `ws://`/`wss://`，支持输入可选 `Sec-WebSocket-Protocol`、点击「连接/断开」、发送 `Text`/`Binary` 消息，实时渲染带方向标记（`↑ 发送` / `↓ 接收` / `● 系统`）与时间戳的消息流；顶部给出浏览器不支持自定义握手 Header 的提示；<br>- **gRPC**：禁用不可用的浏览器发包并展示引导说明卡 + `grpcurl` 一键复制按钮。 |
| `FR-11` | 调用日志协议维度补齐 | `LogBrief` 与 `LogDetail` 接口补齐 `protocol?: string`；`LogListView.vue` 筛选区增加「协议（Protocol）」下拉（`http`/`graphql`/`sse`/`websocket`/`grpc`），表格新增协议徽标渲染（HTTP 显示 Method，非 HTTP 同步显示协议标识或协议+状态）；`LogDetailDrawer.vue` 头部请求行展示协议徽标。 |

### 4.1 桌面端交互规格（`simmock-desktop`）
- 本期不涉及桌面端变更（服务端 UI 对齐多协议能力，保持与桌面端相同的协议语义与核心字段名）。

### 4.2 服务端与团队协作规格（`simmock-server`）
- **团队协作台权限可见性**：
  - `Viewer`：可在目录树、接口详情、模板编辑器、调用日志中**只读查看** 5 种协议的配置（含 `sse_events`、`ws_rules`、`grpc_spec`），并可使用 `TryRunner`（仅发往 Mock 网关，遵循 `Viewer+` 对 `match-test` 与 Mock 端点的访问规则）。
  - `Member` / `Admin` / `Owner`：可创建多协议接口、切换协议、编辑 `sse_events` / `ws_rules` / `grpc_spec` 并保存。
- **审计日志兼容**：`PATCH /api/projects/{project_ref}/apis/{api_id}` 与 `POST/PATCH .../examples` 已由后端自动写入 `snapshot_before`/`snapshot_after`，前端修改协议或 `sse_events` / `ws_rules` / `grpc_spec` 后无需额外前端审计调用，即可在审计日志 `AuditDiff` 中看到完整对比与一键还原。

### 4.3 CLI 行为规格（`simmock-cli`）
- 本期不涉及 CLI 变更。

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）
- 本期**不修改** `simmock-core` 任何 crate 与 `schemas/simmock-project.schema.json`。
- 前端 TypeScript 类型定义严格对齐 [simmock-protocol/src/model.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-core/crates/simmock-protocol/src/model.rs#L135-L375)：
  - `ProtocolKind`: `'http' | 'graphql' | 'sse' | 'websocket' | 'grpc'`
  - `GrpcMethodSpec`: `{ proto_asset_key: string; service: string; method_name: string; call_type: GrpcCallType; use_reflection?: boolean }`
  - `SseEventSpec`: `{ event: string; id?: string | null; delay_ms: number; data: string }`
  - `WsRulesSpec`: `{ on_connect: WsFrameSpec[]; on_message: WsOnMessageRule[]; interval_push?: WsIntervalPushSpec | null }`

### 5.2 桌面端宿主与存储（`simmock-desktop`）
- 本期无变更。

### 5.3 服务端存储与接口（`simmock-server`）
- **PostgreSQL DDL 变动**：**无新增 DDL 变动**（现有表 `simmock_apis.protocol`、`simmock_apis.grpc_spec`、`simmock_api_examples.sse_events`、`simmock_api_examples.ws_rules`、`simmock_logs.protocol` 已在 `simmock_schema.sql` 中就绪）。
- **后端路由核查与微调边界**：
  - `GET/POST/PATCH /api/projects/{project_ref}/apis` 已支持 `protocol` 与 `grpc_spec`。
  - `GET/POST/PATCH .../examples` 已支持 `sse_events` 与 `ws_rules`（校验为数组/对象或 `null`）。
  - `GET /api/projects/{project_ref}/logs` 已支持 `?protocol=...` 筛选并返回 `protocol` 字段。
  - **实施期需核查项**：[examples.rs](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/backend/src/routers/examples.rs#L1605) 的 `match_test` 当前主要调用通用 `match_stub`，实施期需核实其对 `graphql`（`operationName`/`variables`）和 `websocket`（`sec-websocket-protocol`）的匹配结果提示是否一致，若存在误差应在后端路由做最小适配并补单测。
- **Vite 开发代理配置**：[vite.config.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/vite.config.ts#L75-L78) 中 `/mock` 代理需补充 `ws: true`，确保本地 `5173` 开发环境可真实建立 WebSocket 连接。

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **协议切换边界** | 用户在非空模板下将接口从 `sse` 切到 `http` 或 `websocket` | 弹出确认框提示「切换协议将切换编辑视图，已保存的协议专属配置会保留在底层数据中，确认切换？」，取消则回滚下拉值；确认后自动校正兼容 Method。 |
| **延迟超限校验** | SSE `delay_ms` 或 WS `reply_delay_ms` / `interval_push.interval_ms` 超出范围 | 前端输入框限制 `0..30000`（`interval_push.interval_ms` 开启时限制 `10..30000`），并提示网关单帧/单次最大延迟上限为 `30,000 ms`（与后端 `MAX_GATEWAY_DELAY_MS` 对齐）。 |
| **SSE 空事件流** | `sse_events` 为空数组且 `response_body` 也为空 | 提示用户至少配置 1 条 SSE 帧（或保存为 `[]` 时说明网关将立即返回空流并结束）。 |
| **WS 二进制帧输入** | WS 发送或配置 `binary` 帧时，内容含非 `base64:` 文本或无效 base64 | 明确提示支持 `base64:<编码串>` 格式或普通 UTF-8 文本转字节（与后端 `ws.rs` 行为一致）；TryRunner 发送无效 `base64:` 时阻止发送并给出双语报错。 |
| **WS 浏览器握手 Header 限制** | 用户在 WebSocket 接口配置了自定义握手 Header 并在 TryRunner 调试 | 浏览器原生 `new WebSocket(url, protocols)` 不允许携带任意自定义 HTTP Header；界面显式提示「浏览器原生 WebSocket 不支持自定义请求头，若需测试 Header 匹配请使用 Query、Sec-WebSocket-Protocol 或复制 websocat 命令」。 |
| **gRPC 未绑定 `.proto` 资产** | 项目资源库尚无 `.proto` 文件，或 `service`/`method_name` 为空 | 资源库选择器展示空态引导（「暂无 .proto 资产，请先在资源库上传 .proto 文件」）；允许先保存草稿或手动填写，但提醒网关调用时需项目内存在有效 `.proto` 描述符。 |
| **SSE / WS 连接异常断开** | TryRunner 中途网关返回 404/400 JSON 错误或网络中断 | SSE 模式自动解析非 `text/event-stream` 的 JSON 错误体并结构化展示双语错误；WS 模式捕获 `onerror` / `onclose(code, reason)` 并在消息流中写入系统状态条，自动释放定时器与连接句柄。 |
| **组件卸载资源清理** | SSE 接收中或 WS 连接中用户关闭 TryRunner 抽屉或切换路由 | `onBeforeUnmount` 与抽屉关闭事件自动调用 `AbortController.abort()` / `ws.close()`，杜绝后台悬挂连接与内存泄漏。 |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：
  - TryRunner 中生成的 `curl` / `websocat` / `grpcurl` 复制命令不主动内嵌用户登录 JWT；若涉及项目 Mock Token，沿用现行请求头变量占位或用户显式输入，不从密钥库回填明文。
  - SSE 与 WebSocket 帧载荷均走后端现有 `scrub_text_with_secret_values` 脱敏链路，前端渲染一律以纯文本/受控高亮渲染（禁止对不可信载荷使用未转义 `v-html`）。
- **权限与 RBAC 矩阵**：
  - `Viewer`：仅只读查看多协议配置与使用 TryRunner 发起试运行，所有创建、切换协议、编辑与克隆入口禁用并带只读 tooltip。
  - `Member` / `Admin` / `Owner`：可执行全部多协议增删改、克隆与试运行操作。
- **出站与防自循环安全**：
  - 浏览器 TryRunner 请求统一经同源 `/mock/{project_code}/...` 转发至后端 Mock 网关，受后端现有 `ServerStrictPolicy` 出站防护与 `MAX_GATEWAY_DELAY_MS`（30s）限制约束。
- **性能与渲染护栏**：
  - SSE / WebSocket 在 TryRunner 中的实时消息列表限制前端内存窗口（如保留最近 `500` 条消息，超出时提示已截断早期帧）并使用虚拟/轻量 DOM 列表，避免高频推送导致页面卡顿；
  - `ExampleEditor.vue` 中的 SSE/WS 编辑器遵循既有的 `:lazy="true"` 按需挂载策略，未切换到的协议不实例化多余 Monaco 编辑器。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T1`（常规前端组件与页面逻辑及轻量代理配置调整；若实施期需微调后端 `match_test` 判定层则自动升档为 `T2`）。
- **Golden Tests 增量用例**：本期不改动 `simmock-core`，无需新增 `golden_tests/`（保持现有基线 100% 通过）。
- **端到端验收清单**：
  - [ ] `DirectoryTree` 支持 5 种协议创建、徽标区分渲染与 `protocol:` 过滤检索；
  - [ ] `ApiDetailView` 完整回显/保存 `protocol` 与 `grpc_spec`，切换协议带确认提示与 Method 自适应，5 协议 Mock URL 与命令复制（`curl`/`websocat`/`grpcurl`）全部可用；
  - [ ] `ExampleEditor` 完整支持 GraphQL 匹配快捷项、SSE `sse_events` 帧编辑与 wire-format 预览、WebSocket `ws_rules` 三段式规则编辑、gRPC `grpc-status` 元数据配置；
  - [ ] `cloneApi` 与 `cloneExample` 克隆后 `protocol`、`grpc_spec`、`sse_events`、`ws_rules` 100% 保留；
  - [ ] `TryRunner` 在 GraphQL、SSE（含流式接收与停止）、WebSocket（含建连、双向收发、定时推流接收、断连清理）、gRPC（引导与复制）均通过浏览器实测（唯一前端入口 `http://localhost:5173`）；
  - [ ] `LogListView` 与 `LogDetailDrawer` 支持按 `protocol` 筛选与展示；
  - [ ] 前端守卫与构建全绿：`vue-tsc --noEmit`、`npm run build`、`dark-theme.test.mts`、`page-style.test.mts`、`mp-ops.test.mts`、`npm run test:audit-adaptive`；
  - [ ] 中英文用户手册 [user-manual.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.md) 与 [user-manual.en.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/user-manual.en.md) 同步更新。

---

## 9. 依赖、风险与拓扑交付计划

- **拓扑交付顺序**：
  1. **Phase 0（本轮）**：PRD 与技术/样式设计文档评审锁版；
  2. **Phase 1（数据契约与开发代理）**：修复 `ApiItem` / `ApiExample` / `LogBrief` TS 类型、`cloneApi` / `cloneExample` 保真、`applyApiToForm` 补齐、`vite.config.ts` 开启 `ws: true`，补充全局主题 CSS Token 并过 `dark-theme.test.mts`；
  3. **Phase 2（核心编辑工作台）**：完成 `DirectoryTree` 协议创建与徽标、`ApiDetailView` 协议切换与 `grpc_spec` 表单、`ExampleEditor` GraphQL/SSE/WS 专属编辑区与实时预览；
  4. **Phase 3（在线调试与日志可观测性）**：完成 `TryRequestCard` + `TryRunner` 协议自适应调试、`LogListView` + `LogDetailDrawer` 协议筛选与展示；
  5. **Phase 4（手册同步与全量验收）**：同步中英文用户手册、i18n 双语词条，在 `:5173` 完成端到端实测与全套守卫/构建验收。
- **已知风险与缓解措施**：
  - **CSS 静态守卫与对比度误报风险**：`dark-theme.test.mts` 与 `page-style.test.mts` 对 `--mp-chip-*` 覆盖完整性与对比度有硬性解析检查；缓解措施为所有新徽标色严格成对写入 `theme.css` 与 `dark.css` 并实算 WCAG ≥ 4.5:1。
  - **组件体积膨胀风险**：`ExampleEditor.vue` 已有近 6000 行、`TryRunner.vue` 近 2000 行；缓解措施为将 `SseEventsEditor`、`WsRulesEditor`、`GrpcSpecBar`、`TrySseTimeline`、`TryWsConsole` 拆分为独立子组件，严禁把逻辑全塞回巨型单文件组件。
- **待决问题（Open Questions）**：
  - 实施期需核实 `POST .../examples/{id}/match-test` 后端对 GraphQL `operationName` / `variables` 的干跑评分是否与网关 `http_gql.rs` 完全一致；若不一致，在 Phase 2 前以独立后端修复补充对齐。
