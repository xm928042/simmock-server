# 审计日志快照对比与一键还原 产品需求文档（PRD）

> **功能标识**：`audit-log-snapshot-and-restore`  
> **创建日期**：`2026-12-14`  
> **状态**：`已锁版`  
> **涉及仓库**：`simmock-server`  
> **关联架构章节**：[simmock-architecture.md](file:///Users/zhouxiongwang/Documents/SimMock-Workspace/docs/architecture/simmock-architecture.md)

---

## 1. 背景与问题定义

- **要解决的真实痛点**：当前团队协作平台的审计日志（`simmock_audit_logs`）仅在 `detail` 中写入了少量摘要字段（如接口的 `protocol`/`method`/`path`/`name`），没有记录变更前后的完整资源快照，也没有提供后端还原接口；前端适配层把 `snapshot_before` 固定置为 `null`，导致审计日志列表中的 `api.update` 等所有更新与删除记录都无法展开真实字段级 Diff，且操作列全部显示 `—` 无还原按钮。此外，筛选器传入的泛动词（如 `update`/`create`/`delete`）与后端存储的带域前缀动作名（如 `api.update`）存在精确匹配断层，导致筛选结果为空或标签展示不直观。
- **目标用户与使用场景**：项目管理员（`Admin`/`Owner`）与平台超级管理员（`super_admin`）在日常协同中误改接口配置、误删响应模板、误调目录结构、误改/误删环境变量或误改/误删项目配置时，需要在审计日志中直观对比变更前后差异并一键还原到变更前状态。
- **核心价值与成功指标**：
  - 覆盖 5 类核心配置资产（`api`、`example`、`directory`、`environment`、`project`）的全生命周期快照记录与一键还原；
  - 严格守住「零 Secret 泄露红线」，审计日志快照与读响应中 100% 不含环境变量密钥明文与 `smenc:` 密文；
  - 单字段超过 256 KiB 自动截断防表膨胀，还原时明确拦截禁止写回残缺内容；
  - 误还原动作本身记录 `*.restore` 审计与前后快照，可二次还原撤回。

---

## 2. 目标与非目标（Scope & Non-Goals）

### 2.1 本期目标（Goals）
1. **数据库快照列扩展**：为 `simmock_audit_logs` 新增 `snapshot_before JSONB NULL` 与 `snapshot_after JSONB NULL` 两列，同步 SQLx 迁移脚本与 `simmock_schema.sql`。
2. **五类资源快照写入**：在 `api`、`example`、`directory`、`environment`、`project` 的创建、更新、删除（及 `example.rollback`）同一事务内自动写入脱敏后的完整快照，且对超 256 KiB 单字段自动截断并标记 `__truncated_fields__`。
3. **统一还原引擎与路由**：提供全局 `POST /api/audit-logs/{audit_id}/restore` 与项目级 `POST /api/projects/{project_ref}/audit-logs/{audit_id}/restore` 两个还原接口，完成 RBAC 校验、冲突/外键/成环检测、单事务写回、重算 `canonical_hash` / `example_versions`、环境变量密文安全保留及双语 `warnings` 返回，并记录 `{target_type}.restore` 审计日志。
4. **查询筛选增强**：审计查询接口返回 `snapshot_before`、`snapshot_after`、`can_restore`，支持精确动作名（`api.update`）与泛动词（`create`/`update`/`delete`/`restore`/`rollback`）双口径筛选，补齐 `since`/`until` 时间筛选及快照关键字搜索。
5. **前端双视图打通与手册同步**：完善全局审计页（`AuditLogsView.vue`）与项目变更历史页（`ProjectSettingsView.vue`）的环境变量资源类型、操作筛选、字段级 `AuditDiff`、一键还原及双语警告展示，并同步更新中英文用户手册。

### 2.2 明确非目标（Non-Goals）
- 不涉及 `simmock-core` 契约结构改动与 `simmock-desktop` 本地工作区改动；
- 不对历史已落库且 `snapshot_before IS NULL` 的旧审计日志做回溯补全（旧记录继续安全显示 `—` 不可还原）；
- 不支持成员变更（`member`）、Token、数据银行连接器或 `*.create` 动作的一键还原；
- 环境变量密钥值**绝不**写入审计快照，因此不提供“历史密钥明文回滚”（仅保留当前有效密文并对缺失密钥给出双语补填提醒）。

---

## 3. 核心用户故事与端到端流程

### 3.1 用户故事
- 作为 **项目管理员**，我希望在修改或删除接口、响应模板、目录、环境变量或项目配置后，能在审计日志中展开看到字段级变更前后对比，并点击「还原此变更」一键恢复到改前状态。
- 作为 **安全审计负责人**，我希望环境变量的审计快照和对比界面只展示非敏感变量值与敏感变量键名列表，绝不暴露任何密钥明文或密文，同时在还原后明确提醒需要补填的缺失密钥。
- 作为 **平台超级管理员**，我希望在误删项目后能够从全局审计日志中重建被删项目基础配置，并在误操作还原后可以针对 `*.restore` 记录再次还原回来。

### 3.2 端到端业务流程与状态机

```mermaid
flowchart TD
    A["用户点击审计行「还原」并二次确认"] --> B["前端调用 POST /api/.../audit-logs/{id}/restore"]
    B --> C["JWT 用户认证（拒绝 ProjectToken）"]
    C --> D["加载审计记录并校验项目作用域防 IDOR"]
    D --> E{"校验可还原条件<br/>类型/动作/快照/未截断/RBAC"}
    E -->|"不满足"| F["返回 400/403/404 双语错误"]
    E -->|"满足"| G["开启事务并按既定锁顺序加锁"]
    G --> H{"按资源类型与动作执行写回<br/>update/restore/rollback 或 delete"}
    H -->|"唯一键冲突/成环/父级缺失"| I["回滚并返回 409/422/404 双语错误"]
    H -->|"成功"| J["记录 {target_type}.restore 新审计并提交事务"]
    J --> K["返回 200 OK（含 audit_id 与 warnings）"]
    K --> L["前端刷新列表并展示成功与双语警告提示"]
```

---

## 4. 详细功能需求规格（Functional Requirements）

| 编号 | 需求模块 | 详细规则（前置条件、输入、处理逻辑、输出与默认行为） |
| :--- | :--- | :--- |
| `FR-01` | 快照预处理与截断守卫 | 写入 `snapshot_before`/`snapshot_after` 前先经 `crypto::scrub_json_secrets` 脱敏；对顶层 JSON 对象的每个字段计算序列化字节数，超过 `262,144` 字节（256 KiB）时替换为 `{ "__truncated__": true, "field": "<key>", "original_bytes": <n> }`，并在顶层追加 `"__truncated_fields__": [...]`。读取返回时再次执行 `scrub_json_secrets`。 |
| `FR-02` | 五类资源快照写入 | `api`、`example`、`directory`、`environment`、`project` 的 `create` 仅写 `snapshot_after`；`update` / `example.rollback` / `*.restore` 同时写 `snapshot_before` 与 `snapshot_after`；`delete` 在事务删除前锁定并读取完整旧状态写入 `snapshot_before`（`api.delete` 附带被级联删除的 `examples` 快照数组），`snapshot_after = NULL`。 |
| `FR-03` | `api` 还原规则 | `api.update`/`api.restore` 写回全部业务字段并重算 `canonical_hash`，若原 `directory_id` 对应目录已删除则降级置 `NULL` 并返回双语 `warning`。`api.delete` 以原 `id` 重建接口并重算 `canonical_hash`，同时恢复 `snapshot_before.examples` 中记录的响应模板（补写 `version_no = 1, source = 'rollback'`）。路由唯一键 `(project_id, protocol, method, path)` 冲突返回 409。 |
| `FR-04` | `example` 还原规则 | 先锁定所属 `api_id`（所属接口已删返回 404）。`example.update`/`example.rollback`/`example.restore` 写回全字段、维护 `is_default` 互斥、递增 `latest_version_no`、追加 `simmock_example_versions`（`source = 'rollback'`）并裁剪保留最近 50 版。`example.delete` 以原 `id` 重建模板并写入 version 1。`(api_id, name)` 冲突返回 409。 |
| `FR-05` | `directory` 还原规则 | 获取项目目录树咨询锁 `acquire_directory_tree_lock`。`directory.update`/`directory.restore` 校验 `parent_id` 不自指且不成环（成环返回 422 `server.directory_cycle`），原父目录已删则降级置 `NULL` 并返回 `warning`，重算 `canonical_hash`。`directory.delete` 以原 `id` 重建目录。`(project_id, path)` 冲突返回 409。 |
| `FR-06` | `environment` 还原与密钥保护 | 快照仅含 `id`, `project_id`, `slug`, `name`, `scope`, `is_default`, 脱敏 `variables`（secret 变量 `default_value = None`）, `secret_keys`, `has_secret`，严禁包含明文密钥或 `secrets_ciphertext`。`environment.update`/`environment.restore` 还原非敏感字段与变量声明、维护同 `scope` 的 `is_default` 互斥、重算 `canonical_hash`，并解密现有 `secrets_ciphertext` 仅保留还原后仍声明为 `is_secret` 的密钥重新加密落库；对快照中存在但当前缺失的密钥键名返回双语 `warning`。`environment.delete` 以原 `id` 重建环境（`secrets_ciphertext = NULL`），若原存在敏感变量则返回双语补填 `warning`。`(project_id, slug)` 冲突返回 409。 |
| `FR-07` | `project` 还原规则 | `project.update`/`project.restore`（项目 `Admin+`）还原名称、描述、`faker_locale`、`base_path`、`default_port`、`global_headers`、`cors_origins`、`upstream_proxy`、`is_public`、`is_disabled`、`record_misses`、`log_retention_days`（不修改 `code`/`owner_id`）。`project.delete`（仅 `super_admin`）校验 `code`/`id` 不冲突后重建项目行并补写 `owner` 成员记录（原 `owner_id` 用户已删时回退为当前操作管理员并返回 `warning`，失效的 `default_datasource_id` 置 `NULL`），同时返回 `warning` 提醒级联删除的子资源需单独恢复。 |
| `FR-08` | 审计查询筛选增强 | `GET /api/audit-logs` 与 `GET /api/projects/{project_ref}/audit-logs` 返回 `snapshot_before`、`snapshot_after`、`can_restore`。`action` 含 `.` 时精确匹配，不含 `.` 时匹配 `action = $x OR action LIKE '%.<x>'`；支持可选 RFC3339 `since`/`until`；`keyword` 覆盖 `detail`、`snapshot_before`、`snapshot_after`。 |
| `FR-09` | 还原留痕与二次还原 | 每次还原在同一事务内记录 `{target_type}.restore` 新审计日志；`update` 还原记录还原前后快照，支持用户再次点击还原撤回误还原；`delete` 还原的 `snapshot_before = NULL`，表现为重建资源。 |

### 4.1 桌面端交互规格（`simmock-desktop`）
- 本期不涉及桌面端变更。

### 4.2 服务端与团队协作规格（`simmock-server`）
- **全局审计日志页（`AuditLogsView.vue`）** 与 **项目变更历史页（`ProjectSettingsView.vue`）**：
  - 资源类型筛选与标签新增「环境变量 / Environment」（`environment`）；
  - 操作类型筛选与标签支持「还原 / Restore」（`restore`）与「回滚 / Rollback」（`rollback`），并对带前缀动作（如 `api.update`、`environment.delete`）统一归一化渲染；
  - 展开行通过 `AuditDiff` 渲染真实 `snapshot_before` / `snapshot_after` 字段级差异（忽略内部 `__truncated_fields__` 元数据噪声）；
  - 符合 `canRestore` 条件的记录在操作列展示还原图标/按钮，点击二次确认后调用对应还原接口，成功后刷新列表并按当前语言弹出后端返回的 `warnings`。

### 4.3 CLI 行为规格（`simmock-cli`）
- 本期不涉及 CLI 变更。

---

## 5. 协议、数据契约与三仓职责分工

### 5.1 上游共享内核（`simmock-core`）
- 本期无变更，继续复用 `simmock-protocol` 的 `canonical_sha256` 与 `environment_canonical_sha256`。

### 5.2 桌面端宿主与存储（`simmock-desktop`）
- 本期无变更。

### 5.3 服务端存储与接口（`simmock-server`）
- **PostgreSQL DDL 变动**：
  - 迁移文件：`backend/migrations/0004_audit_log_snapshots.sql`
  - 全量 DDL：`simmock_schema.sql` 中 `simmock_audit_logs` 表末尾（`created_at` 之后）同步新增：
    - `snapshot_before JSONB NULL`
    - `snapshot_after JSONB NULL`
- **HTTP API 契约（无版本前缀）**：
  - `GET /api/audit-logs` & `GET /api/projects/{project_ref}/audit-logs`：新增查询参数 `since`、`until`，返回项新增 `snapshot_before`、`snapshot_after`、`can_restore`。
  - `POST /api/audit-logs/{audit_id}/restore`：全局审计还原。
  - `POST /api/projects/{project_ref}/audit-logs/{audit_id}/restore`：项目级审计还原（强校验 `audit_log.project_id == project.id`）。
  - 还原成功响应（`200 OK`）：
    ```json
    {
      "restored": true,
      "audit_id": "<uuid>",
      "restored_from_audit_id": "<uuid>",
      "target_type": "environment",
      "target_id": "<uuid>",
      "warnings": [
        {
          "code": "environment_secrets_missing",
          "message": "非敏感变量与环境结构已还原，以下敏感变量密钥需重新填写：API_TOKEN",
          "message_en": "Non-secret variables and environment structure restored; please re-enter secret values for: API_TOKEN"
        }
      ]
    }
    ```

---

## 6. 边界条件、异常处理与错误文案

| 场景类别 | 具体边界用例 | 预期系统行为与双语提示规范（无 500 逃逸） |
| :--- | :--- | :--- |
| **不可还原动作/类型** | 还原 `*.create`、不支持的 `target_type`、历史无快照行、含 `__restore_blocked__` 或 `undone_action_id` | 返回 `400 Bad Request` 与明确双语提示，不写入任何变更 |
| **超大字段截断** | `snapshot_before` 含超过 256 KiB 的被截断字段 | 列表标记 `can_restore: false`；直接调用还原接口返回 `400 Bad Request`，列出被截断字段名，绝不写回残缺内容 |
| **唯一键冲突** | 还原 `api` 路由冲突、`example` 重名、`directory` 路径冲突、`environment` slug 冲突、`project` code/id 冲突 | 事务回滚并返回 `409 Conflict` 结构化双语错误 |
| **依赖缺失与成环** | `api`/`directory` 原父目录已被删；`directory` 还原导致循环引用；`example` 所属 `api` 已被删 | 原父目录已删时自动降级置 `NULL` 并返回双语 `warning`；目录成环返回 `422 Unprocessable Entity`（`server.directory_cycle`）；所属 API 不存在返回 `404 Not Found` |
| **权限与跨项目越权** | `ProjectToken`、`Viewer`/`Member` 发起还原；非 `super_admin` 还原 `project.delete`；用项目 B 路径还原项目 A 的审计 ID | 分别返回 `403 Forbidden` 与 `404 Not Found`（防跨项目 IDOR 探测） |
| **非法时间筛选** | `since` / `until` 非 RFC3339 格式 | 返回 `400 Bad Request` 双语提示 |

---

## 7. 安全、权限与性能约束

- **Secret 零泄露**：
  - `environment` 快照通过 `EnvironmentDto` 安全构建，永不序列化 `secrets_ciphertext` 或密钥明文；
  - 所有快照写入前及读取前均经过 `crypto::scrub_json_secrets` 双重兜底脱敏；
  - 集成测试硬断言数据库 `simmock_audit_logs` 原始行与 HTTP 响应均不含真实密钥字面量与 `smenc:` 前缀。
- **权限与 RBAC 矩阵（`simmock-server`）**：
  - 还原接口仅允许 JWT 用户登录态（`AuthPrincipal::User`），明确拒绝 `ProjectToken`（403）；
  - `project.delete` 还原：仅 `super_admin`；
  - `api` / `example` / `directory` / `environment` / `project.update` / `*.restore` 还原：需目标项目 `Admin+`（含 `Owner` 与 `super_admin`）；`Viewer` 与 `Member` 返回 403；
  - 项目级路由强制校验审计记录归属目标项目，不匹配一律 404。
- **并发与性能护栏**：
  - 还原事务严格遵守各资源既定加锁顺序（如 `simmock_directories FOR SHARE` → `simmock_apis FOR UPDATE`、`acquire_directory_tree_lock`、`lock_api_in_project`、`simmock_projects FOR UPDATE`），杜绝死锁；
  - 单字段 256 KiB 截断守卫防止大响应体撑爆审计表。

---

## 8. 验收标准与测试矩阵（Acceptance Criteria & Test Matrix）

- **风险定档**：`T2`（涉及 PostgreSQL Schema 变更、Secret 零泄露安全面、RBAC 权限校验与并发事务）。
- **Golden Tests 增量用例**：不涉及 `simmock-core`，无新增 Golden 用例。
- **端到端验收清单**：
  - [ ] `tests/schema_parity.rs` 在临时 PostgreSQL 库验证 `0004_audit_log_snapshots.sql` 与 `simmock_schema.sql` 逐列完全一致
  - [ ] `tests/audit_restore_e2e.rs` 覆盖 5 类资源（`api`/`example`/`directory`/`environment`/`project`）的快照记录、update/delete 还原、二次还原、环境变量 Secret 零泄露与密文保留/警告、256 KiB 截断拦截、唯一键冲突 409、成环 422、RBAC 403 与跨项目 IDOR 404、泛动词/精确动作/时间筛选
  - [ ] 前端 `scripts/audit-restore.test.mts` 注册进 `package.json` 且全量 `vue-tsc --noEmit` + `npm test` + `npm run build` 全绿
  - [ ] `docs/user-manual.md` 与 `docs/user-manual.en.md` §18 同步更新
  - [ ] T2 独立对抗审计（challenger）P0/P1 清零

---

## 9. 依赖、风险与拓扑交付计划

- **拓扑交付顺序**：单仓交付 `simmock-server`：PRD → DB 迁移与 DDL 同步 → 后端审计基础设施与 5 类资源快照写入 → 后端查询增强与还原引擎 → 前端适配与双视图联调 → 用户手册同步 → T2 验证与对抗审计。
- **已知风险与缓解措施**：
  - *风险*：`simmock_schema.sql` 列顺序与 `ALTER TABLE` 不一致导致 `schema_parity` 失败 → *缓解*：新列严格追加在 `simmock_audit_logs` 末尾（`created_at` 之后）并实跑 `schema_parity`。
  - *风险*：前端静态守卫（`locales-parity`、`no-hardcoded-cjk`、`i18n-key-usage`、`guards-registered`）报错 → *缓解*：中英文 i18n 严格 1:1 对称，所有新增测试注册进 `package.json`，全量跑 `npm test`。
- **待决问题（Open Questions）**：无。
