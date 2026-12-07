# SimMock Server Backend（Rust + PostgreSQL 16）

`simmock-server/backend` 是基于纯安全 Rust（`#![forbid(unsafe_code)]`）构建的团队协作与动态 Mock 服务端核心，直接嵌入上游共享内核 `simmock-core`（锁定远端 Git 提交），采用 **PostgreSQL 16 作为唯一持久化与测试方言**。

## 核心架构模块

- **HTTP / HTTP/2 运行时与无版本路由（`src/http_app.rs`、`src/routers/`）**：
  - 基于 `hyper 1` + `hyper-util`（`serve_connection_with_upgrades`）+ `http` + `http-body-util` + `tower::Service` 实现流式 1 MiB 请求体上限保护、WebSocket 101 升级、SSE 实时分块流、HTTP/2 gRPC 二进制帧与 Trailers、`x-request-id` 注入与结构化双语 JSON 错误信封（`{ "error": { "code", "message_zh", "message_en", "request_id" } }`），严格使用干净无版本路径 `/api/...`（拒绝 `/api/vN/...`）。
  - 平台与项目治理路由：`GET /api/health`、`GET /api/health/ready`、`POST /api/auth/setup`、`login`、`logout`、`GET /api/auth/me`、`POST /api/auth/change-password`、`GET/POST /api/users`、`PATCH /api/users/{user_id}`、`GET/POST /api/projects`、`GET/PATCH/DELETE /api/projects/{project_ref}`、`GET/POST /api/projects/{project_ref}/members`、`PATCH/DELETE /api/projects/{project_ref}/members/{user_id}`、`GET/POST /api/projects/{project_ref}/tokens`、`DELETE /api/projects/{project_ref}/tokens/{token_id}`、`GET /api/audit-logs`、`GET /api/projects/{project_ref}/audit-logs`、`GET /api/system/settings`、`PUT /api/system/settings/{key}`。
  - 资产、多协议接口、示例版本与日志路由：
    - 目录树（`POST`/`PATCH` 含项目级咨询锁防并发环路）：`GET/POST /api/projects/{ref}/directories`、`PATCH/DELETE /api/projects/{ref}/directories/{dir_id}`
    - 五协议接口（HTTP / GraphQL / SSE / WebSocket / gRPC，支持 `pg_trgm` 检索）：`GET/POST /api/projects/{ref}/apis`、`GET/PATCH/DELETE /api/projects/{ref}/apis/{api_id}`
    - 示例 Stub（`If-Match`/`ETag` 乐观锁 + 50 版本滚动保留与回滚）：`GET/POST /api/projects/{ref}/apis/{api_id}/examples`、`GET/PATCH/DELETE .../examples/{example_id}`、`GET .../versions`、`POST .../versions/{version_no}/rollback`
    - 内容寻址资产与同步大对象 Blob（SHA-256 去重与 32 MiB 直传）：`GET/POST /api/projects/{ref}/assets`、`GET/DELETE /api/projects/{ref}/assets/{asset_id}`（支持 `?download=true` 与 `nosniff`）、`HEAD/GET/PUT /api/projects/{ref}/assets/blobs/{sha256}`
    - 分区请求日志：`GET /api/projects/{ref}/logs`、`GET /api/projects/{ref}/logs/{log_id}`、`DELETE /api/projects/{ref}/logs`（`Admin+`）
    - 三段式场景与压测计划：`GET/POST /api/projects/{ref}/scenarios`、`GET/PATCH/DELETE .../scenarios/{scenario_id}`（含 `detect_main_bank_ops` 警告）、`GET/POST /api/projects/{ref}/load-plans`、`GET/PATCH/DELETE .../load-plans/{plan_id}`（含 `validate_sla_rules`）
    - 双轨环境管理与双向同步（兼容桌面端与 `simmock-cli`）：
      - `GET/POST /api/projects/{ref}/environments`、`GET/PATCH/DELETE .../environments/{env_id}`（`local`/`server` 双轨作用域、HKDF+AES-256-GCM AAD 密钥保护与读接口脱敏占位）
      - `GET /api/projects/{ref}/sync/pull`、`POST /api/projects/{ref}/sync/push`（Canonical Hash 增量对齐、服务端权威时间戳推进、实体/环境变量/数据银行操作三向合并与 CAS 推送校验）
    - 月度分区压测报告归档与无损趋势聚合：
      - `GET/POST /api/projects/{ref}/load-reports`、`GET/DELETE /api/projects/{ref}/load-reports/{report_id}`、`GET /api/projects/{ref}/load-reports/trends`（2 MiB HdrHistogram V2/zlib 预校验与服务端无损直方图合并计算 p50/p95/p99，严禁客户端加权平均近似）
- **纯 Rust AI 工作流引擎与安全动作状态机（`src/ai/`、`src/routers/ai_configs.rs`、`ai_assistant.rs`、`ai_actions.rs`、`ai_workflows.rs`）**：
  - OpenAI 兼容供应商、授权、个人默认与用量统计：`/api/ai/providers`（`GET/POST`、`/{id}`、`/{id}/default`、`/{id}/test`、`/{id}/grant-candidates`、`/{id}/user-grants`）、`/api/users/me/ai-configs`（`GET/POST`、`/{id}`、`/{id}/test`、`PUT /api/users/me/ai-config`）、`/api/users/me/granted-ai-configs`、`/api/users/me/available-ai-configs` 与 `GET /api/ai/usage?project_ref=...`（严格显式 `ServerStrictPolicy` 出站守卫与每用户/项目隔离）。
  - 会话、预算与多模态 SSE 对话：`/api/ai/assistant/config`、`GET/PUT /api/ai/assistant/permissions`（Fail-Closed 默认全关）、`/api/ai/assistant/conversations`（`GET/POST`、`/{id}`、`/{id}/model`、`/{id}/messages`）、`POST /api/ai/assistant/images`（PNG/JPEG/WebP/GIF 魔数嗅探 + `10 MiB` 上限，拒绝 SVG）、`POST /api/ai/assistant/stream`。
  - Direct Actions 与单次防重放 Confirm Token：`/api/ai/assistant/actions`（`GET`、`/grant`、`/preview`、`/confirm-token`、`/apply`、`/{action_id}/undo`）。服务端权威重算 `payload_digest`、使用 `smct_` CSPRNG + SHA-256 绑定 `user_id + conversation_id`、`simmock_confirm_token_uses` 原子抢占单次消费、SQL 只读强制校验 `simmock_runner::validate_sql_access(..., false)` 及 `snapshot_after` 防冲突撤回。
  - 多步工作流 DAG 状态机与严格 LIFO 撤回：`/api/ai/workflows/plan`、`.../plan/stream`、`.../tasks`（支持 `?project_ref=`）、`.../outline/{confirm,revise}(/stream)`、`PUT .../plan`、`POST .../clarifications`、`PATCH .../steps/{key}/input`、`GET .../steps/{key}/body`、`POST .../steps/{key}/{grant,approve,reject,retry}`、`POST .../run`、`POST .../reconcile`、`POST .../effects/{effect_id}/undo`、`POST .../replan/{run,confirm,reject}`、`POST .../{pause,resume,cancel}`。涵盖 DAG 环路/空白键校验、4-Digest 审批重检（目标快照 + 实时权限）、作用域互斥锁与 Generation 递增、以及 `scope_epoch == scope.epoch` 严格后进先出撤回；前端团队协作台配套无版本 `/ai-workflow` 与 `/projects/{id}/workbench/ai-workflow`（`AiWorkflowView.vue` / `AiWorkflowPanel.vue`）。
- **托管数据银行与系统预设（`src/bank.rs`、`src/routers/presets.rs`、`src/routers/bank.rs`）**：
  - 平台预设数据源（仅 `super_admin`）：`GET/POST /api/datasource-presets`、`GET/PATCH/DELETE /api/datasource-presets/{preset_id}`、`POST .../test`、`GET/POST .../grants`、`DELETE .../grants/{project_ref}`。授权后在项目生成 `managed_by_server = TRUE` 只读脱敏占位（`<server-managed>`），项目内禁止修改/删除。
  - 项目数据银行：`GET/POST /api/projects/{ref}/datasources`、`GET/PATCH/DELETE .../datasources/{ds_id}`、`POST .../datasources/{ds_id}/test`、`GET/POST .../datasources/{ds_id}/user-grants`（`Admin+`）、`DELETE .../user-grants/{user_id}`、`GET/POST /api/projects/{ref}/bank-variables`、`PATCH/DELETE .../bank-variables/{var_id}`、`GET/POST /api/projects/{ref}/bank-operations`、`GET/PATCH/DELETE .../bank-operations/{op_id}`、`POST .../bank-operations/{op_id}/execute`。
  - 全量复用 `simmock_runner::BankConnectorManager` 与 `ServerStrictPolicy`：强制 `is_write` 词法防写门禁、参数化 SQL 编译、HKDF+AES-256-GCM AAD 凭据运行时解密、`timeout_ms` 上限、SQLite `:memory:` 沙箱约束，以及对返回结果与报错的密文变体递归脱敏。
- **单端口全协议 Mock 网关（`src/gateway/`）**：
  - HTTP / GraphQL / SSE / WebSocket 统一挂载 `/mock/{project_code}/{*sub_path}`（免用户 JWT），HTTP/2 gRPC 原生识别 `x-simmock-project` Metadata 与 `<project_code>.grpc.<domain>` Authority 并基于项目 `.proto` 资产实时编译 `DynamicProtoRegistry`。
  - 精确 `cors_origins` 白名单（拒绝 `*` 并主动剥离上游/Stub 自带 CORS 头）、受 `ServerStrictPolicy` 保护的上游透传代理与 `record_misses` 自动脱敏录制（限 `<= 1 MiB` 合法 UTF-8）、公开网关严禁 `is_write` 与系统预设 `bank_op`，请求/响应经 Secret Scrubbing 后按月自动创建并写入 `simmock_request_logs` 分区表。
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
| `SIMMOCK_STATIC_DIR` | Vue 3 前端构建产物 (`dist/`) 只读托管目录（可选） | 未设置（容器默认 `/app/static`） |
| `SIMMOCK_SERVE_STATIC` | 是否启用静态 SPA 托管 | `true`（设为 `false`/`0` 关闭） |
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
