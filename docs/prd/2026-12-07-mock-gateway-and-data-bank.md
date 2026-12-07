# 全协议 Mock 网关、资产与多协议接口管理、数据银行托管及场景压测计划 产品需求文档（PRD）

> **功能标识**：`mock-gateway-and-data-bank`（干净命名，禁止附带任何数字版本后缀）  
> **创建日期**：`2026-12-07`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`（锁定上游共享内核 `simmock-core` 提交 `5c5f40e76239f9c724d425bcb2c7837937b89258`）  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：在平台身份与 PostgreSQL 16 规范化基座落地后，团队需要一个无需桌面端常驻即可对外提供五协议动态 Mock、全生命周期接口/目录/示例版本管理、受控数据银行托管（含平台级系统预设数据源与防越权/防写/防 SSRF 护栏）以及三段式 `Scenario` / `LoadPlan` 资产管理的服务端能力。若缺少统一服务端 Mock 网关与托管数据银行，团队共享环境与 CI 自动化就无法稳定调用服务端动态 Stub，企业级 DBA 预设连接凭据也无法安全共享给研发成员。
- **目标用户与使用场景**：
  - **开发者 / 测试工程师**：管理目录树、HTTP/GraphQL/SSE/WebSocket/gRPC 接口与动态 Stub，利用 50 版本滚动历史快速回滚调试；调用 `/mock/{project_code}/{*sub_path}` 与 `x-simmock-project` gRPC 网关验证联调与边界场景；编排三段式 `Scenario` 与 `LoadPlan`。
  - **平台管理员（`super_admin`）**：统一录入并测试生产/测试库等系统预设数据源，按项目授权并可随时一键回收。
  - **项目管理员（`admin` / `owner`）**：管理项目级数据源、为特定项目成员精细化授予预设数据源使用权限、配置项目级 CORS 白名单与上游透传/Miss 录制、清理分区请求日志。
  - **CI 流水线 / 本地配套工具**：通过带有限权限的 `smp_` 项目令牌管理受授权的项目资产。
- **核心价值与成功指标**：
  - 全量复用 `simmock-core` 的匹配、模板、Faker、`DynamicProtoRegistry` 与 `BankConnectorManager` 算法真源，零算法分叉；
  - 公开 Mock 网关支持 HTTP、GraphQL、SSE、WebSocket 与 HTTP/2 gRPC（含 `x-simmock-project` Metadata 多项目路由与 `<project_code>.grpc.<domain>` Authority 提取），并在单次服务端口上并发稳定运行；
  - 数据银行凭据与加密变量零明文/零密文泄露，系统预设数据源对项目严格脱敏只读占位（`<server-managed>`），默认强制 `ServerStrictPolicy` 阻断 SSRF / DNS Rebinding；
  - 请求日志按月分区写入 `simmock_request_logs`，并强制经由 Secret Scrubber 脱敏。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. **资产、目录、多协议 API、Stub Example 版本控制与分区日志 CRUD**：完整支持目录防环路移动、五协议 API 唯一路由与 `pg_trgm` 检索、Example `If-Match`/`ETag` 乐观锁与最多 50 条滚动历史快照回滚、内容寻址静态/Proto 资产存储（`simmock_storage_objects` SHA-256 去重）以及分区请求日志查询与清理。
2. **数据银行托管与系统预设数据源体系**：支持 `super_admin` 管理系统预设数据源及项目级授权/级联撤销、`managed_by_server = TRUE` 占位脱敏防篡改保护、项目级用户授权门禁、三域银行变量（`global`/`api`/`scenario` 含加密槽位）、经由 `simmock_runner::BankConnectorManager` 与 `ServerStrictPolicy` 的只读词法门禁 + 参数化 SQL/Redis/HTTP 实时执行。
3. **单端口全协议 Mock 网关**：提供免用户 JWT 的 `/mock/{project_code}/{*sub_path}`（HTTP/GraphQL/SSE/WebSocket）与 HTTP/2 gRPC（`x-simmock-project` 与 `<code >.grpc.<domain>`），支持项目精确 CORS 白名单（拒绝 `*`）、`ServerStrictPolicy` 保护的上游透传与 `record_misses` 自动录制，以及自动按月分区的脱敏请求日志落库。
4. **三段式 Scenario & LoadPlan 管理**：提供 `Scenario` 与 `LoadPlan` 完整 CRUD、`canonical_hash` 计算、`detect_main_bank_ops` 高危提示及 `validate_sla_rules` 规则校验。

### 2.2 明确非目标（Non-Goals）
- 本期不包含双轨环境（`local` vs `server`）三路双向同步 `/sync/pull|push` 与 `LoadReport` 归档趋势看板（归属后续同步与压测归档迭代）；
- 本期不包含服务端异步高并发压测执行器与 AI 工作流引擎；
- 本期不改动前端 Vue 页面（将在后续协同交付）。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事
- 作为 **研发工程师**，我希望向服务端上传 `.proto` 资产、创建 gRPC/SSE/WS/GraphQL/HTTP 接口与 `$if`/`$set`/Faker 动态 Stub，并直接通过 `/mock/{project_code}/{*sub_path}` 或 `x-simmock-project` Metadata 发起真实客户端请求，以便团队共享稳定统一的 Mock 服务。
- 作为 **测试工程师**，我希望在修改 Stub Example 时使用 `If-Match` 乐观锁防止多人覆盖冲突，并在改错时从最近 50 次版本快照中一键回滚。
- 作为 **平台超级管理员**，我希望维护加密的系统预设数据库/Redis 连接并授权给指定项目，同时禁止项目成员看到真实 host/port/用户名/密码或私自修改，撤回授权时自动清除项目占位与用户授权。
- 作为 **项目管理员**，我希望控制哪些项目成员可以使用已被授权的系统预设数据源，并能配置项目精确域名 CORS 白名单与上游透传代理。

### 3.2 端到端业务流程

```mermaid
flowchart TD
    Req["入站请求 (Management /api/* 或 Gateway /mock/* 或 gRPC)"] --> Kind{"路由判定"}
    Kind -->|"/api/..."| Auth["Dual-track Bearer Auth + RBAC Guard"]
    Auth --> Repo["PostgreSQL 16 事务 CRUD / BankConnectorManager"]
    Repo --> Audit["Audit Log + 脱敏响应"]
    Kind -->|"/mock/{code}/{*sub_path} 或 application/grpc"| Resolve["解析项目 (code / x-simmock-project / Authority) + 校验未禁用"]
    Resolve --> Cors{"是否 /mock/* CORS / OPTIONS?"}
    Cors -->|"精确匹配 cors_origins"| Match["CompiledRoutes + simmock-matcher 匹配五协议 Stub"]
    Match -->|"命中 Stub"| Pre["执行 pre_steps + TemplateEngine 渲染 (ServerStrictPolicy)"]
    Match -->|"未命中且开启 upstream_proxy"| Proxy["RunnerHttpClient + ServerStrictPolicy 透传 (+可选 record_misses 录制)"]
    Match -->|"未命中且无代理"| Miss["返回 404 / gRPC UNIMPLEMENTED"]
    Pre --> Log["确保月分区 + Secret Scrubbing -> 写入 simmock_request_logs"]
    Proxy --> Log
    Miss --> Log
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 目录管理 | 支持 `GET/POST /api/projects/{ref}/directories`、`PATCH/DELETE /api/projects/{ref}/directories/{dir_id}`；创建/移动校验 `parent_id` 归属同项目且禁止将父目录设为自身或子孙目录；`path` 唯一冲突返回 409。 |
| `FR-02` | 多协议 API 管理 | 支持 `GET/POST /api/projects/{ref}/apis`、`GET/PATCH/DELETE /api/projects/{ref}/apis/{api_id}`；覆盖 `http`/`graphql`/`sse`/`websocket`/`grpc` 五种协议；列表支持 `protocol`、`directory_id` 与基于 `pg_trgm` 的 `q` 模糊过滤；唯一路由 `(project_id, protocol, method, path)` 冲突返回 409；更新加 `FOR UPDATE` 行锁防丢失更新并计算 `canonical_hash`。 |
| `FR-03` | Example 与 50 版本回滚 | 支持 `GET/POST .../examples`、`GET/PATCH/DELETE .../examples/{id}`、`GET .../versions`、`POST .../versions/{version_no}/rollback`；新建写入 `version_no = 1 (manual)`；更新支持 `If-Match` 头或 `expected_version_no` 乐观锁（不匹配返回 409），成功后版本递增写入快照并只保留最近 50 个版本；设置 `is_default = true` 时同一事务清除同 API 其余默认标记；返回 `ETag: "<latest_version_no>"`。 |
| `FR-04` | 内容寻址资产 | 支持 `GET/POST /api/projects/{ref}/assets`、`GET/DELETE /api/projects/{ref}/assets/{asset_id}`；实体字节按 SHA-256 存入 `simmock_storage_objects(source='db')` 实现跨资产去重；支持 `.proto` 等文本及 Base64 二进制；支持 `?download=true` 原始字节下载。 |
| `FR-05` | 请求日志管理 | 支持 `GET /api/projects/{ref}/logs`（支持 `protocol`、`api_id`、`status`、`q` 筛选与分页）、`GET .../logs/{log_id}` 及 `DELETE /api/projects/{ref}/logs`（`admin+`，记审计日志）。 |
| `FR-06` | 系统预设数据源 | 仅 `super_admin` 可操作 `/api/datasource-presets*`；密码使用 HKDF+AES-256-GCM 加密（AAD `simmock:datasource-preset:{id}`）落库，读接口仅返回 `has_secret`；`/test` 更新 `last_test_ok`/`last_test_at`；授权项目时原子 Upsert 项目 `managed_by_server = TRUE` 只读占位；撤销授权时原子级联清理 `preset_grants`、`user_grants`、占位数据源及项目 `default_datasource_id`。 |
| `FR-07` | 数据银行托管与执行 | 项目数据源 CRUD 与 `/test` 禁止 `PATCH/DELETE` 修改 `managed_by_server = TRUE` 占位（403），读接口强制脱敏 `host: "<server-managed>", port: null, username: ""`；`user-grants` 控制普通成员对预设数据源的执行权；银行变量强制三域外键唯一性及加密槽位（`is_secret = true` -> `value = null`）；银行操作执行强制通过 `BankConnectorManager` 或 `RunnerHttpClient`（默认 `ServerStrictPolicy` + `is_write` 词法防写门禁 + 参数化编译 + JSONPath 提取）。 |
| `FR-08` | 全协议 Mock 网关 | `/mock/{project_code}/{*sub_path}`（免用户 JWT）支持 HTTP/GraphQL/SSE/WS；`/{package}.{Service}/{Method}` 且 `content-type: application/grpc*` 通过 `x-simmock-project` 或 `<code >.grpc.<domain>` Authority 路由，使用项目 `.proto` 资产编译 `DynamicProtoRegistry` 并返回合规 gRPC 帧与 Trailers；精确 `cors_origins`（拒绝 `*`）；支持透传代理与 `record_misses` 自动录制；每笔请求脱敏写入月度分区 `simmock_request_logs`。 |
| `FR-09` | Scenario & LoadPlan 管理 | 提供 `/api/projects/{ref}/scenarios*` 与 `/api/projects/{ref}/load-plans*` 完整 CRUD；自动检测 `main_steps` 内数据库/Redis 操作返回 `main_bank_ops_warning`；校验 `scenario_id` 同项目归属及 `sla_rules` 结构；计算 `canonical_hash`。 |

### 4.1 服务端协作权限规则（`simmock-server`）
- 平台级系统预设接口（`/api/datasource-presets*`）：严格仅允许 `is_super_admin = true` 的平台用户；`smp_` 项目令牌及普通用户一律返回 `403 Forbidden`。
- 项目内读接口（目录、API、Example、版本、资产、日志、数据源列表、银行变量、银行操作、Scenario、LoadPlan）：需至少 `viewer`（或 `read`+ 范围项目令牌）。
- 项目内日常写接口（目录/API/Example/回滚/资产/普通数据源/银行变量/操作增改删与执行/Scenario/LoadPlan）：需至少 `member`（或 `write` 范围项目令牌）。
- 敏感管理接口（清理请求日志 `DELETE /logs`、管理预设数据源用户授权 `/datasources/{id}/user-grants*`）：需项目 `admin`/`owner`（`smp_` 令牌受角色上限约束，最高仅为 `member`，绝不可越权执行 `admin` 操作）。

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）
- 本期不修改 `simmock-core` 任何代码，锁定 `rev = "5c5f40e76239f9c724d425bcb2c7837937b89258"`；
- 直接复用 `simmock_matcher`（`CompiledRoutes`、`match_stub`、`match_graphql`、`match_sse`、`match_ws_handshake`、`evaluate_ws_message`、`match_grpc`）、`simmock_template`（`TemplateEngine`、`ServerStrictPolicy`、`OutboundPolicy`、`GuardedHttpClient`、`RenderBudget`）、`simmock_protocol`（统一结构体、`CanonicalHash` 规则）、`simmock_runner`（`BankConnectorManager`、`SecretProvider`、`DynamicProtoRegistry`、`decode_grpc_frames`、`encode_grpc_frame`、`RunnerHttpClient`、`detect_main_bank_ops`、`validate_sla_rules`）。

### 5.2 服务端存储与接口（`simmock-server`）
- **PostgreSQL 表结构**：复用 `0001_initial_schema.sql` 已创建的 43 张表（含 `simmock_directories`、`simmock_apis`、`simmock_api_examples`、`simmock_example_versions`、`simmock_storage_objects`、`simmock_assets`、`simmock_datasource_presets`、`simmock_datasource_preset_grants`、`simmock_data_sources`、`simmock_datasource_user_grants`、`simmock_bank_variables`、`simmock_bank_operations`、`simmock_scenarios`、`simmock_load_plans`、`simmock_request_logs` 及 `simmock_ensure_monthly_partition`）；
- **全量无版本前缀路由**：严禁出现 `/api/v1` 等版本后缀。

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **并发与乐观锁冲突** | 两个客户端持旧 `ETag` / `expected_version_no` 并发 PATCH 同一 Example | 事务 `FOR UPDATE` 序列化校验，后者返回 `409 Conflict`（含 `current_version_no`） |
| **目录环路** | PATCH 目录将 `parent_id` 设为自身或其子孙目录 | 检测祖先链，直接返回 `422 Unprocessable Entity` |
| **系统预设防篡改与防越权** | 普通成员 PATCH/DELETE `managed_by_server=true` 数据源，或未获 `user_grant` 执行 | 均返回 `403 Forbidden`，响应中永不暴露预设真实 host/port/username/secret |
| **只读门禁与 SSRF** | `is_write=false` 执行 `INSERT/DROP/SET`，或默认策略下向 `127.0.0.1` / `169.254.169.254` 发起数据源连接/透传/模板请求 | 立即被 `BankConnectorManager` / `ServerStrictPolicy` 拦截并结构化返回 `400`/`403`（透传记录诊断并返回 502） |
| **异常 CORS 与非法路径** | `cors_origins` 含 `*`；`/mock/{code}/../../etc/passwd`；缺失 `x-simmock-project` 的 gRPC | `cors_origins` 校验拒绝 `*`；路径段拦截 `..`/`\0` 返回 400；gRPC 返回标准 HTTP 200 + `grpc-status: 5` Trailer |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：加密变量、数据源密码、预设密码全部 HKDF-SHA256 + AES-256-GCM 密文存储（含实体专属 AAD）；读接口永不回传明文或密文；网关与透传录制、请求日志写库全面经过 `scrub_secrets` / `scrub_json_secrets` 清理 Authorization、Cookie、API Key、`smp_` 等敏感字段；
- **出站安全**：`AppState::new` 生产默认强制注入 `ServerStrictPolicy::new()`，统一约束 DB/Redis 连接器、透传代理 `RunnerHttpClient` 与模板 `http_*` 函数 `GuardedHttpClient`；
- **连接与延迟护栏**：单请求体上限保持 1 MiB，Mock Stub 延迟上限封顶防止慢速连接耗尽；日志写入自动按需初始化当月分区表避免大表膨胀。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T2`（涉及加密凭据解密、`ServerStrictPolicy` SSRF 防护、只读词法门禁、全协议 Mock 网关、乐观锁并发、分区日志与 RBAC）。
- **端到端验收清单**：
  - [ ] `tests/assets_apis_e2e.rs`：目录防环路、多协议 API CRUD 与模糊检索、Example 乐观锁 409 + 50 条滚动版本修剪与回滚、内容寻址资产去重下载、日志查询清理；
  - [ ] `tests/data_bank_e2e.rs`：预设数据源授权/脱敏只读占位/防项目修改/级联撤销、用户级授权门禁、默认 `ServerStrictPolicy` 拦截 `127.0.0.1` & `169.254.169.254`、真实 PostgreSQL 16 连接与参数化查询 + JSONPath 提取、`is_write` 拦截与放行、加密变量零泄露；
  - [ ] `tests/mock_gateway_e2e.rs`：真实 TCP + HTTP/1.1 + WebSocket + SSE + HTTP/2 gRPC 网关全协议实测、`x-simmock-project` 路由、精确 CORS、SSRF 拦截透传、透传录制 `is_recorded = true`、脱敏分区日志落库、Scenario/LoadPlan CRUD；
  - [ ] 脱离 workspace 根 `.cargo/config.toml` 后 `--locked --offline` 执行 `cargo check --all-targets`、`cargo test -- --test-threads=1`、`cargo clippy --all-targets -- -D warnings` 全绿；
  - [ ] 同步更新 `simmock-server/README.md` 与 `simmock-server/backend/README.md`。
