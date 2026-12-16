# SimMock Server 开发环境测试数据与 AI 助手配置 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 一键在 dev 库灌入覆盖全部数据域的测试数据，并配置好可用的 AI 助手（本机 127.0.0.1:3425 代理）。

**Architecture:** 单个 Python 标准库脚本，按 stage 顺序通过服务端 HTTP API 幂等创建数据；demo 数据库用 `docker exec` 建表灌数；最后用 `/mock` 真实流量与断言验证。

**Tech Stack:** Python 3 stdlib（urllib/json/subprocess/argparse）、PostgreSQL 16（dev Docker 容器）、SimMock HTTP API。

**Spec:** `docs/superpowers/specs/2026-12-14-dev-seed-data-design.md`

## Global Constraints

- 只操作 dev 环境：API `http://127.0.0.1:8000`，PG 容器 `simmock-pg-dev`（宿主 `127.0.0.1:15433`）。
- 不修改产品代码/表结构；不提交密钥；demo token 只写 `backend/.local/`（已 gitignore）。
- 脚本必须幂等：重复执行不报错、不重复创建；只有 `--fresh` 才删除重建 demo 项目。
- 模板上下文用 `request.body.*`，**不用** `request.json.*`（实测后者报未定义变量）。
- 响应头模板只写 ASCII 值；非 ASCII 会被网关跳过。
- 所有 HTTP 请求用 `urllib.request`，默认超时 30s；非 2xx 抛错并打印响应体。
- 不引入第三方 Python 依赖。

## Review Focus

- 重复执行脚本不应产生重复用户/项目/接口/示例/变量/操作；按自然键查找后跳过。
- 模板渲染失败会被网关保底为原文，脚本必须实际请求 `/mock` 并断言关键字段，不能只看 201。
- AI 出站受 SSRF 限制：必须先写 `outbound_allow_private=true` + allowlist，再测 provider；allowlist 只包含 `127.0.0.1:3425` 与 `127.0.0.1:15433`。
- demo 数据源连接失败不能静默跳过；脚本应打印诊断并以非 0 退出。
- 本机代理 3425 未运行时，AI stage 应明确提示失败，不能误报成功。

---

### Task 1: 脚本骨架、CLI、API 客户端与 preflight

**Files:**
- Create: `backend/scripts/seed_dev_data.py`

**Interfaces:**
- `class Api`：`login(username, password) -> str`；`request(method, path, json_body=None, expected=(200, 201), token=None) -> Any`。
- `main()`：解析 `--stage`（可重复）、`--fresh`、`--skip-ai`、`--skip-traffic`、`--base-url`、`--admin-user`、`--admin-password`、`--demo-db-container`、`--demo-db-name`、`--demo-db-port`、`--demo-db-user`、`--demo-db-password`、`--ai-base-url`、`--ai-model`。
- `stage_preflight(api, args) -> str`：返回 admin JWT；断言 `GET /api/health/ready` 成功。

- [ ] **Step 1: 写骨架与 preflight**

脚本顶部常量：`DEFAULT_BASE_URL="http://127.0.0.1:8000"`、`DEFAULT_ADMIN_USER="admin"`、`DEFAULT_ADMIN_PASSWORD="SimMockDev!2026"`、`DEFAULT_DEMO_DB_CONTAINER="simmock-pg-dev"`、`DEFAULT_DEMO_DB_NAME="simmock_demo_bank"`、`DEFAULT_DEMO_DB_PORT=15433`、`DEFAULT_AI_BASE_URL="http://127.0.0.1:3425/v1"`、`DEFAULT_AI_MODEL="workbuddy-cn/cn:deepseek-v4.1-flash"`。`Api.request` 用 `urllib.request.Request`，JSON 序列化，非 expected 状态抛 `RuntimeError` 并带响应体前 500 字。`main()` 按 `--stage` 顺序调用 stage 函数；未知 stage 报错。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage preflight`
Expected: 打印 `OK stage=preflight`，退出码 0。

- [ ] **Step 3: 重复运行**

Run: 同 Step 2。
Expected: 同样成功（preflight 无副作用）。

---

### Task 2: Demo 数据库 stage

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`

**Interfaces:**
- `stage_demo_db(args) -> None`；常量 `DEMO_SCHEMA_SQL`。
- `run_psql(container, user, db, sql) -> str`：`subprocess.run(["docker","exec","-i",container,"psql","-U",user,"-d",db,"-v","ON_ERROR_STOP=1","-tA"], input=sql, ...)`。

- [ ] **Step 1: 实现 demo 库**

先 `SELECT 1 FROM pg_database WHERE datname=...`，不存在则 `CREATE DATABASE`；再在 demo 库执行 `DROP TABLE IF EXISTS orders, products, customers; CREATE TABLE ...; INSERT ...`。三表各 8~12 行：`customers(id, name, city, vip, created_at)`、`products(id, name, price, category, stock)`、`orders(id, customer_id, order_no, amount, status, created_at)`。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage demo-db`
Expected: `OK stage=demo-db`。

- [ ] **Step 3: 校验数据**

Run: `docker exec simmock-pg-dev psql -U simmock -d simmock_demo_bank -tAc "select count(*) from customers"`
Expected: `12`（或常量定义的行数）。

- [ ] **Step 4: 重复运行**

Run: 同 Step 2，再查 count。
Expected: 行数不变，无重复。

---

### Task 3: 用户、项目、成员、令牌、目录

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`

**Interfaces:**
- `ensure_user(api, token, username, password, display_name, email, is_super_admin=False) -> dict`：`GET /api/users?q=<username>&page_size=200`，按 `username` 精确匹配；不存在则 `POST /api/users`。
- `ensure_project(api, token, code, name, description="", **opts) -> dict`：`GET /api/projects?q=<code>&page_size=200`，按 `code` 精确匹配；不存在则 `POST /api/projects`。
- `ensure_member(api, token, project_ref, user_id, role)`：`GET members` 按 user_id 匹配；不存在则 `POST members`。
- `ensure_token(api, token, project_ref, name, scopes) -> dict|None`：`GET tokens` 按 name 匹配；不存在则 `POST tokens` 并把 `plaintext_token` 写入 `backend/.local/seed-dev-tokens.json`。
- `ensure_directory(api, token, project_ref, path, name, parent_id=None, sort_order=0) -> dict`：`GET directories` 按 path 匹配；不存在则 `POST directories`。

- [ ] **Step 1: 实现 helpers 与 stage_users/stage_projects**

用户：`qa_admin`（项目管理员）、`qa_member`、`qa_viewer`，密码 `SimMockQA!2026`，display_name 用中文。项目：`ecommerce-demo`（电商平台）、`payment-demo`（支付网关）。`ecommerce-demo` 成员：qa_admin=admin、qa_member=member、qa_viewer=viewer；创建 read 与 write 两个令牌。目录树：`/users`、`/orders`、`/products`、`/system`（以及 `/orders/refunds` 子目录）。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage users --stage projects`
Expected: `OK stage=users`、`OK stage=projects`。

- [ ] **Step 3: 断言数量**

Run: `python3 - <<'PY'` 小脚本登录后 `GET /api/users?q=qa_` 与 `GET /api/projects?q=-demo`，断言 3 个用户、2 个项目。
Expected: 退出码 0。

- [ ] **Step 4: 重复运行**

Run: 同 Step 2。
Expected: 输出 `created=0 skipped=N`，数量不变。

---

### Task 4: 项目 A 资源、五协议接口、示例与版本

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`

**Interfaces:**
- `ensure_asset(api, token, project_ref, payload) -> dict`：`GET assets` 按 `asset_key` 匹配。
- `ensure_api(api, token, project_ref, payload) -> dict`：`GET /apis?page_size=200`，按 `(protocol, method, path)` 匹配。
- `ensure_example(api, token, project_ref, api_id, payload) -> dict`：`GET examples` 按 `name` 匹配。
- `ensure_example_version(api, token, project_ref, api_id, example_id, payload)`：`PATCH example`，带 `expected_version_no`。

- [ ] **Step 1: 实现资源与接口创建**

资源：`greeter-proto`（kind `proto`，`content_text` 用 `DEMO_PROTO`）、`products-csv`（`dataset_csv`）、`invoice-attachment`（`mock_attachment`）、`docs-url`（`url`，`url="https://example.com/docs"`）。

接口与模板（`ecommerce-demo`）：
1. `GET /products/{id}`（http/template/priority 10）：`pre_steps` 一条 `set_var` `now_label="${now_iso()}"`；示例 `default` 用 `$set` + `$if`（`X-Vip`）+ faker + `${vars.global.currency}` + `${vars.interface.now_label}` + `repeat(3)` + `$switch`（`request.query.channel`）；响应头 `X-Request-Id: ${uuid()}`、`X-Mock-At: ${now_iso()}`、`X-Tier: ${tier}`。
2. `POST /orders`（http/exact）：示例 `vip-order`（`match_headers: {"X-Vip": {"operator":"equalTo","value":"true"}}`）与 `normal-order`（default）；模板含 `snowflake()`、`repeat(request.body.items, as='item')`、faker、`$switch`。
3. `GET /users/me`（http/exact）：faker 中文 + `md5`/`sha256`/`base64_encode`/`date_format`/`incr('user_seq')`。
4. `GET /search`（http/exact）：示例 `price-sort`（`match_query: {"sort": {"operator":"contains","value":"price"}}`）、`keyword-exists`（`{"keyword": {"operator":"exists"}}`）、`default`；模板含 `random_sample`、`random_weighted`、`repeat(3)`。
5. `POST /graphql`（graphql）：示例匹配 `operationName` 与 `variables.id`，响应含 `$if`/faker/`repeat`。
6. `GET /events`（sse）：`sse_events` 两条，`data` 用 `${query.topic}`、`${now_iso()}`。
7. `GET /ws/chat`（websocket）：`ws_rules.on_connect` 与 `on_message` 回复用 `${query.user}` / `${message.payload}`。
8. `POST /demo.Greeter/SayHello`（grpc/unary，`grpc_spec.proto_asset_key="greeter-proto"`）：响应 `{"message":"Hello ${request.body.name} via ${request.metadata['x-caller']}"}`。
9. `POST /demo.Greeter/StreamHello`（grpc/server_streaming）：响应数组两条，均含 `${request.body.name}`。
10. `GET /health`（http/exact，`response_format="text"`）：`ok ${now_iso()}`。
11. `GET /invoice.xml`（http/exact，`response_format="xml"`）：文本插值 `${uuid()}`、`${faker.company()}`。
12. `GET /page.html`（http/exact，`response_format="html"`）：`<h1>${faker.name()}</h1>` 等。

版本：创建 `GET /products/{id}` 的第二个示例 `seasonal`，PATCH 两次（`expected_version_no` 1、2）改 `response_body`，保留版本历史。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage content`
Expected: `OK stage=content`。

- [ ] **Step 3: 断言数量**

Run: 登录后 `GET /api/projects/ecommerce-demo/assets`、`/apis?page_size=200`、`/apis/{products_id}/examples`。
Expected: assets >= 4，apis >= 12，examples >= 15。

- [ ] **Step 4: 真实渲染验证**

Run: `curl -s -H 'X-Vip: true' 'http://127.0.0.1:8000/mock/ecommerce-demo/products/1001?channel=app'`
Expected: JSON 含 `"tier":"vip"`、非空 `"name"`、`"currency":"CNY"`。
Run: `curl -s -X POST http://127.0.0.1:8000/mock/ecommerce-demo/orders -H 'Content-Type: application/json' -H 'X-Vip: true' -d '{"items":[{"sku":"A"},{"sku":"B"}]}'`
Expected: JSON 含非空 `order_no` 与 2 个 items。
Run: GraphQL / SSE / text / XML / HTML 各一次，断言状态 200 且关键片段存在。

- [ ] **Step 5: 重复运行**

Run: 同 Step 2。
Expected: `created=0 skipped=N`。

---

### Task 5: 项目 A 环境、数据银行、评论

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`

**Interfaces:**
- `ensure_environment(api, token, project_ref, payload) -> dict`：按 `(scope, slug)` 匹配。
- `ensure_datasource(api, token, project_ref, payload) -> dict`：按 `key` 匹配。
- `ensure_bank_variable(api, token, project_ref, payload) -> dict`：按 `(name, scope, api_id)` 匹配。
- `ensure_bank_operation(api, token, project_ref, payload) -> dict`：按 `key` 匹配。
- `ensure_comment(api, token, project_ref, payload) -> dict`：按 `(body, api_id)` 匹配。

- [ ] **Step 1: 实现 stage_bank**

环境：`local-dev`（scope local，is_default true，变量 `BASE_URL=http://127.0.0.1:8000`、`API_TOKEN` is_secret + `secret_values`）、`server-staging`（scope server，is_default true，变量 `BASE_URL=https://staging.example.com`、`API_TOKEN` secret）。
数据源：`demo-pg`（postgres，host `127.0.0.1`，port 15433，database `simmock_demo_bank`，user `simmock`，password `simmock_dev`）。
变量：global `currency=CNY`、`greeting=你好，SimMock`、`latest_order_no=ORD-20261214`；api 变量 `stock_hint=有货`（绑定 `GET /products/{id}` 的 api_id）。
操作：`list_customers`（db_query，`SELECT id, name, city, vip FROM customers ORDER BY id LIMIT 5`，is_write=false）、`customer_orders`（db_query，`SELECT order_no, amount, status FROM orders WHERE customer_id = 1 ORDER BY id DESC LIMIT 5`，is_write=false）。
评论：项目级 1 条 + `GET /products/{id}` 接口级 1 条。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage bank`
Expected: `OK stage=bank`。

- [ ] **Step 3: 数据源与操作验证**

Run: `POST /api/projects/ecommerce-demo/datasources/{id}/test` → `ok=true`。
Run: `POST /api/projects/ecommerce-demo/bank-operations/{id}/execute` → 返回 `result_json` 且行数 > 0。
Expected: 两者均成功。

- [ ] **Step 4: 重复运行**

Run: 同 Step 2。
Expected: `created=0 skipped=N`。

---

### Task 6: 项目 B payment-demo

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`

- [ ] **Step 1: 实现 stage_project_b**

项目 `payment-demo`：`record_misses=true`，`base_path="/pay"`，`faker_locale="zh_CN"`，`cors_origins=["https://merchant.example.com"]`。
接口：
1. `POST /pay`（http/exact）：示例 `alipay`（`match_body: {"channel": {"operator":"equalTo","value":"alipay"}}`）、`wechat`（`channel equalTo wechat`）、`default`；模板用 `$switch` 按 `request.body.channel` 分支，含 `sha256(request.body.order_id + now())`、`date_add(now(), 1800)`、`base64_encode`。
2. `GET /refund/{id}`（http/regex，path `^/refund/[0-9]+$`）：示例 `signed`（`match_headers: {"X-Signature": {"operator":"exists"}}`）与 `default`；模板用 `$if` 区分。
3. `GET /health`（http/exact，`response_format="text"`）：`payment ok ${now_iso()}`。
环境：`server-prod`（scope server，is_default true，`MERCHANT_ID=M20261214`）。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage project-b`
Expected: `OK stage=project-b`。

- [ ] **Step 3: 真实渲染验证**

Run: `curl -s -X POST http://127.0.0.1:8000/mock/payment-demo/pay -H 'Content-Type: application/json' -d '{"channel":"alipay","order_id":"ORD-1"}'`
Expected: JSON 的 `channel` 为 `alipay`，含非空 `sign`。
Run: `curl -s http://127.0.0.1:8000/mock/payment-demo/refund/42 -H 'X-Signature: abc'`
Expected: 含签名分支字段。

- [ ] **Step 4: 重复运行**

Run: 同 Step 2。
Expected: `created=0 skipped=N`。

---

### Task 7: 流量生成

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`

**Interfaces:**
- `stage_traffic(api, args, projects) -> dict`；`hit_mock(base_url, project_code, method, path, headers=None, body=None) -> (status, text)`。

- [ ] **Step 1: 实现 stage_traffic**

对 `ecommerce-demo` 发：products（vip/普通各一次）、orders、users/me、search、graphql、events（SSE）、health（text）、invoice.xml、page.html、`/not-exist`（404 miss）。
对 `payment-demo` 发：pay（alipay/wechat/default）、refund（带/不带签名）、health。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage traffic`
Expected: `OK stage=traffic hits=N`，N >= 15。

- [ ] **Step 3: 日志验证**

Run: `GET /api/projects/ecommerce-demo/logs?page_size=5` 与 `/logs/stats`。
Expected: `items` 非空，stats 有总数。

- [ ] **Step 4: 重复运行**

Run: 同 Step 2。
Expected: 继续成功；日志条数增加（流量故意非幂等）。

---

### Task 8: AI 助手配置

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`

**Interfaces:**
- `stage_ai(api, token, args) -> dict`。
- `ensure_setting(api, token, key, value)`：`PUT /api/system/settings/{key}`，body `{"value": value}`。
- `ensure_ai_provider(api, token, payload) -> dict`：`GET /api/ai/providers` 按 name 匹配；不存在则 `POST /api/ai/providers`。

- [ ] **Step 1: 实现 stage_ai**

设置：`outbound_allow_private="true"`、`outbound_allowlist="127.0.0.1:3425, 127.0.0.1:15433"`。
Provider payload：`{"name":"本地 Deepseek-V4.1-Flash","base_url":args.ai_base_url,"model":args.ai_model,"timeout_s":180,"max_tokens":8192,"context_window":1000000,"probe_mode":"auto","api_format":"openai_chat","is_enabled":true,"is_default":true,"default_all":true,"supports_vision":true,"remark":"dev 测试用，本机代理无需 key"}`。
权限：`PUT /api/ai/assistant/permissions` body 四项全 `true`。
验证：`POST /api/ai/providers/{id}/test` 断言 `ok==true`；`POST /api/ai/assistant/stream` body `{"message":"用一句话介绍你自己","selected_config_id":<id>}`，读取 SSE 直到 `event: done`，断言至少一条 `event: delta` 的 `content` 非空。

- [ ] **Step 2: 运行验证**

Run: `python3 backend/scripts/seed_dev_data.py --stage ai`
Expected: `OK stage=ai provider_test=ok stream_chars=N`（N > 0）。

- [ ] **Step 3: 重复运行**

Run: 同 Step 2。
Expected: provider 跳过创建，设置重写，新的 stream 仍成功。

---

### Task 9: 最终验证与全量运行

**Files:**
- Modify: `backend/scripts/seed_dev_data.py`（`--verify-only` 与汇总输出）

- [ ] **Step 1: 实现 `--verify-only`**

汇总断言：users 中包含 3 个 qa 账号；projects 含 2 个 demo；ecommerce apis >= 12；examples >= 15；environments 2；datasources 1；bank variables >= 4；operations 2；logs > 0；AI provider >= 1；provider test ok。失败时逐项打印 FAIL 并非 0 退出。

- [ ] **Step 2: 全量运行**

Run: `python3 backend/scripts/seed_dev_data.py --fresh`
Expected: 所有 stage 打印 OK，退出码 0。

- [ ] **Step 3: 复验**

Run: `python3 backend/scripts/seed_dev_data.py --verify-only`
Expected: 全部 PASS，打印计数汇总。

- [ ] **Step 4: 语法与帮助**

Run: `python3 -m py_compile backend/scripts/seed_dev_data.py && python3 backend/scripts/seed_dev_data.py --help`
Expected: 退出码 0，帮助包含全部参数。

- [ ] **Step 5: 输出回滚命令**

脚本结束时打印：
`curl -X PUT .../api/system/settings/outbound_allow_private -d '{"value":"false"}'`
`curl -X PUT .../api/system/settings/outbound_allowlist -d '{"value":""}'`
以及 demo 库删除命令 `DROP DATABASE simmock_demo_bank`。

---

## Self-Review

- Spec coverage：用户/项目/成员/令牌/目录/资源/五协议接口/示例版本/环境/数据银行/评论/日志/AI 配置均有对应 task。
- 类型一致性：所有 helper 名称与返回 dict 在后续 task 中复用一致。
- Review Focus 的每一条都有对应验证步骤（幂等、真实渲染、SSRF、数据源失败、代理未运行）。
- 无未定义函数或 TBD。
