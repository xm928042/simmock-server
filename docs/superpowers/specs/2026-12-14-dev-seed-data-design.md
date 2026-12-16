# 开发环境测试数据与 AI 助手配置设计

日期：2026-12-14
状态：待批准

## 背景与目标

当前 dev 库（PG `127.0.0.1:15433`）几乎为空：1 个 admin、1 个项目 `dev`、1 个接口、3 个示例、3 个资源、2 个银行变量；环境、数据源、AI 配置均为 0，无法覆盖页面与功能测试。

目标：一键灌入覆盖全部数据域的测试数据，并配置好可用的 AI 助手（本机 `127.0.0.1:3425` 代理），供后续手工与自动化测试。

## 非目标

- 不修改产品代码、不改表结构、不提交任何密钥。
- 不写入生产/测试库，只操作 dev 库（PG `15433`）。
- 不做压测/负载数据（server 端压测能力已移除）。

## 方案

新增 `backend/scripts/seed_dev_data.py`（Python 标准库，`urllib`），通过 HTTP API + 少量 `docker exec` 建 demo 库；幂等：按 code/key 查找已存在则复用，`--fresh` 先删 demo 项目再重建。

### 系统设置

- `outbound_allow_private=true`
- `outbound_allowlist=127.0.0.1:3425, 127.0.0.1:15433`

### AI 配置

- 系统级配置 `本地 Deepseek-V4.1-Flash`
  - base_url `http://127.0.0.1:3425/v1`
  - model `workbuddy-cn/cn:deepseek-v4.1-flash`
  - api_format `openai_chat`，probe_mode `auto`
  - supports_vision=true，context_window=1000000，max_tokens=8192
  - is_default=true，default_all=true，无 API Key（本机代理匿名可用）
- AI 权限：admin 四项全开（新增/修改/删除/数据源查询）；测试账号保持 fail-closed 全关。

### 测试数据

- 用户：`qa_admin` / `qa_member` / `qa_viewer`，密码统一 `SimMockQA!2026`。
- 项目 A `ecommerce-demo`：
  - 目录树：用户 / 订单 / 商品 / 系统
  - HTTP：路径/查询/请求头匹配、模板 + faker、前后置步骤
  - GraphQL、SSE、WebSocket、gRPC（unary + server streaming，含 `.proto` 资源）
  - 每接口 1~3 个示例，含多版本与回滚场景
  - 资源：proto / CSV / attachment / url
  - 环境：`local-dev`（local）与 `server-staging`（server），含密文密钥
  - 数据银行：demo PG 数据源、全局/API 变量、只读 SQL 操作
  - 评论、项目令牌（read/write）
- 项目 B `payment-demo`：HTTP regex/template 匹配、upstream_proxy、record_misses、server 环境。

### 模板覆盖（项目级 + 接口级）

- **项目级共享**：全局数据银行变量（`currency` / `greeting` / `latest_order_no`）与默认环境变量（`BASE_URL` / `API_TOKEN` 密文），在多个接口模板里通过 `${vars.global.*}` 与 `${vars.*}` 复用。
- **接口级模板**：每个 HTTP 接口至少一个模板，覆盖以下能力：
  - 指令：`$set`（局部变量）、`$if/$then/$else`（含嵌套）、`$switch`（渠道/支付方式分支）、`repeat()`（固定次数 + 遍历请求数组 `as='item'`）
  - 内置函数：`random_int` / `random_float` / `random_choice` / `random_sample` / `random_weighted` / `uuid` / `snowflake` / `incr` / `now_iso` / `date_format` / `date_add` / `md5` / `sha256` / `base64_encode`
  - Faker 中文：`name` / `mobile` / `id_card_cn` / `bank_card_cn` / `company` / `address` / `email` / `city` / `uscc` / `plate_cn`
  - 请求上下文：`request.method/path/headers/query/body/path_params/client_ip`（**实测确认用 `request.body`，不用 `request.json`**）
  - 变量：`${vars.global.*}`（项目级）、`${vars.interface.*}`（前置步骤 `set_var` 与 API 级变量）
  - 响应头模板：`X-Request-Id: ${uuid()}`、`X-Mock-At: ${now_iso()}`（仅 ASCII，避免被跳过）
  - 模板格式：JSON、text、XML、HTML 各至少一个示例，验证 JSON 指令与文本插值两种模式
- **多模板路由**：同一接口下 2~3 个模板，用 `equalTo` / `contains` / `matches` / `exists` / `absent` 算子按 Header/Query/Path/Body 分流，并保留一个默认兜底。
- **SSE / WebSocket / gRPC**：事件 `data`、WS `on_connect`/`on_message` 回复、gRPC unary 与 streaming 响应体同样使用 `${...}` 模板与 faker。
- 独立 demo 库 `simmock_demo_bank`：`customers` / `orders` / `products` 三表 + 各 8~12 行样例数据。
- 通过 `/mock/{code}/...` 实打一轮请求（含 404），生成日志/命中统计；审计日志由 API 调用自然产生。

### 验证

- `GET /api/health/ready` 通过；脚本退出码 0；各列表接口数量断言。
- `POST /api/ai/providers/{id}/test` 返回 `ok=true`。
- `POST /api/ai/assistant/stream` 用真实模型返回内容。
- 银行操作 `execute` 返回 demo 数据；mock 网关各协议响应符合预期。

## 安全

- 只操作 dev 库；允许名单精确到 `127.0.0.1:3425` 与 `127.0.0.1:15433`，不改生产默认。
- 脚本不落盘任何真实密钥；demo token 仅写本地 `backend/.local/`（gitignored）。
- 脚本结束时打印 `outbound_allow_private` / `outbound_allowlist` 的回滚命令。

## 风险

- 本机代理 `3425` 需保持运行，否则助手不可用（脚本会探测并提示）。
- `outbound_allow_private` 是全局设置，测试完可手动关回。
- 演示数据与已有数据可能重名：仅使用固定 code，冲突时复用或 `--fresh` 重建。

## 交付物

- `backend/scripts/seed_dev_data.py`
- 执行后的 dev 库数据
- 脚本内 `--help` 与顶部注释说明用法
