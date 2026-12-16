# 服务端前端多协议工作台技术方案与视觉样式规范

> **对应 PRD**：[2026-12-15-multi-protocol-workbench-ui.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/docs/prd/2026-12-15-multi-protocol-workbench-ui.md)  
> **创建日期**：`2026-12-15`  
> **设计基调**：Minimalism / Swiss-style「石墨图纸」（复用并严格对齐 [theme.css](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/styles/theme.css) 与 [dark.css](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/styles/dark.css)）

---

## 1. 现状诊断与技术方案比选

### 1.1 现状核心断层清单

通过代码核查确认，`simmock-server` 后端全协议内核已就绪，前端存在以下结构性断层：

| 模块 | 文件位置 | 现状问题 |
| :--- | :--- | :--- |
| API 契约与克隆 | [apis.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/apis.ts) | `ApiItem.protocol` 为弱类型 `string`，`cloneApi()` 未透传 `sse_events` 与 `ws_rules` |
| Example 契约与克隆 | [examples.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/examples.ts) | `ApiExample` 缺失 `sse_events`、`ws_rules`；`cloneExample()` 丢失两字段 |
| 目录树与新建弹窗 | [DirectoryTree.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/DirectoryTree.vue) | 仅渲染 HTTP Method 标签；新建接口弹窗写死 `method: 'GET'`，未传 `protocol` |
| 接口详情页 | [ApiDetailView.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/views/ApiDetailView.vue) | `applyApiToForm()` 漏拷贝 `protocol` 与 `grpc_spec`；无协议切换器、无 `grpc_spec` 表单、无协议化 URL/命令生成 |
| 响应模板编辑器 | [ExampleEditor.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/ExampleEditor.vue) | 仅支持单次 HTTP 响应头/体；无法编辑 `sse_events` / `ws_rules`，无 GraphQL 匹配快捷项 |
| 在线试一试 | [TryRunner.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/TryRunner.vue)、[TryRequestCard.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/TryRequestCard.vue) | 仅发送一次性 HTTP `fetch`；缺少 GraphQL 专用编辑、SSE 流式帧时间线、WS 全双工控制台及 gRPC 引导 |
| 日志与筛选 | [logs.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/logs.ts)、[LogListView.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/views/LogListView.vue)、[LogDetailDrawer.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/LogDetailDrawer.vue) | `LogBrief` 未声明 `protocol`；筛选栏与详情抽屉未展示/过滤协议 |
| 开发态代理 | [vite.config.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/vite.config.ts) | `/mock` 代理未设置 `ws: true`，导致 5173 入口无法完成 WebSocket 升级 |

### 1.2 架构方案比选

- **方案 A：为每种协议复制独立的页面路由与编辑器（如 `WsDetailView`、`SseDetailView`）**
  - 缺点：需要拆分或重写 `ApiDetailView` / `ExampleEditor` 现有的版本对比、防并发锁、快捷键保存、AI 助手页桥接、环境变量联想等复杂逻辑，维护 5 套页面极易产生行为漂移，不符合工作台统一心智模型。
- **方案 B（采用）：壳层统一 + 协议自适应插槽（Protocol-Adaptive Shell & Slots）**
  - 保留 `WorkbenchView` → `ApiDetailView` → `ExampleEditor` / `TryRunner` 主框架与状态流（缓存、乐观锁 `If-Match`、未保存检测、AI 页桥、暗黑主题全部零成本复用）。
  - 抽离纯协议元信息映射表（`utils/protocolMeta.ts`）与高内聚协议子组件（`GrpcSpecBar.vue`、`SseEventsEditor.vue`、`WsRulesEditor.vue`、`GraphqlMatchHelper.vue`、`TrySseTimeline.vue`、`TryWsConsole.vue`），通过 `protocol` 驱动视图插槽切换与保存负载组装。
  - **结论**：选择方案 B，对既有稳定模块侵入最小，且彻底避免大文件继续膨胀。

---

## 2. 数据契约与模块拆分设计

### 2.1 TypeScript 契约统一（对齐 `simmock-core`）

在 [apis.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/apis.ts) 与 [examples.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/api/examples.ts) 严格定义以下类型：

```ts
export type ApiProtocol = 'http' | 'graphql' | 'sse' | 'websocket' | 'grpc'
export type GrpcCallType = 'unary' | 'server_streaming' | 'client_streaming' | 'bidi_streaming'

export interface GrpcMethodSpec {
  proto_asset_key: string
  service: string
  method_name: string
  call_type: GrpcCallType
  use_reflection?: boolean
}

export interface SseEventSpec {
  event: string
  id?: string | null
  delay_ms: number
  data: string
}

export type WsFrameType = 'text' | 'binary'

export interface WsFrameSpec {
  frame_type: WsFrameType
  payload: string
}

export interface WsOnMessageRule {
  match_operator: string
  match_value: string
  reply_delay_ms: number
  replies: WsFrameSpec[]
}

export interface WsIntervalPushSpec {
  enabled: boolean
  interval_ms: number
  payload: string
}

export interface WsRulesSpec {
  on_connect: WsFrameSpec[]
  on_message: WsOnMessageRule[]
  interval_push?: WsIntervalPushSpec | null
}
```

### 2.2 前端模块结构规划

```text
frontend/src/
├── utils/
│   ├── protocolMeta.ts        # 5 协议标签、徽标短名、默认 method、path 占位、命令生成器（curl/websocat/grpcurl）
│   ├── mockUrl.ts             # 扩展 buildProtocolMockUrl(project, path, protocol) 支持 ws:// / wss://
│   └── sseParser.ts           # 增量 SSE chunk 解析器（供 TrySseTimeline 与单测共享）
├── components/workbench/
│   ├── ProtocolBadge.vue      # 统一协议/方法徽标组件（DirectoryTree / LogListView / LogDetailDrawer 共用）
│   ├── GrpcSpecBar.vue        # ApiDetailView 顶栏 gRPC 专属配置条（绑定 .proto 资产、service/method、call_type）
│   ├── GraphqlMatchHelper.vue # ExampleEditor 匹配区 GraphQL operationName / variables.* 快捷构建器
│   ├── SseEventsEditor.vue    # ExampleEditor 响应区 SSE 帧序列编辑器 + wire-format 预览生成
│   ├── WsRulesEditor.vue      # ExampleEditor 响应区 WebSocket 三段规则编辑器（on_connect/on_message/interval_push）
│   ├── TrySseTimeline.vue     # TryRunner SSE 流式连接控制器与帧时间线
│   └── TryWsConsole.vue       # TryRunner WebSocket 建连/发消息/双向消息流控制台
└── locales/{zh-CN,en}/        # 新增多协议 UI 双语词条（零硬编码中文）
```

### 2.3 协议行为差异矩阵

| 维度 | `http` | `graphql` | `sse` | `websocket` | `grpc` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Method 约束** | 全 HTTP Method | 推荐/默认 `POST`（可切 `GET`） | 默认 `GET`（仅允许 `GET`/`POST`） | 锁定 `GET`（握手固定） | 锁定 `POST`（HTTP/2 映射） |
| **Path 规范化** | `exact`/`template` 自动补 `/` | 同左 | 同左 | 同左 | 不强制前导 `/`（支持 `pkg.Svc/Method`） |
| **Match 条件区** | Header / Query / Path / Body | 增加 `operationName`、`variables.*` 快捷区 | 标准 Header / Query / Path / Body | 增加 `Sec-WebSocket-Protocol` 快捷项，隐藏无关 Body 干扰 | Metadata(Headers) + JSON Body |
| **Response 编辑区** | 状态码 + 延迟 + Headers + Body/Asset | 默认 JSON `{"data":{},"errors":[]}` | 状态码 + 初始延迟 + Headers + **`sse_events` 帧编辑器** | 握手状态码(101) + Headers + **`ws_rules` 三段编辑器** | 响应 JSON Body + `grpc-status`/`grpc-message` 快捷头 |
| **Mock URL 协议头** | `http(s)://` | `http(s)://` | `http(s)://` | `ws(s)://` | `http(s)://`（展示服务端地址） |
| **复制命令** | `curl -i` | `curl -i -X POST` GraphQL JSON | `curl -N -H 'Accept: text/event-stream'` | `websocat <ws-url>` | `grpcurl -plaintext ...` |
| **TryRunner 模式** | 标准 HTTP 请求/响应 | Query + Variables 专用编辑器 | `fetch + ReadableStream` 实时帧流 + 停止 | 原生 `WebSocket` 建连 + 双向消息流 | 不可发包，展示能力说明与 `grpcurl` 复制 |

---

## 3. 与当前系统前端设计语言对齐的视觉与样式规范

本系统采用 **Minimalism / Swiss-style「石墨图纸」** 设计语言，核心视觉纪律如下：
1. **颜色分工克制**：中性冷石墨灰板承载界面骨架（浅色画布 `#f8fafc` / 卡片 `#ffffff`，深色画布 `#17181b` / 卡片 `#1d1e22`）；主按钮与激活态分段控件采用**反色墨面**（浅色墨底纸字、深色羊皮纸底墨字），数据蓝（`#2f6690` / `#8fb3d9`）只用于链接、焦点与代码语义。
2. **双主题唯一真源**：所有色彩、徽标、代码区变量必须成对定义在 [theme.css](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/styles/theme.css) `:root` 与 [dark.css](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/styles/dark.css) `:root[data-theme="dark"]`，禁止在 `.vue` scoped CSS 中硬编码颜色字面量（保证通过 `dark-theme.test.mts` 与 `page-style.test.mts`）。
3. **代码与暗黑工作卡体系**：编辑器、帧载荷、TryRunner 消息区统一消费 `--code-*` 系列 token（浅色 GitHub Light `#fafbfc` / `#24292f`，深色石墨代码底），确保一键切换代码浅/深主题时无「白块刺眼」问题。

### 3.1 新增协议徽标 Token 体系（实算 WCAG AA ≥ 4.5:1）

沿用现有 `--mp-chip-{method}` 与 `--mp-chip-{method}-solid` 双层结构：文字/描边取前者的明度档，白字实心徽标底取 `-solid` 档（深色模式下保持低明度底以保障 `#ffffff` 文字对比度 ≥ 4.5:1）：

| 协议键 | 展示文本 | 浅色文字 / Solid 底 (`theme.css`) | 浅色白字对比度 | 深色文字 (`dark.css`, 对 `#1d1e22`) | 深色 Solid 底 (`dark.css`, 对 `#fff`) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `http` | 保留 HTTP Method | `--mp-chip-proto-http: #475569` | 7.58:1 | `--mp-chip-proto-http: #c9d1d9` (11.1:1) | `--mp-chip-proto-http-solid: #484f58` (8.27:1) |
| `graphql` | `GQL` | `--mp-chip-proto-graphql: #9d174d` | 8.60:1 | `--mp-chip-proto-graphql: #f08ab8` (7.50:1) | `--mp-chip-proto-graphql-solid: #8f1d4e` (8.90:1) |
| `sse` | `SSE` | `--mp-chip-proto-sse: #0f766e` | 5.50:1 | `--mp-chip-proto-sse: #5eead4` (11.4:1) | `--mp-chip-proto-sse-solid: #115e59` (7.60:1) |
| `websocket` | `WS` | `--mp-chip-proto-ws: #5b3a9e` | 8.20:1 | `--mp-chip-proto-ws: #b8a0f0` (7.30:1) | `--mp-chip-proto-ws-solid: #553894` (8.70:1) |
| `grpc` | `gRPC` | `--mp-chip-proto-grpc: #2c5282` | 7.90:1 | `--mp-chip-proto-grpc: #93c5fd` (9.80:1) | `--mp-chip-proto-grpc-solid: #2b4c7e` (8.50:1) |

- **字体与尺寸约束**（对齐 [DirectoryTree.vue](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/components/workbench/DirectoryTree.vue#L1301-L1309)）：
  - 徽标字体固定 `11px`、`font-weight: 700`、`padding: 1px 5px`、`border-radius: 3px`、`letter-spacing: 0.4px`（不低于 `11px`，避免触发 `undersized-ui-text` 守卫）。
  - **目录树单徽标排布**：侧栏节点行宽受限，禁止同时堆叠「协议徽标 + HTTP Method 徽标」。`http` 接口显示 `GET`/`POST` 等 Method 标签；非 HTTP 接口在左侧同位置显示 `GQL` / `SSE` / `WS` / `gRPC` 实心徽标，tooltip 展示 `WS · GET /ws/chat`。

### 3.2 界面布局与文本线框图

#### (1) 新建接口弹窗（`DirectoryTree.vue`）

```text
┌─ 新建接口 ───────────────────────────────────────────────┐
│ 协议类型                                                 │
│ [ HTTP ] [ GraphQL ] [ SSE ] [ WebSocket ] [ gRPC ]      │  <-- el-radio-group (反色墨面选中)
│                                                          │
│ 请求方法（按协议动态联动）    接口路径                     │
│ [ POST ▾ ]                 [ /graphql                 ]  │  <-- gRPC/WS 下 method 只读灰底
│                                                          │
│ 接口名称                                                 │
│ [ graphql                                             ]  │
│                                      [ 取消 ]  [ 创建 ]   │
└──────────────────────────────────────────────────────────┘
```

#### (2) 接口详情顶栏（`ApiDetailView.vue`）

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ 实时对话流接口                                          #a1b2c3d4 [ 保存 ] │
│ [ SSE ▾ (116px) ] [ GET ▾ (88px) ] [ /events/chat                     ] │  <-- .ad-addr-row
│ 备注：流式返回对话 token 帧                                               │
├─────────────────────────────┬──────────────────────┬────────────────────┤
│ MOCK 调用                    │ 路由匹配              │ 优先级              │
│ ws/http://.../mock/p/events │ [ 精确匹配 ▾ ]       │ [ 0            ]   │
│                     [cURL]  │                      │                    │
└─────────────────────────────┴──────────────────────┴────────────────────┘
│ (仅 protocol === 'grpc' 时展开紧凑配置带)                                  │
│ .proto 资产 [ chat.proto ▾ ] | Service [ chat.Chat ] | Method [ Stream ] │
│ 调用模式 [Unary][Server][Client][Bidi] | [✓] 允许服务端反射  [同步路径]   │
└─────────────────────────────────────────────────────────────────────────┘
```

#### (3) SSE 事件流编辑器（`ExampleEditor.vue` → `SseEventsEditor.vue`）

复用 `.ee-card`（`--code-bg` 代码底卡）与头部工具条（`.ee-sub-tabs--in-card`），左侧为紧凑有序帧列表，右侧继续沿用 `ExampleEditor` 实时预览区展示渲染后的 wire-format：

```text
┌─ 响应模板卡头部：[ 响应头 ] [ SSE 事件流 3 ]        [+ 添加帧] [函数库] [主题] ┐
├──────────────────────────────────────────────────────────────────────────┤
│  #1  event: [ message      ]  id: [ {{idx}} ]  delay_ms: [ 120   ] [↑↓✕] │
│      data:  {"delta": "${faker.lorem.word()}", "done": false}            │
├──────────────────────────────────────────────────────────────────────────┤
│  #2  event: [ done         ]  id: [         ]  delay_ms: [ 50    ] [↑↓✕] │
│      data:  [DONE]                                                       │
└──────────────────────────────────────────────────────────────────────────┘
```

- 序号 `#1`、`#2` 使用 `font-variant-numeric: tabular-nums` 等宽编号，贴于左侧 `28px` 轨道；
- 每帧的 `data` 输入区绑定 `--code-bg-soft` 与 `--code-border`，支持复用 `VarTextArea` 的 `${...}` 变量自动补全；
- 超出 `30000ms` 在输入框下给出 `--mp-color-warning` 紧凑行内提示，不弹窗打断输入。

#### (4) WebSocket 规则编辑器（`ExampleEditor.vue` → `WsRulesEditor.vue`）

在响应卡头部二级切换（复用 `.ee-sub-tabs--in-card` 风格）：`[ 握手响应头 ]` `[ 建连推送 (N) ]` `[ 消息回复 (N) ]` `[ 定时推送 ]`：

- **建连推送（`on_connect`）**：帧列表（每项：`[ Text ▾ / Binary ]` + 载荷模板编辑器 + 删除/排序）。
- **消息回复（`on_message`）**：规则折叠/展开卡（匹配算子 `[ contains ▾ ]` + 匹配值 + `reply_delay_ms` + 回复帧子列表），`MatchOperator` 复用 [matchOps.ts](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/simmock-server/frontend/src/utils/matchOps.ts)。
- **定时推送（`interval_push`）**：顶部开关（`enabled`）+ 间隔输入（`10 ~ 30000 ms`）+ 载荷模板编辑器。

#### (5) TryRunner 在线调试面板（`TryRunner.vue` + `TryRequestCard.vue`）

- **SSE 模式**：请求卡顶行显示 `SSE` 徽标 + 可选 `GET`/`POST` + 路径 + `[ 开始接收 ] / [ 停止 ]` 主按钮；下方响应区以等宽时间线展示接收帧：
  - 状态条：`● 接收中 (已收 4 帧 · 1.24s)` / `● 已完成 (共 5 帧)` / `● 已手动停止`；
  - 帧列表每条左侧固定 `+120ms` 时间偏移列 + `event` 小标签 + 格式化 `data` 块（自动识别 JSON 缩进）。
- **WebSocket 模式**：请求卡顶行显示 `WS` 徽标 + `ws://.../mock/{code}` 地址前缀 + 路径 + 可选子协议输入 + `[ 连接 ] / [ 断开 ]` 主按钮；
  - 状态栏下方提供轻提示条（说明浏览器 WebSocket 限制不支持自定义握手 Header）；
  - 发送区：`[ Text ▾ / Binary ]` + 输入框 + `[ 发送 ]`；
  - 实时消息流：`↑`（发出帧，使用 `--mp-color-primary` 左侧指示线）、`↓`（收到帧，使用 `--mp-color-success`）、`●`（建连/关闭系统事件，使用 `--mp-color-text-secondary`），支持「清空记录」与自动滚动到底部开关。
- **gRPC 模式**：请求卡上方展示中性信息卡（`--mp-color-bg-soft` + `--mp-color-border`），说明浏览器不支持 HTTP/2 gRPC 原生帧直连，提供 `[ 复制 grpcurl 命令 ]` 按钮与当前配置的 `service` / `method_name` / `call_type` 摘要。

---

## 4. 自适应断点与样式守卫合规清单

1. **窄屏自适应（`<= 900px` 断点）**：
   - `ApiDetailView.vue` `.ad-addr-row`：协议下拉（`116px`）+ Method 下拉（`88px`）保持不换行，路径框 `min-width: 0; flex: 1 1 auto;` 防止溢出；`GrpcSpecBar` 使用 `grid-template-columns: repeat(auto-fit, minmax(180px, 1fr))` 避免在 800px 视口出现横向溢出或纵向裁切。
   - `SseEventsEditor` 单帧头部控件使用 `flex-wrap: wrap; gap: 8px;`，保证在平板/半屏分栏宽度下不压扁输入框。
2. **Element Plus 深色与禁用态覆盖防坑**：
   - 遵循 `theme.css` / `dark.css` 已有教训：WS/gRPC 下被禁用的 `el-radio-button` 或 `el-select` 不可丢失可读文字对比度；
   - 新增弹层或自定义 `popper-class="ee-dark-popper"` 必须使用全局 token，不在 `.vue` scoped 内覆写跨组件 `Teleport` 节点；
   - 不在 scoped CSS 中使用禁止的 `height` 死锁或伪造对比度。
3. **必跑验证脚本**：
   - `cd simmock-server/frontend && node --experimental-strip-types scripts/dark-theme.test.mts`
   - `cd simmock-server/frontend && node --experimental-strip-types scripts/page-style.test.mts`
   - `cd simmock-server/frontend && node --experimental-strip-types scripts/mp-ops.test.mts`
   - `cd simmock-server/frontend && ./node_modules/.bin/vue-tsc --noEmit && npm run build`
   - 启动唯一前端入口 `5173` 后执行 `cd simmock-server/frontend && npm run test:audit-adaptive` 完成真实计算样式与命中测试。
