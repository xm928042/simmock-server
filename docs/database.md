# SimMock 数据库文档

[English](database.en.md) | 简体中文

本文档说明 `simmock-server` 的 **PostgreSQL 16+** 数据库架构、SQLx 迁移（`0001`..`0007`）、全量 **50 张**表清单、关键触发器与月度分区维护约定。

---

## 1. 数据库环境要求

- **唯一存储方言**：**PostgreSQL 16+**（应用自身存储与测试基线仅支持 PostgreSQL；MySQL / SQLite / Redis 仅作为「数据银行」的外部被测数据源连接器）。
- **核心扩展与特性**：
  - 使用 `JSONB`、`GIN`、`pg_trgm` 检索索引、部分唯一索引与外键/检查约束保障多租户与跨表一致性；
  - `simmock_request_logs` 采用原生声明式按月范围分区（`PARTITION BY RANGE (created_at)`）。
- **时区规范**：全部时间戳字段使用 `TIMESTAMPTZ`，统一按 UTC 写入与比较。
- **表前缀与真源一致性**：全部 **50 张**业务与分区表统一以 `simmock_` 开头。仓库根目录 [simmock_schema.sql](../simmock_schema.sql) 为全量 DDL 快照真源，与 `backend/migrations/` 一一对应。

---

## 2. Schema 管理与 SQLx 迁移（`0001`..`0007`）

服务端启动时通过 `sqlx::migrate!` 自动在事务内按顺序应用增量迁移：

| 迁移文件 | 说明 |
|---|---|
| `0001_initial_schema.sql` | PostgreSQL 16 规范化基线 schema（用户、项目、接口/模板/版本、日志分区、数据银行、存储、AI 与工作流表） |
| `0002_comments.sql` | 协作评论与评论附件图片表（`simmock_comments`、`simmock_comment_images`） |
| `0003_drop_scenarios_and_load.sql` | 移除旧版场景与压测遗留表，收敛服务端职责边界 |
| `0004_audit_log_snapshots.sql` | 为审计日志补充操作前后快照字段以支持审计恢复 |
| `0005_defect_remediation.sql` | 基线缺陷修复与约束校准 |
| `0006_user_tokens_bank_sets_and_personal_space.sql` | 新增 `smu_` 用户令牌、`simmock_desktop_auth_codes`、命名变量集 `simmock_bank_variable_sets`、个人空间表与同步修订表 |
| `0007_personal_sync_and_bank_set_remediation.sql` | 移除旧项目级 `operation.key` 唯一约束（改为集合内唯一）、补齐变量 `(set_id, key)` 唯一约束、强化触发器 `simmock_enforce_bank_set_project_match` 校验 `personal_datasource_id` 归属，并为 `simmock_personal_sync_revisions` 增加 `deleted_at` 墓碑与单调 `seq` |

> **升级提示**：禁止对存量生产库直接重跑 [simmock_schema.sql](../simmock_schema.sql)。升级前务必执行 `pg_dump` 全量备份；若从 `0005` 升级至 `0006+` 遇到 `http_call` 历史脏数据报错，请先按 [用户手册 §7.9](user-manual.md#79-变量与数据银行data-bank) 中的 SQL 排查并清理。

---

## 3. 50 张表清单（与 `simmock_schema.sql` 实测一致）

### 3.1 用户、桌面令牌、权限与系统设置（6 张）

| 表名 | 说明 |
|---|---|
| `simmock_users` | 平台用户（`Argon2id` 密码哈希、`token_version` 会话吊销、`locale`、`default_ai_config_id` 与头像指针） |
| `simmock_user_tokens` | `smu_` 个人桌面端访问令牌（仅存 SHA-256 哈希、有效期、吊销时间；不继承平台超管特权） |
| `simmock_desktop_auth_codes` | MengDeck 桌面端 PKCE 授权码一次性交换表（含 `code_challenge`、回调校验与过期时间） |
| `simmock_user_ai_permissions` | 用户级 AI 操作权限开关（默认全关） |
| `simmock_system_settings` | 全局系统设置键值表（存储后端、出站 SSRF 策略、AI 清理参数等） |
| `simmock_audit_logs` | 平台操作审计日志（含操作前后快照、脱敏详情、`request_id` 与 `ai_step_id` 归因） |

### 3.2 项目、环境、接口、同步与模板版本（9 张）

| 表名 | 说明 |
|---|---|
| `simmock_projects` | Mock 项目（编码全局唯一、全局响应头、CORS 白名单、Faker 语种、透传与录制配置） |
| `simmock_project_members` | 项目成员与 4 级 RBAC 角色（`viewer < member < admin < owner`） |
| `simmock_project_tokens` | `smp_` 项目级令牌（仅存 SHA-256 哈希、`read`/`write` 权限范围） |
| `simmock_environments` | 双轨环境配置（`local`/`server` 作用域、默认环境、`AES-256-GCM` 加密密文槽位） |
| `simmock_directories` | 层级接口目录树 |
| `simmock_apis` | Mock 接口定义（五协议、方法、路径、匹配模式、优先级、标准化 `pre_steps`/`post_steps`） |
| `simmock_api_examples` | 响应模板 / Stub（多维匹配条件、响应正文/SSE/WS/gRPC 规范、乐观锁版本） |
| `simmock_example_versions` | 响应模板历史版本快照（支持 diff 与回滚） |
| `simmock_sync_revisions` | 项目级双轨三路同步修订表 |

### 3.3 个人空间与增量同步（4 张）

| 表名 | 说明 |
|---|---|
| `simmock_personal_requests` | 个人空间调试请求资产（按 `owner_user_id` 严格隔离） |
| `simmock_personal_environments` | 个人空间环境（仅 `scope='server'` 参与云端同步，`local` 绝不上云） |
| `simmock_personal_data_sources` | 个人空间数据源（密码密文存储，归属与个人变量集触发器联动校验） |
| `simmock_personal_sync_revisions` | 个人空间增量同步修订表（`entity_kind` CHECK 约束、`deleted_at` 墓碑与按用户单调 `seq`） |

### 3.4 调用日志与分区（2 张）

| 表名 | 说明 |
|---|---|
| `simmock_request_logs` | Mock 调用日志父表（`PARTITION BY RANGE (created_at)` 按月声明式分区） |
| `simmock_request_logs_default` | `simmock_request_logs` 默认兜底分区 |

### 3.5 数据银行与资源库（8 张）

| 表名 | 说明 |
|---|---|
| `simmock_datasource_presets` | 全局系统数据源预设（管理员维护、加密托管凭据） |
| `simmock_datasource_preset_grants` | 系统预设对项目的授权关系 |
| `simmock_data_sources` | 项目数据源（自建或预设物化只读占位 `<server-managed>`） |
| `simmock_datasource_user_grants` | 系统预设对项目内普通成员的三元个人授权 |
| `simmock_bank_variable_sets` | 命名变量集（内置 `global` 不可删/不可改 slug；支持项目集与个人集） |
| `simmock_bank_variables` | 数据银行变量（`(set_id, key)` 与集合内名称唯一、`is_secret` 密文存储） |
| `simmock_bank_operations` | 数据银行操作资产（`db_query` / `redis_cmd` / `http_call`，`(set_id, key)` 唯一） |
| `simmock_assets` | 项目静态资源库（内容寻址去重、关联 `simmock_storage_objects`） |

### 3.6 统一对象存储与协作评论（4 张）

| 表名 | 说明 |
|---|---|
| `simmock_storage_objects` | 统一对象存储元数据与数据库字节后端（支持 `db`/`local`/`s3`） |
| `simmock_ai_images` | AI 对话与工作流图片引用表（带 `expires_at` TTL） |
| `simmock_comments` | 协作评论（挂载至项目、接口或响应模板） |
| `simmock_comment_images` | 评论附件图片关联表 |

### 3.7 AI 配置、会话、确认票据与工作流（17 张）

| 表名 | 说明 |
|---|---|
| `simmock_ai_configs` | AI 模型配置（`scope=system` 与 `scope=personal`，密文 Key 与能力探测元数据） |
| `simmock_ai_config_user_prefs` | 用户对系统级 AI 配置的个人启停偏好 |
| `simmock_ai_config_user_grants` | 系统级 AI 配置对用户的个人授权表 |
| `simmock_ai_conversations` | AI 助手会话（项目会话与全局会话） |
| `simmock_ai_messages` | AI 会话消息与页面上下文快照 |
| `simmock_ai_capability_grants` | AI 会话内高风险能力动态授权记录 |
| `simmock_ai_actions` | AI 单步代办动作生命周期审计与撤销快照 |
| `simmock_ai_usage` | AI Token 消耗与成本记账流水 |
| `simmock_confirm_token_bindings` | 一次性确认票据绑定表（AI 写动作与数据银行写操作两跳确认共用） |
| `simmock_confirm_token_uses` | 确认票据消费防重放账本 |
| `simmock_ai_workflow_tasks` | AI 工作流持久化任务主表 |
| `simmock_ai_workflow_steps` | AI 工作流执行步骤表（含幂等键与租约 fencing） |
| `simmock_ai_workflow_plan_history` | AI 工作流计划变更历史 |
| `simmock_ai_workflow_approval_records` | AI 工作流关键动作 4-Digest 审批记录 |
| `simmock_ai_workflow_effect_scopes` | AI 工作流副作用作用域锁与 `scope_epoch` |
| `simmock_ai_workflow_effects` | AI 工作流副作用账本与超时对账 |
| `simmock_ai_workflow_effect_generations` | AI 工作流副作用代际切换令牌记录 |

---

## 4. 关键数据库函数与触发器

### 4.1 触发器函数 `simmock_enforce_bank_set_project_match()`

绑定于 `simmock_bank_variables`（`trg_simmock_bank_variables_set_project_match`）与 `simmock_bank_operations`（`trg_simmock_bank_operations_set_project_match`）：

- 强制校验变量/操作行的 `project_id` 与所属 `simmock_bank_variable_sets.project_id` 完全一致（防止跨项目挂接或项目集与个人集混挂）；
- 当集合属于个人空间（`project_id IS NULL`）且操作绑定了 `personal_datasource_id` 时，强制校验该个人数据源的 `owner_user_id` 等于变量集的 `owner_user_id`。

### 4.2 分区维护函数 `simmock_ensure_monthly_partition(...)`

`simmock_request_logs` 使用声明式 `PARTITION BY RANGE (created_at)`。应用启动及定期任务通过 PostgreSQL 内置函数 `simmock_ensure_monthly_partition` 幂等创建未来月度分区，避免数据落入 `simmock_request_logs_default`。

---

## 5. 备份与恢复

```bash
# 全量逻辑备份（升级或维护前必做）
pg_dump "$SIMMOCK_DATABASE_URL" --format=custom --no-owner -f "simmock-backup-$(date +%F-%H%M).dump"

# 恢复至空库
pg_restore --clean --if-exists --no-owner -d "$SIMMOCK_DATABASE_URL" simmock-backup-YYYY-MM-DD-HHMM.dump
```
