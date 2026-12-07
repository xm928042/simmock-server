# 双轨环境与三路双向同步、内容寻址大文件流式传输、压测报告归档及协作台增量页面 产品需求文档（PRD）

> **功能标识**：`sync-load-reports-and-console`（干净命名，禁止附带任何数字版本后缀）  
> **创建日期**：`2026-12-07`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`（锁定上游共享内核 `simmock-core` 提交 `5c5f40e76239f9c724d425bcb2c7837937b89258`，协议无缝对接 `simmock-desktop` 与 `simmock-cli`）  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：`simmock-core` 与 `simmock-desktop` 已实现了双轨环境（`local` vs `server`）契约、`compute_project_sync_plan` 三路双向同步计算、`assets_manifest` 大文件分离机制以及 `simmock-cli load --push-server` 压测报告推送客户端，但 `simmock-server` 尚未暴露对应的 `/environments`、`/sync/pull`、`/sync/push`、`/assets/blobs/{sha256}` 与 `/load-reports` 服务端真源接口，团队协作台前端也缺少双轨环境、场景/压测计划与压测报告趋势看板。
- **目标用户与使用场景**：
  - **开发者（Desktop / CLI）**：在本地调试与版本化管理 `local` 环境与 API/Scenario 资产，并安全地与团队 Server 拉取 `server` 环境和系统预设数据源（只读占位）、通过三路哈希比对解决冲突后增量推送；将百万行 CSV、`.proto` 与大附件通过内容寻址流式接口独立传至服务端。
  - **CI 流水线 / 性能测试工程师**：通过 `simmock-cli load --push-server` 或桌面工作台将 `LoadReportEnvelope`（含 `hdr_histogram_b64` 与 1 秒分辨率时序）自动推送至服务端按月分区归档，并在团队控制台回看历次延迟分布趋势与 SLA 通过率。
- **核心价值与成功指标**：
  - 全量复用 `simmock_protocol`（`SimMockProjectEnvelope`、`compute_project_sync_plan`、`validate_project_secrets`、`LoadReportEnvelope`）与 `simmock_runner`（`merge_hdr_histograms_b64`、`histogram_to_latency_summary`），实现服务端、桌面端与 CLI 100% 同构；
  - 双向同步与环境接口零明文 Secret 泄露，绝对保护 `managed_by_server = TRUE` 预设占位不被桌面/CLI 推送覆盖，保留服务端已有密文槽位；
  - 大文件 `blobs/{sha256}` 独立支持 32 MiB 流式上传下载且严格校验 SHA-256 与项目归属隔离；
  - Vue 3 团队协作台补充双轨环境、Scenario/LoadPlan 与压测报告趋势看板并 100% 通过类型检查、打包及中英双语 i18n 守卫门禁。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. **双轨环境 CRUD**：完整支持 `local` / `server` 双轨环境管理，敏感变量 `default_value = null` 强制校验、HKDF+AES-256-GCM AAD 加密槽位及读响应脱敏。
2. **三路双向同步引擎**：提供 `GET /api/projects/{ref}/sync/pull` 与 `POST /api/projects/{ref}/sync/push`，兼容 `simmock-desktop` 包裹报文与 `simmock-cli` 裸 `SimMockProjectEnvelope`；基于 `compute_project_sync_plan` 与 `simmock_sync_revisions` 实现三路冲突检测（409 返回完整冲突计划）、不可变系统预设保护与已有密文保留。
3. **内容寻址大文件流式传输**：提供 `HEAD/PUT/GET /api/projects/{ref}/assets/blobs/{sha256}`，支持最高 32 MiB 实体上传与 SHA-256 强校验、去重入库及防跨项目 IDOR 读取隔离。
4. **压测报告分区归档与无损趋势聚合**：提供 `POST/GET/DELETE /api/projects/{ref}/load-reports` 与 `GET .../load-reports/trends`，按月自动维护 `simmock_load_reports` 分区，校验并存储 `hdr_histogram_b64`，并在趋势接口无损合并多份直方图计算真实全局分位数。
5. **Vue 3 团队协作台增量页面**：在 `simmock-server/frontend` 新增双轨环境、场景与压测计划、压测报告趋势三个子页面及无版本 `/api/...` 客户端，保持双语 i18n 全绿。

### 2.2 明确非目标（Non-Goals）
- 本期不修改 `simmock-core` 与 `simmock-desktop` 代码，仅通过集成测试直接校验其既有契约格式的 100% 互通；
- 本期不实现 AI 助手全套多供应商规划/审批引擎（归属后续 AI 工作流迭代）。

---

## 3. 核心用户故事与端到端流程

```mermaid
flowchart LR
    Local["Desktop / CLI"] -->|"1. HEAD/PUT /assets/blobs/{sha256}"| Blob["simmock_storage_objects (SHA-256)"]
    Local -->|"2. GET /sync/pull?env_scope=..."| Pull["组装 SimMockProjectEnvelope (含 base_hashes, 脱敏)"]
    Local -->|"3. compute_project_sync_plan"| Plan{"无未决冲突?"}
    Plan -->|"POST /sync/push"| Push["校验零明文Secret -> 事务锁 -> 三路检查 -> 原子Upsert + 保留预设/密文"]
    CLI["simmock-cli load --push-server"] -->|"POST /load-reports"| Archive["校验 HdrHistogram + 建月分区 -> simmock_load_reports"]
    UI["Vue 3 团队协作台"] -->|"GET /environments, /scenarios, /load-reports/trends"| Archive
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 双轨环境管理 | `GET/POST /api/projects/{ref}/environments`、`GET/PATCH/DELETE .../environments/{env_id}`；校验 `scope IN ('local','server')`；`is_secret = true` 变量 `default_value` 强制置 `null` 存 `variables_json`，明文通过 `secret_values` 传入并以 AAD `simmock:environment:{project_id}:{env_id}` 加密存 `secrets_ciphertext`；同 `(project_id, scope)` 仅允许单个 `is_default = true`。 |
| `FR-02` | 同步拉取 `/sync/pull` | `GET /api/projects/{ref}/sync/pull`（`Viewer+`）；支持 `?env_scope=local|server`、`?include_local_envs=true|false`；返回 `{ project: SimMockProjectEnvelope, base_hashes }`；系统预设数据源严格脱敏为 `<server-managed>` + `server-preset://{id}`；强制通过 `validate_project_secrets`。 |
| `FR-03` | 同步推送 `/sync/push` | `POST /api/projects/{ref}/sync/push`（`Member+`）；同时支持 `{ project, base_hashes?, conflict_strategy?, include_local_envs? }` 与裸 `SimMockProjectEnvelope`；入站立即运行 `validate_project_json_secrets` & `validate_project_secrets`；存在 `base_hashes` 且非强制策略时运行 `compute_project_sync_plan` 检测冲突（有冲突返回 `409 Conflict` + `plan`）；保护 `managed_by_server=true` 数据源与已有 `secrets_ciphertext`；按实体更新 `simmock_sync_revisions` 并返回 `missing_asset_blobs`。 |
| `FR-04` | 大文件 Blob 流式 | `HEAD/PUT/GET /api/projects/{ref}/assets/blobs/{sha256}`；`PUT` 支持最高 32 MiB，实算 SHA-256 必须匹配路径；写入 `simmock_storage_objects` 并回填同项目同哈希 `simmock_assets.object_id`；`GET`/`HEAD` 严格校验当前项目存在对应 `simmock_assets` 引用，防止跨项目遍历已存在哈希读取他人文件内容。 |
| `FR-05` | 压测报告归档 | `POST /api/projects/{ref}/load-reports`（`Member+` / `smp_` write）；校验 `format == "simmock-load-report"`、非空 `report_id`、RFC-3339 起止时间、有限数值及合法 `hdr_histogram_b64`（`<= 512 KiB`）；自动创建当月 `simmock_load_reports` 分区并写入。 |
| `FR-06` | 压测趋势聚合 | `GET /api/projects/{ref}/load-reports` & `GET .../trends` & `GET/DELETE .../load-reports/{id}`；趋势按时间升序返回关键指标并调用 `merge_hdr_histograms_b64` 无损聚合多份直方图计算真实 P50/P90/P95/P99/P99.9；删除仅限 `Admin+`（拦截 `smp_` 令牌）。 |
| `FR-07` | Vue 协作台增量页面 | 新增 `environments.ts`/`sync.ts`/`scenarios.ts`/`loadReports.ts` 与 `ProjectEnvironmentsView.vue`、`ProjectScenariosView.vue`、`LoadReportsView.vue`；挂载至 `WorkbenchView.vue` 子路由；全部文案经 `vue-i18n` 中英双语覆盖，通过 `vue-tsc`、`vite build` 与守卫测试。 |

---

## 5. 协议、数据契约与三仓职责分工

- **`simmock-core`**：锁定 `rev = "5c5f40e76239f9c724d425bcb2c7837937b89258"`，复用 `SimMockProjectEnvelope`、`compute_project_sync_plan`、`validate_project_secrets`、`LoadReportEnvelope`、`decode_hdr_histogram_b64`、`merge_hdr_histograms_b64`、`histogram_to_latency_summary`。
- **`simmock-desktop` / `simmock-cli`**：保持现有同步与 `--push-server` 协议不变，由服务端兼容其请求与响应格式。
- **`simmock-server`**：复用 `0001_initial_schema.sql` 中已有表（`simmock_environments`、`simmock_sync_revisions`、`simmock_load_reports`、`simmock_assets`、`simmock_storage_objects` 等）与 `simmock_ensure_monthly_partition(TEXT, DATE)`，无 DDL 变更。

---

## 6. 边界条件、异常处理与安全约束

- **Secret 零泄露**：`/sync/pull` 强制 `validate_project_secrets`；`/sync/push` 拒绝任何携带明文密值的请求且保留服务端密文不被覆盖；环境读接口永不回传明文与密文。
- **Blob 防跨项目 IDOR**：因 `simmock_storage_objects` 全局按 `(source, sha256)` 去重，任何项目对 `/assets/blobs/{sha256}` 执行 `GET` 或 `HEAD` 前必须校验当前项目在 `simmock_assets` 中确实拥有该 `sha256` 记录。
- **三路并发与锁序**：`/sync/push` 与环境变更全部先锁 `simmock_projects FOR UPDATE`，避免与成员/数据源/目录删除产生 AB-BA 死锁。
- **月度分区时钟一致性**：与 `simmock_request_logs` 一致，单次获取 `now = Utc::now()` 同时用于建分区与写入 `created_at`。

---

## 7. 验收标准与测试矩阵

- **风险定档**：`T2`（跨端双向同步引擎、密文保护、32 MiB 内容寻址流式、HdrHistogram 解压与跨项目 Blob 隔离、PostgreSQL 分区维护与前端构建门禁）。
- **验收清单**：
  - [ ] `tests/sync_and_load_reports_e2e.rs`：双轨环境密文保护、`/sync/pull` & `/sync/push`（Desktop 与 CLI 双形态、三路冲突 409、强制覆盖、`managed_by_server` 只读不可变、既有密文保留）、`blobs/{sha256}` SHA 校验 + 跨项目 IDOR 拦截 + 回填关联、`LoadReport` 分区写入 + HdrHistogram 非法拦截 + 无损趋势合并 + `Admin+` 删除；
  - [ ] 脱离根 `.cargo/config.toml` 后 `--locked --offline` 执行 `cargo check --all-targets`、`cargo test -- --test-threads=1`、`cargo clippy --all-targets -- -D warnings` 全绿；
  - [ ] `simmock-server/frontend`：`vue-tsc --noEmit`、`npm run build`、`iter4a3-console.test.mts` 及双语守卫测试全绿。
