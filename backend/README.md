# SimMock Server Backend（Rust + PostgreSQL 16）

`simmock-server/backend` 是基于纯安全 Rust（`#[forbid(unsafe_code)]`）构建的团队协作与动态 Mock 服务端核心，直接嵌入上游共享内核 `simmock-core`（锁定远端 Git 提交），采用 **PostgreSQL 16 作为唯一持久化与测试方言**。

## 核心架构模块

- **HTTP 运行时与无版本路由（`src/http_app.rs`、`src/routers/`）**：
  - 基于 `hyper 1` + `hyper-util` + `http` + `http-body-util` + `tower::Service` 实现流式 1 MiB 请求体上限保护、`x-request-id` 注入与全响应一致返回、结构化 JSON 错误信封（`{ "error": { "code", "message_zh", "message_en", "request_id" } }`），严格使用干净无版本路径 `/api/...`（拒绝 `/api/vN/...`）。
  - 覆盖路由：`GET /api/health`、`GET /api/health/ready`、`POST /api/auth/setup`、`login`、`logout`、`GET /api/auth/me`、`POST /api/auth/change-password`、`GET/POST /api/users`、`PATCH /api/users/{user_id}`、`GET/POST /api/projects`、`GET/PATCH/DELETE /api/projects/{project_ref}`、`GET/POST /api/projects/{project_ref}/members`、`PATCH/DELETE /api/projects/{project_ref}/members/{user_id}`、`GET/POST /api/projects/{project_ref}/tokens`、`DELETE /api/projects/{project_ref}/tokens/{token_id}`、`GET /api/audit-logs`、`GET /api/projects/{project_ref}/audit-logs`、`GET /api/system/settings`、`PUT /api/system/settings/{key}`。
- **PostgreSQL 16 规范化 Schema（`migrations/0001_initial_schema.sql` & `../simmock_schema.sql`）**：
  - 覆盖全部 6 大数据域共 **43 张表**，启用 `pg_trgm`、`JSONB` + `GIN` 索引、`simmock_bank_variables` 3 条部分唯一索引 + `ON DELETE CASCADE`、`simmock_request_logs` / `simmock_load_reports` 声明式月度时间分区表（含 `_default` 分区）及基于 `pg_try_advisory_lock` 的 `simmock_ensure_monthly_partition(TEXT, DATE)` 函数。
- **密码学与 RBAC 安全边界（`src/crypto.rs`、`src/auth.rs`、`src/audit.rs`）**：
  - 纯安全 Rust RFC 7693 Blake2b + RFC 9106 Argon2id（PHC 参数 DoS 上下界钳制与常量时间比对）。
  - HKDF-SHA256 + AES-256-GCM（`smenc:` 前缀 + 上下文 AAD 防篡改与跨字段重放）。
  - RFC 7519 HS256 JWT（免疫 `alg: none`、携带 `token_version` 即时撤销）与 `smp_` 项目服务令牌双轨 Bearer 鉴权（严格禁止跨项目访问与治理越权）。
  - 结构化审计写入与日志/JSON 递归脱敏。

## 环境变量配置

| 变量名 | 说明 | 默认值 / 要求 |
|---|---|---|
| `SIMMOCK_DATABASE_URL`（或 `DATABASE_URL`） | PostgreSQL 连接串 | **必填**，必须以 `postgres://` 或 `postgresql://` 开头 |
| `SIMMOCK_JWT_SECRET` | HS256 JWT 签名密钥 | **必填**，非空高熵密钥 |
| `SIMMOCK_MASTER_KEY` | HKDF 主加密密钥 | **必填**，非空高熵密钥 |
| `SIMMOCK_BIND_ADDR` | HTTP 监听地址 | `0.0.0.0:8000` |
| `SIMMOCK_JWT_TTL_SECS` | JWT 有效期（秒） | `86400` |
| `SIMMOCK_MAX_DB_CONNECTIONS` | SQLx 连接池上限 | `20` |
| `RUST_LOG` | 日志过滤指令 | `info` |

## 本地构建与 PostgreSQL 16 实库验证

```bash
# 1. 启动本地 PostgreSQL 16 测试容器
docker run -d --name simmock-pg-test \
  -e POSTGRES_USER=simmock \
  -e POSTGRES_PASSWORD=simmock_test_pass \
  -e POSTGRES_DB=simmock_test \
  -p 127.0.0.1:15432:5432 \
  postgres:16

# 2. 在 backend/ 目录下执行锁定检查、DDL 同构/密码学/RBAC E2E 测试与 Clippy
cd backend
cargo check --locked --all-targets
SIMMOCK_TEST_DB_URL=postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test \
  cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
```
