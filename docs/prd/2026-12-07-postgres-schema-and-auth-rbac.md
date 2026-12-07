# SimMock Server PostgreSQL 规范化架构与身份认证/RBAC/审计日志 产品需求文档（PRD）

> **功能标识**：`postgres-schema-and-auth-rbac`  
> **创建日期**：`2026-12-07`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：
  - `simmock-core`（共享内核）与 `simmock-desktop`（Tauri + Vue 原生桌面端）已全面完成 Rust 化落地与三路同步协议契约锁定；但 `simmock-server` 仍停留在旧版 Python/FastAPI + MySQL 架构上，存在数据库方言分裂、同步模型不匹配、缺乏原生 `JSONB`/`GIN`/`pg_trgm` 索引与时间分区能力、且无法直嵌 `simmock-core` 执行引擎等问题。
  - 在接入全协议 Mock 网关、双轨双向同步及 AI 工作流之前，必须先确立纯 Rust（Axum + SQLx + PostgreSQL 16 唯一方言）的核心存储底座、密码学基础组件、认证/RBAC 权限模型、项目 API 令牌与审计日志闭环。
- **目标用户与使用场景**：
  - **平台超级管理员 (`super_admin`)**：初始化平台首账户（`POST /api/auth/setup`）、管理平台用户与启停状态、维护加密系统设置、审计跨项目全局操作记录。
  - **项目负责人 / 管理员 (`owner` / `admin`)**：创建与管理团队项目、维护项目成员与角色分级、签发与吊销用于 `simmock-desktop` / `simmock-cli` / CI 的 `smp_` 项目令牌、查阅项目级审计日志。
  - **项目成员与访客 (`member` / `viewer`)**：登录个人工作台、切换会话、修改个人密码、只读/读写查看授权项目及成员结构。
- **核心价值与成功指标**：
  - 完成 **6 大核心数据域共 43 张 PostgreSQL 16 规范化表** 的迁移脚本（`sqlx::migrate!`）与全量 DDL（`simmock_schema.sql`）100% 一致性校准；
  - 实测通过全部密码学安全门禁（`Argon2id` + `HKDF-SHA256` 域隔离 `AES-256-GCM` AAD 密文认证 + `smp_` 令牌仅返一次明文 + 读接口零明文与零哈希回显）；
  - 全部 Auth / Users / Projects / Members / Tokens / Audit / System Settings 无版本后缀 `/api/...` 接口在真实 PostgreSQL 16 容器中端到端测试全绿。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. **清理旧 Python 后端并构建纯 Rust Axum 服务骨架**：移除 `simmock-server/backend/` 遗留 Python/FastAPI 代码与测试，从零搭建 Cargo 工程并锁定上游 `simmock-core` 共享内核提交。
2. **规范化 PostgreSQL 16 全量 Schema**：一次性建立涵盖身份权限、资产与双轨环境、数据银行、场景/压测/同步、分区请求日志、以及完整 AI 工作流域的 **43 张规范化表**、`pg_trgm`/`GIN` 索引、部分唯一索引、声明式月度时间分区表（`PARTITION BY RANGE (created_at)`）及基于 `pg_try_advisory_lock` 的安全分区创建函数。
3. **密码学与双轨认证底座**：实现 `Argon2id` 密码哈希、`HKDF/AES-256-GCM`（绑定字段 AAD、`smenc:` 前缀封装）、JWT（带 `token_version` 会话即时吊销）、以及 `smp_` 项目服务令牌双轨 Bearer 鉴权。
4. **RBAC 权限矩阵与核心管理路由**：实现首次初始化 `setup`、登录/登出/改密/当前用户、用户管理、项目管理（支持 UUID 与 `code` 双寻址及保留前缀校验）、成员角色管理（含最后 `owner` 保护）、项目令牌签发与吊销、项目/全局审计日志查询、以及加密系统设置读写。

### 2.2 明确非目标（Non-Goals）
- 本期**不包含** `/mock/{project_code}/...` 全协议网关分发、`ServerStrictPolicy` SSRF 执行器、数据银行连接器及系统预设数据源 CRUD（属于下一阶段 `PRD-04A2`）。
- 本期**不包含**双轨三路双向同步 `/api/projects/{project_ref}/sync/pull|push`、`assets_manifest` 大文件传输及 `LoadReport` 上报/看板接口（属于 `PRD-04A3`）。
- 本期**不包含** AI 供应商调用、多步 Planner/Replan、Confirm Token 审批执行、Effect Scope 撤回逻辑及 `simmock-server/frontend/` 前端页面改写（分别属于 `PRD-04A3` 与 `PRD-04B`）。
- 本期**不包含** API 路径版本前缀（严格禁止 `/api/v1/` 等任何版本号路径）。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事
- 作为**首次部署平台的超级管理员**，我希望在空库状态下通过 `POST /api/auth/setup` 初始化管理员账号并自动拿到有效 JWT，以便立即开展团队配置；且一旦已有用户，任何并发或重复 `setup` 均应被原子拒绝（409）。
- 作为**项目负责人 (`owner`)**，我希望创建带项目唯一 `code` 的团队项目、邀请研发/测试成员并调整其角色、同时防止最后一个 `owner` 被误删或降级，以确保项目治理安全。
- 作为**CI 流水线或桌面伴侣端用户**，我希望管理员为指定项目签发仅显示一次明文的 `smp_` 令牌（可选 `read` / `write` 作用域与过期时间），并用该令牌访问对应项目允许范围的接口，同时确保 A 项目的令牌绝对无法越权访问 B 项目（403）。
- 作为**安全审计员**，我希望所有用户变更、密码修改、成员与令牌生命周期、系统密钥更新都在 `simmock_audit_logs` 留下结构化记录，且任何报错或日志均对 Bearer Token / 密码 / 私密配置进行脱敏处理。

### 3.2 端到端认证与 RBAC 判定流程

```mermaid
flowchart TD
    A["HTTP 请求抵达 Axum 网关"] --> B["提取 Authorization: Bearer &lt;credential&gt;"]
    B -->|"无凭证"| E1["401 server.auth_required（双语错误）"]
    B -->|"以 smp_ 开头"| C["SHA-256 摘要查询 simmock_project_tokens"]
    C -->|"不存在 / revoked / 已过期"| E2["401 server.token_invalid"]
    C -->|"有效"| D["检查作用域 read/write 与路径 project_ref 匹配"]
    D -->|"跨项目或写权限不足"| E3["403 server.forbidden"]
    D -->|"通过"| OK["放行并注入 ProjectAuthContext"]
    B -->|"JWT 格式"| F["校验 HS256 签名与过期时间"]
    F -->|"校验失败"| E4["401 server.jwt_invalid"]
    F -->|"校验通过"| G["查 simmock_users 校验未禁用且 token_version 一致"]
    G -->|"已禁用或版本失效"| E5["401 server.session_revoked"]
    G -->|"通过"| H["校验平台角色 / simmock_project_members 成员角色"]
    H -->|"角色不足或非项目成员"| E3
    H -->|"通过"| OK
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | PostgreSQL 唯一方言与全量 Schema | 强制要求连接串前缀为 `postgres://` 或 `postgresql://`（拒绝 SQLite / MySQL 等其余方言）。通过 `sqlx::migrate!("./migrations")` 建库，且根 `simmock_schema.sql` 与迁移文件在表、列、主键、外键、索引、部分唯一索引、声明式分区及分区函数上保持 100% 同构。 |
| `FR-02` | 分区与并发分区维护 | `simmock_request_logs` 与 `simmock_load_reports` 均采用 `PARTITION BY RANGE (created_at)` 并预置 `_default` 兜底分区；提供 SQL 函数 `simmock_ensure_monthly_partition(table_name TEXT, target_month DATE)`，使用 `pg_try_advisory_lock` 防并发 DDL 锁冲突。 |
| `FR-03` | 密码学基础设施 | 密码采用 `Argon2id`（每用户独立随机盐）；私密字段采用主密钥经 `HKDF-SHA256` 派生 256-bit 加密密钥后再用 `AES-256-GCM` 随机 96-bit Nonce + 绑定业务上下文 AAD（`table:scope:key`）加密，格式 `smenc:<b64_nonce>.<b64_ciphertext>`；`smp_` 令牌随机生成 `32` 字节高熵字节编码并以 SHA-256 十六进制摘要落库。 |
| `FR-04` | 双轨 Bearer 认证 | `AuthPrincipal` 提取器同时支持 JWT（含 `sub`、`username`、`is_super_admin`、`token_version`、`exp`）与 `smp_` 项目令牌；`change-password` 与 `logout` 原子递增用户 `token_version += 1` 使全部既有 JWT 即时失效。 |
| `FR-05` | 初始化与账号生命周期 | `POST /api/auth/setup` 仅在 `simmock_users` 为空时通过事务级 `pg_try_advisory_lock` 串行执行，创建首位 `super_admin` 并返回 JWT；`login` 统一校验用户存在性、启用状态与 `Argon2id` 密码（统一模糊错误码防枚举）；已禁用用户不可登录。 |
| `FR-06` | 用户管理 (`super_admin`) | 支持按关键字（`username` / `display_name` 利用 `pg_trgm` 索引匹配）与角色分页列表、新增用户（`username` 全库不区分大小写/精确规范唯一、强密码最小长度 8 位）、更新昵称/角色/禁用状态与重置会话。 |
| `FR-07` | 项目与成员 RBAC 治理 | 项目支持 `UUID` 或稳定 `code`（正则 `^[a-z0-9][a-z0-9_-]{1,62}$`，禁用保留字如 `api` / `auth` / `health` / `mock` / `assets` / `admin` / `system`）双寻址；创建项目在单事务内自动授予创建者 `owner` 成员身份并写审计日志；删除/降级最后一个 `owner` 必须被拦截（400/409）。 |
| `FR-08` | 项目级 `smp_` API 令牌 | 项目 `admin` / `owner` / `super_admin` 可创建指定 `scopes`（`read` / `write`）与可选过期时间的令牌，响应**仅在创建当次**返回 `plaintext_token`，列表及详查接口只返回 `token_prefix` 等脱敏元数据，严禁返回明文或 `token_hash`；支持软吊销 `DELETE /api/projects/{project_ref}/tokens/{token_id}`。 |
| `FR-09` | 审计日志与加密系统设置 | 所有关键写操作写入 `simmock_audit_logs`（`actor_type`、`actor_id`、`project_id`、`action`、`target_type`、`target_id`、`detail JSONB`、`request_id`、`client_ip`）；`GET/PUT /api/system/settings` 对 `is_secret = true` 键自动走 `AES-256-GCM` AAD 加密落库，读接口屏蔽真实密文，仅返回 `has_value` 标记与脱敏掩码。 |

### 4.1 HTTP API 路由契约（干净无版本号前缀）

| 路径 | 方法 | 鉴权要求 | 说明 |
| :--- | :--- | :--- | :--- |
| `/api/health` | `GET` | 公开 | 服务存活探针（Liveness） |
| `/api/health/ready` | `GET` | 公开 | 执行 `SELECT 1` 与关键表/迁移健康探测（Readiness） |
| `/api/auth/setup` | `POST` | 公开（仅空库一次） | 初始化首个 `super_admin`，返回用户信息 + JWT |
| `/api/auth/login` | `POST` | 公开 | 用户名密码认证，返回用户信息 + JWT |
| `/api/auth/logout` | `POST` | JWT | 递增 `token_version` 吊销当前用户会话 |
| `/api/auth/me` | `GET` | JWT | 获取当前用户资料与权限摘要 |
| `/api/auth/change-password` | `POST` | JWT | 校验旧密码后更新密码并递增 `token_version` |
| `/api/users` | `GET`, `POST` | `super_admin` | 分页搜索 / 创建平台用户 |
| `/api/users/{user_id}` | `PATCH` | `super_admin` | 修改用户昵称、禁用状态、超管标识或强制重置密码 |
| `/api/projects` | `GET`, `POST` | JWT | 列出当前用户有权访问的项目 / 创建新项目 |
| `/api/projects/{project_ref}` | `GET`, `PATCH`, `DELETE` | `viewer+` / `admin+` / `owner+` / `smp_`（读按作用域） | 查询（含 `is_public` 可控策略）、修改设置或删除项目 |
| `/api/projects/{project_ref}/members` | `GET`, `POST` | `viewer+` / `admin+` | 成员列表与添加项目成员 |
| `/api/projects/{project_ref}/members/{user_id}` | `PATCH`, `DELETE` | `admin+`（改 `owner` 需 `owner+` / `super_admin`） | 调整角色或移除成员（最后 `owner` 受保护） |
| `/api/projects/{project_ref}/tokens` | `GET`, `POST` | `admin+` | 列出脱敏项目令牌 / 签发 `smp_` 令牌（仅创建返明文） |
| `/api/projects/{project_ref}/tokens/{token_id}` | `DELETE` | `admin+` | 吊销指定项目令牌 |
| `/api/audit-logs` | `GET` | `super_admin` | 全局审计日志分页检索（支持 `project_id`/`action`/`actor_id` 过滤） |
| `/api/projects/{project_ref}/audit-logs` | `GET` | `admin+` | 指定项目级审计日志分页检索 |
| `/api/system/settings` | `GET` | `super_admin` | 列出系统配置（秘密字段仅返回 `is_secret` 与 `has_value`） |
| `/api/system/settings/{key}` | `PUT` | `super_admin` | 新增或更新系统配置（支持切换并加密保存秘密值） |

---

## 5. 协议、数据契约与存储分工

### 5.1 上游共享内核（`simmock-core`）
- 本期不修改 `simmock-core` 任何代码或生成契约；`simmock-server/backend/Cargo.toml` 锁定远端 `xm928042/simmock-core` 提交 `5c5f40e76239f9c724d425bcb2c7837937b89258`，复用其双语错误/脱敏思维与后续协议模型。

### 5.2 PostgreSQL 16 全量 43 表设计清单（`0001_initial_schema.sql` & `simmock_schema.sql`）

1. **身份权限与系统域（6 张表）**：
   - `simmock_users`（`id UUID PK`, `username CITEXT/VARCHAR`, `password_hash`, `display_name`, `email`, `avatar_object_id`, `locale`, `is_super_admin`, `is_disabled`, `must_change_password`, `token_version`, `default_ai_config_id`, `created_at`, `updated_at`）
   - `simmock_projects`（`id UUID PK`, `code`, `name`, `description`, `faker_locale`, `base_path`, `default_port`, `global_headers JSONB`, `cors_origins JSONB`, `upstream_proxy JSONB`, `default_datasource_id`, `owner_id FK`, `is_public`, `is_disabled`, `record_misses`, `log_retention_days`, `created_at`, `updated_at`）
   - `simmock_project_members`（`id UUID PK`, `project_id FK CASCADE`, `user_id FK CASCADE`, `role` CHECK `('viewer','member','admin','owner')`, `joined_at`, `UNIQUE(project_id, user_id)`）
   - `simmock_project_tokens`（`id UUID PK`, `project_id FK CASCADE`, `name`, `token_prefix`, `token_hash UNIQUE`, `scopes` CHECK `('read','write')`, `expires_at`, `revoked_at`, `created_by FK`, `created_at`）
   - `simmock_audit_logs`（`id UUID PK`, `project_id`, `actor_type`, `actor_id`, `actor_label`, `action`, `target_type`, `target_id`, `detail JSONB`, `request_id`, `client_ip`, `created_at`）
   - `simmock_system_settings`（`key VARCHAR PK`, `value_text`, `value_ciphertext`, `is_secret`, `description`, `updated_by`, `updated_at`）
2. **资产与双轨环境域（7 张表）**：
   - `simmock_environments`（含 `scope` CHECK `('local','server')`、`variables_json JSONB`、`secrets_ciphertext` 与 `canonical_hash`，`UNIQUE(project_id, slug)`）
   - `simmock_directories`（树形父子目录 + `canonical_hash`）
   - `simmock_apis`（支持 HTTP / GraphQL / SSE / WebSocket / gRPC 全协议元信息与 `JSONB` 步骤配置 + `pg_trgm` 检索）
   - `simmock_api_examples`（多协议匹配规则与延迟策略 `JSONB` + `latest_version_no` 乐观锁版本号）
   - `simmock_example_versions`（不可变 Stub 快照版本记录）
   - `simmock_storage_objects`（内容寻址 SHA-256 字节存储对象）
   - `simmock_assets`（项目资产清单，含 `asset_key` / `sha256` / `.proto` & CSV 元数据）
3. **数据银行域（6 张表）**：
   - `simmock_datasource_presets`（系统级预设数据源 + `secrets_ciphertext`）
   - `simmock_datasource_preset_grants`（预设数据源按项目授权）
   - `simmock_data_sources`（含 `managed_by_server`、`preset_id` 与加密凭据槽）
   - `simmock_datasource_user_grants`（数据源细粒度成员授权）
   - `simmock_bank_variables`（带 `3` 条部分唯一索引：全局唯一 / 接口级唯一 / 场景级唯一，同时保持 `ON DELETE CASCADE`）
   - `simmock_bank_operations`（SQL / Redis / HTTP 操作定义，`is_write` 门禁，`JSONB` 参数契约）
4. **场景、压测与双向同步域（4 张表）**：
   - `simmock_scenarios`（三段式 `setup_steps` / `main_steps` / `teardown_steps JSONB` 与 `canonical_hash`）
   - `simmock_load_plans`（加压模型、数据集绑定与 SLA 规则 `JSONB`）
   - `simmock_load_reports`（`PARTITION BY RANGE (created_at)`，含 `summary JSONB`、`sla_results JSONB`、`timeseries_1s JSONB`、`hdr_histogram_b64` 与 `_default` 分区）
   - `simmock_sync_revisions`（三路同步实体修订基线：`project_id + entity_kind + entity_key` 哈希锚点）
5. **请求日志域（1 张分区表 + 分区函数）**：
   - `simmock_request_logs`（`PARTITION BY RANGE (created_at)` + `GIN` on headers/query + `_default` 分区）
6. **完整 AI 工作流域（19 张表）**：
   - `simmock_ai_configs`、`simmock_ai_config_user_prefs`、`simmock_ai_config_user_grants`、`simmock_user_ai_permissions`、`simmock_ai_conversations`、`simmock_ai_messages`、`simmock_ai_capability_grants`、`simmock_ai_actions`、`simmock_ai_usage`、`simmock_ai_images`、`simmock_ai_workflow_tasks`、`simmock_ai_workflow_steps`、`simmock_ai_workflow_plan_history`、`simmock_ai_workflow_approval_records`、`simmock_ai_workflow_effect_scopes`、`simmock_ai_workflow_effects`、`simmock_ai_workflow_effect_generations`、`simmock_confirm_token_bindings`、`simmock_confirm_token_uses`。

---

## 6. 边界条件、异常处理与错误文案

统一错误响应体：`{ "error": { "code": "...", "message_zh": "...", "message_en": "...", "request_id": "..." } }`，严禁 500 堆栈逃逸或敏感字面量回显：

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范 |
| :--- | :--- | :--- |
| **数据库启动校验** | `DATABASE_URL` 传入 `sqlite://...` 或 `mysql://...` | 启动期立即失败并报错 `server.invalid_database_dialect`，明确提示仅支持 PostgreSQL。 |
| **并发 `setup` 竞态** | 多请求并发调用 `POST /api/auth/setup` | 通过 `pg_try_advisory_lock` + 用户总数校验，仅首位请求成功（201），其余返回 `409 server.setup_already_completed`。 |
| **密码修改与注销** | 修改密码或注销后持原 JWT 继续调用 | `token_version` 不匹配，立即返回 `401 server.session_revoked`。 |
| **加密篡改与跨上下文重放** | 修改 `smenc:` 密文字节，或用 A 键密文替换 B 键密文 | `AES-256-GCM` TAG / AAD 校验失败，返回结构化解密错误，绝不返回错误明文。 |
| **`smp_` 跨项目/越权/吊销/过期** | 用项目 A `read` Token 访问项目 B，或写项目 A，或使用已吊销/过期 Token | 已吊销/过期返回 `401 server.token_invalid`；跨项目或 `read` 调写接口返回 `403 server.forbidden`。 |
| **项目 governance 保护** | 尝试降级或删除项目最后一个 `owner`、或使用保留 `code` | 拦截并返回 `400/409`（`server.last_owner_protected` / `server.reserved_project_code`）。 |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：密码使用 `Argon2id`；系统配置秘密项与后续密文统一使用 `HKDF-SHA256` 派生密钥的 `AES-256-GCM`（绑定上下文 AAD）加密；`smp_` 令牌只存 SHA-256 摘要，明文仅创建返回一次；请求体与日志脱敏器统一擦除 `Bearer `、`smp_`、`smenc:` 及 JSON 密码字段。
- **RBAC 分层权限矩阵**：
  - 平台超管 (`is_super_admin = true`) 拥有全局用户管理、系统配置、全局审计与任意项目 `owner` 等效控制权（但在成员表中仍保留项目独立显式 `owner` 约束）。
  - 项目内严格分级：`viewer (1) < member (2) < admin (3) < owner (4)`。
  - `smp_` Token：仅在绑定 `project_id` 范围内生效；`read` 等效只读（GET），`write` 允许读写项目资产（禁止篡改项目成员、删除项目或管理 Token 自身权限升级，防止服务令牌横向扩权）。
- **并发与离线构建约束**：开发与 CI 无需连真库即可完成 `cargo check --locked --all-targets`（采用运行时参数化 `sqlx::query` + `sqlx::migrate!` 宏元数据自包含）。

---

## 8. 验收测试矩阵

| 验收项 | 覆盖内容 | 验证方法与门禁标准 |
| :--- | :--- | :--- |
| **DDL 同构校验** | 43 张表、全部索引（`GIN`/`pg_trgm`/部分唯一索引）、月度分区表与分区函数 | `tests/schema_parity.rs` 分别向临时 PG16 库执行 `sqlx::migrate!` 与 `simmock_schema.sql`，逐表/列/索引/函数比对全等 |
| **密码学安全单测** | `Argon2id` 哈希校验、`HKDF/AES-256-GCM` 正常与密文篡改/AAD 错误、JWT 与 `smp_` 摘要与日志脱敏 | `cargo test` 单元测试全过（覆盖篡改 panic 零发生与密文零回显） |
| **认证与 DB 约束集成** | `pg_try_advisory_lock` 分区创建、三部分唯一索引、`CASCADE` 删除、JWT `token_version` 吊销 | `tests/auth_crypto_pg.rs` 在真实 PG16 容器全绿 |
| **HTTP E2E 完整闭环** | 全部 `/api/...` 接口 + 并发 setup + 越权 + `smp_` 跨项目隔离 + 最后 `owner` 保护 + 密钥掩码 + 保留字校验 | `tests/auth_rbac_e2e.rs` 全绿（含 6+ 对抗边界用例） |
| **独立锁定构建门禁** | 临时移开根 `.cargo/config.toml` 后验证离线锁定一致性 | `cargo check --locked --all-targets && cargo test --locked -- --test-threads=1 && cargo clippy --locked --all-targets -- -D warnings` 全绿，0 警告 |
