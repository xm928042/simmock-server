# SimMock — 开源私有化动态 API Mock 平台

简体中文 | [English](README.en.md)

> **Self-Hosted Dynamic API Mocking Platform** · Programmable Templates (`$if` / `$repeat` / `$set` / `$switch` / `$raw`) · Data Bank (SQL / HTTP) · Upstream Proxy & Recording · OpenAPI 3 / 3.1 & CI CLI · 93-Locale Faker · AI Assistant

<p align="center">
  <img src="frontend/public/logo.svg" alt="SimMock" width="140" />
</p>

> 深耕测试，因上下游环境连通、动态 Mock、环境隔离与测试数据的诸多痛点，搭建此平台，以灵活的动态响应，支撑开发测试与团队管理。

**SimMock** 是一个面向开发、测试与多团队协作的**开源可自托管 Web API Mock 平台**。它将 **接口管理、单接口多响应规则路由、可编程动态模板引擎、真实数据源（SQL/HTTP 数据银行）、未命中透传代理与录制、OpenAPI 3 & CLI 契约门禁、全局 AI 助手、调用日志与团队 RBAC 审计** 收进同一个工作台。

后端基于 **Rust（`hyper` / `tower` + `sqlx`）+ PostgreSQL 16** 并直嵌 **`simmock-core` 共享内核**，前端基于 **Vue 3 + TypeScript**。全量 HTTP 管理接口采用干净的无版本号路径 `/api/...`，通过规范化 43 张 PostgreSQL 表（`JSONB`/`GIN`/`pg_trgm`/部分唯一索引/月度声明式分区表）支撑团队协作、多协议网关与压测归档。

<p align="center">
  <img src="docs/showcase/assets/zh/hero.gif" alt="SimMock 工作台演示" width="900" />
</p>

**核心亮点：**

- 🎯 **单接口多响应规则切换**：同一接口可配置多个响应模板（Stub），支持 Header / Query / Path / Body 多级条件匹配（等值、正则、存在性；`全部满足 / 任一满足`）、优先级排序与 default 兜底；支持延迟与弱网模拟（800~3000ms），以及图片/二进制资源库响应
- ⚡ **可编程模板引擎 + 93 种语言 Faker**：Jinja2 沙箱扩展 `$if / $repeat / $set / $switch / $raw` 指令、30+ 内置函数与 Faker 全集（如 `${faker_zh.name()}`、`${faker.mobile()}`）；支持 Python 表达式二次运算（如 `${random_int(1, 100) - 1}`）与同会话跨接口上游响应联动（`${upstream.api[id].body.*}`）
- 🧩 **数据银行（SQL / HTTP）与前后置步骤**：直接连接 MySQL / PostgreSQL / SQLite / HTTP 上游执行只读查询（自建数据源可显式开启写入），通过 `${vars.interface.*}` / `${vars.global.*}` 与前置/后置步骤让 Mock 响应消费真实环境数据
- 🔀 **未命中透传代理与流量录制**：配置上游 `base_url` 即成反向代理，实现“先 Mock 一部分、其余透传真实后端”的灰度联调；支持「录制未命中」自动生成默认模板，以及在调用日志中一键「录成模板」
- 📜 **OpenAPI 3 / 3.1 导入导出 & CI 契约门禁**：工作台支持原生 JSON 与 OpenAPI 3 导入导出（`rename / skip / overwrite` 冲突策略）；内置 `python -m app.cli openapi export / import / lint / diff` 直接接入 CI 门禁
- 🤖 **全局 AI 模板与排查助手**：兼容 OpenAI 的多供应商接入与思考开关探测；支持会话式生成/修复模板、选区局部改写、视觉识图建模板、数据银行 SQL/HTTP 生成，以及调用日志异常与 P95/P99 延迟排查
- 🛡️ **团队协作、审计与企业级安全**：6 级 RBAC 角色、50 版自动快照与字段级 Diff/回滚、评论、乐观锁（`ETag`/`If-Match`）、审计日志与还原、Prometheus `/metrics`；统一出站 SSRF 防护（默认拦截私网/保留段 + 已解析 IP 直连防 DNS 重绑）、`secret_box` 密钥加密与渲染超时/深度护栏

---

## 目录

1. [10 秒看懂动态模板](#10-秒看懂动态模板)
2. [它能做什么](#它能做什么)
3. [快速开始](#快速开始)
4. [界面速览](#界面速览)
5. [架构](#架构)
6. [文档](#文档)
7. [开源协议](#开源协议)

---

## 10 秒看懂动态模板

### 1. 按请求参数动态渲染（局部变量、随机运算、93 语言 Faker、循环与条件）

**① 发送请求**（项目 `demo`，接口 `/orders/preview`）：

```bash
curl 'http://localhost:8000/mock/demo/orders/preview?vip=1'
```

**② 响应模板**（组合 `$set`、`${raw_score - 1}`、`${faker_zh.*}`、`$repeat` 与 `$if`，使用 `default()` 兜底可选参数）：

```json
{
  "$set": {
    "count": "${random_int(1, 3)}",
    "raw_score": "${random_int(80, 100)}"
  },
  "env": "${vars.global.env}",
  "score_adjusted": "${raw_score - 1}",
  "user": {
    "id": "${snowflake()}",
    "name": "${faker_zh.name()}",
    "mobile": "${faker.mobile()}"
  },
  "items": [
    "${repeat(count)}",
    {
      "seq": "${index1}",
      "sku": "${uuid_short()}"
    }
  ],
  "vip_notice": {
    "$if": "default(request.query.vip, '') == '1'",
    "$then": "尊享会员通道",
    "$else": "普通通道"
  }
}
```

**③ 渲染预览 / 实际返回**（假设本次全局变量 `env="staging"`、`count=2`、`raw_score=95`）：

```json
{
  "env": "staging",
  "score_adjusted": 94,
  "user": {
    "id": 807271079524433921,
    "name": "刘丹",
    "mobile": "17615514495"
  },
  "items": [
    { "seq": 1, "sku": "9c570f8a" },
    { "seq": 2, "sku": "e573f59f" }
  ],
  "vip_notice": "尊享会员通道"
}
```

> 不传 `?vip=1` 时，`vip_notice` 自动变为 `"普通通道"`；每次请求随机分值、雪花 ID、Faker 数据与 `items` 条数都会实时重新渲染。

---

### 2. 跨接口上游响应联动（同一 `X-Mock-Session` 有状态串联）

**① 先调接口 A（创建订单，`id=12`）**：

```bash
curl -H 'X-Mock-Session: s-1001' 'http://localhost:8000/mock/demo/orders/create'
```

接口 A 模板：

```json
{
  "order_id": "${uuid_short()}",
  "pay_status": "${random_choice(['paid', 'unpaid'])}",
  "amount": "${random_int(10, 99)}"
}
```

假设本次接口 A 返回：

```json
{
  "order_id": "a93e71b2",
  "pay_status": "paid",
  "amount": 68
}
```

**② 再带同一个 `X-Mock-Session` 调接口 B（查询订单状态，`id=13`）**：

```bash
curl -H 'X-Mock-Session: s-1001' 'http://localhost:8000/mock/demo/orders/status'
```

接口 B 模板（读取同一会话内接口 A 的实际返回并分支响应）：

```json
{
  "$if": "default(upstream.api[12].body.pay_status, '') == 'paid'",
  "$then": {
    "code": 0,
    "order_id": "${upstream.api[12].body.order_id}",
    "upstream_http_status": "${upstream.api[12].status}",
    "paid": true
  },
  "$else": {
    "code": 404,
    "order_id": "${default(upstream.api[12].body.order_id, '')}",
    "paid": false
  }
}
```

**③ 接口 B 实际返回**：

```json
{
  "code": 0,
  "order_id": "a93e71b2",
  "upstream_http_status": 200,
  "paid": true
}
```

> 若接口 A 本次随机返回 `"unpaid"`，接口 B 会自动走 `$else` 返回 `{"code": 404, "order_id": "a93e71b2", "paid": false}`；若未先调用接口 A，`default()` 会将 `order_id` 兜底为 `""` 而不报错。

---

## 它能做什么

| 能力模块 | 核心功能与特性 | 手册参考 |
|---|---|---|
| **接口 Mock 与多响应路由** | 项目 → 目录 → 接口 → 多响应模板（Stub）；Header / Query / Path / Body 多级条件匹配（等值/正则/存在性、`全部满足/任一满足`）、优先级排序与 default 兜底 | [§4](docs/user-manual.md#4-接口与响应模板api-and-stubs) · [§5](docs/user-manual.md#5-匹配条件match-conditions) |
| **未命中透传代理与录制** | 配置上游 `base_url` 将未命中 Mock 转发到真实服务（灰度联调）；支持自动「录制未命中」与日志详情一键「录成模板」 | [§4.5](docs/user-manual.md#45-未命中透传与录制fallback-upstream) |
| **可编程模板引擎 & Faker** | Jinja2 沙箱 + `$if / $repeat / $set / $switch / $raw` JSON 指令 + 30+ 内置函数 + 93 种语言 Faker 全集 + Python 表达式运算 | [§7](docs/user-manual.md#7-模板语法template-syntax) · [§8](docs/user-manual.md#8-内置函数库functions) |
| **跨接口联动与前后置步骤** | 同会话 `${upstream.api[id].*}` 引用前置接口响应；支持前置/后置 SQL 与 HTTP 步骤完成状态副作用 | [§7.9b](docs/user-manual.md#79b-上游响应引用upstream-response) |
| **数据银行与变量体系** | SQL / HTTP 操作资产（默认只读，自建数据源可显式开写）与接口/全局变量（`${vars.interface.*}` / `${vars.global.*}`） | [§7.9](docs/user-manual.md#79-变量与数据银行data-bank) |
| **OpenAPI 3 & CLI 契约门禁** | 原生 JSON 与 OpenAPI 3/3.1 双向导入导出（`rename/skip/overwrite`）；`python -m app.cli openapi export / import / lint / diff` 集成 CI | [§17](docs/user-manual.md#17-导入与导出port) · [§22](docs/user-manual.md#22-命令行openapi--cicli-openapi) |
| **延迟模拟与资源库响应** | 固定延迟 / 区间随机 / 弱网模拟（800~3000ms）；资源库内联图片与二进制附件响应（含日志图片预览） | [§7.12](docs/user-manual.md#712-延迟模拟delay) · [§7.13](docs/user-manual.md#713-资源库与资源响应assets) |
| **全局 AI 助手** | OpenAI 兼容多供应商、思考开关探测；模板生成/修复、选区编辑、视觉识图、SQL/HTTP 生成、调用日志异常与 P95/P99 排查 | [§23](docs/user-manual.md#23-ai-助手ai-assistant) |
| **团队协作、RBAC 与审计** | 6 级角色权限、50 版自动快照 + 字段级 Diff/回滚、评论、乐观锁（`If-Match` / `ETag`）、操作审计日志与一键还原 | [§4.7](docs/user-manual.md#47-协作评论版本-diff-与乐观锁collaboration) · [§16](docs/user-manual.md#16-成员与权限members) · [§18](docs/user-manual.md#18-审计日志与变更历史audit) |
| **试一试与可观测性** | 编辑器内「试一试」智能预填与 4 种正文格式；完整调用日志、命中规则追踪与 Prometheus `/metrics` | [§9](docs/user-manual.md#9-试一试抽屉try-runner) · [§10](docs/user-manual.md#10-调用日志log-rules) |
| **安全与渲染护栏** | RFC 9106 Argon2id、HKDF+AES-256-GCM AAD 密文、HS256 JWT 会话版本吊销、`smp_` 项目令牌与审计脱敏；出站 SSRF 防护与渲染超时/深度护栏 | [§13](docs/user-manual.md#13-ssrf-与安全safety) |
| **私有化单容器部署** | `./dev-start.sh` 一键本地开发；生产打成单个同源 Docker 容器（`port 80`），支持 `./pack-for-offline.sh` 离线导出 | [DEPLOY.md](DEPLOY.md) |

---

## 快速开始

### 本地开发与测试（Rust 后端 + PostgreSQL 16）

> **PostgreSQL 唯一方言**：`simmock-server` 应用自身持久化与测试仅支持 **PostgreSQL 16+**（强制校验证明连接串为 `postgres://` 或 `postgresql://`）。

1. **启动本地 PostgreSQL 16 测试库**：

```bash
docker run -d --name simmock-pg-test \
  -e POSTGRES_USER=simmock \
  -e POSTGRES_PASSWORD=simmock_test_pass \
  -e POSTGRES_DB=simmock_test \
  -p 127.0.0.1:15432:5432 \
  postgres:16
```

2. **运行后端迁移、测试与启动服务**（更多环境变量见 [backend/README.md](backend/README.md)）：

```bash
cd backend
export SIMMOCK_DATABASE_URL="postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test"
export SIMMOCK_JWT_SECRET="replace-with-random-jwt-secret"
export SIMMOCK_MASTER_KEY="replace-with-random-master-key"

# 编译、PostgreSQL 16 实库测试（DDL 同构 / 密码学 / Auth & RBAC E2E）与 Clippy
SIMMOCK_TEST_DB_URL="$SIMMOCK_DATABASE_URL" cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings

# 启动纯 Rust 服务端（默认监听 0.0.0.0:8000，自动执行 sqlx::migrate!）
cargo run --locked
```

3. **首次空库初始化超级管理员**（无默认硬编码密码，仅空库可并发安全调用一次）：

```bash
curl -sSf -X POST http://127.0.0.1:8000/api/auth/setup \
  -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"YourStrongPassword!2026"}'
```

| 组件 | 地址 | 说明 |
|---|---|---|
| Rust 后端 | `http://127.0.0.1:8000` | `hyper` + `tower` + `sqlx`，无版本前缀 `/api/...`，启动自动应用 `migrations/` |
| PostgreSQL 16 | `127.0.0.1:15432` | 43 张规范化表（含 `pg_trgm`/`GIN`/部分唯一索引/月度分区表），全量参考 [simmock_schema.sql](simmock_schema.sql) |
| 前端协作台 | `http://localhost:5173` | Vue 3 + Vite 工作台（随后续迭代增量演进接入新接口） |

4. **就绪检查**：

```bash
curl -f http://127.0.0.1:8000/api/health/ready
```

---

## 界面速览

用真实系统录制的演示（简体中文界面，数据来自示例项目）：

**动态模板：`$repeat` / `$if` / 变量**

<p align="center">
  <img src="docs/showcase/assets/zh/template.gif" alt="动态模板：$repeat / $if / 变量" width="880" />
</p>

**发一次请求，查看响应与日志**

<p align="center">
  <img src="docs/showcase/assets/zh/try-log.gif" alt="试一试与调用日志" width="880" />
</p>

**数据银行：SQL 查询与变量复用**

<p align="center">
  <img src="docs/showcase/assets/zh/databank.gif" alt="数据银行：SQL 查询与变量复用" width="880" />
</p>

| 接口与模板匹配 | 调用日志 |
|---|---|
| ![接口与模板匹配](docs/showcase/assets/zh/shots/shot-api-stub.png) | ![调用日志](docs/showcase/assets/zh/shots/shot-logs.png) |

| AI 助手 | 项目列表 |
|---|---|
| ![AI 模板助手](docs/showcase/assets/zh/shots/shot-ai.png) | ![项目列表](docs/showcase/assets/zh/shots/shot-projects.png) |

| 模板编辑与实时预览 | 数据银行与变量 |
|---|---|
| ![模板编辑与实时预览](docs/showcase/assets/zh/shots/shot-template.png) | ![数据银行与变量](docs/showcase/assets/zh/shots/shot-databank.png) |

> 素材由 `scripts/showcase/run.sh` 从真实系统录制并生成；重跑说明见
> [docs/showcase/README.md](docs/showcase/README.md)。

---

## 架构

| 层 | 技术 |
|---|---|
| 后端服务 | 纯 Rust（`hyper 1` + `tower 0.5` + `sqlx 0.8`），直嵌 `simmock-core` 共享内核 |
| 数据库 | **PostgreSQL 16**（唯一方言：`pg_trgm` / `JSONB` + `GIN` / 部分唯一索引 / 月度分区表 + `sqlx::migrate!`） |
| 密码学与鉴权 | RFC 9106 Argon2id · HKDF-SHA256 + AES-256-GCM (`smenc:` + AAD) · HS256 JWT (`token_version`) · `smp_` 项目令牌 |
| 前端 | Vue 3 + TypeScript + Vite（团队协作台随迭代增量对齐无版本 `/api/...` 接口） |

---

## 文档

- 英文 README：[README.en.md](README.en.md)
- 中文用户手册（23 章完整指南）：[docs/user-manual.md](docs/user-manual.md)
- 英文用户手册（23 Chapters）：[docs/user-manual.en.md](docs/user-manual.en.md)
- 生产部署指南：[DEPLOY.md](DEPLOY.md) · [English](DEPLOY.en.md)
- 数据库架构与表结构文档：[docs/database.md](docs/database.md) · [English](docs/database.en.md)

---

## 开源协议

本项目基于 [Apache License 2.0](LICENSE) 开源。
