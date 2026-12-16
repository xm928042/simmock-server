# SimMock Server 缺陷修复复核（2026-12-15）

- **复核对象**：`simmock-server/backend`（工作区未提交修复）+ `simmock-core`（`74060a7`，已推送 `origin/main`）
- **对比基线**：`docs/audit/2026-12-14-server-defect-review.md`
- **复核方式**：只读静态核验 + 真实 PostgreSQL 16 实测，未修改任何项目代码

## 验证基线（本轮实测）

| 检查项 | 命令 | 结果 |
|---|---|---|
| 静态检查 | `cargo clippy --all-targets -- -D warnings` | 通过（0 warning） |
| 全量测试 | `DATABASE_URL=...:15432 cargo test` | **58 passed / 0 failed**（修复前 52） |
| 干净目录锁定构建 | 无 `.cargo` patch 的 tmp 副本 `cargo check --all-targets --locked --offline` | **EXIT=0**（修复前 EXIT=101） |
| simmock-core 锁定版本 | `Cargo.toml` 5 项均指向 `74060a7`，`origin/main == 74060a7` | 通过 |
| `Cargo.lock` | 5 个 simmock-* 的 `source = git+...rev=74060a7` 均存在，无 `[[patch.unused]]` | 通过 |
| 迁移 | `0005_defect_remediation.sql` 已写入 `simmock_schema.sql`，schema_parity 测试通过 | 通过 |

说明：工作区 `.cargo/config.toml` 的 `[patch]` 已注释，lock 不再被本地路径覆盖。

---

# P0 复核结果

| 编号 | 结论 | 核验要点 |
|---|---|---|
| P0-1 lock 被 patch 污染 | **已修复** | 5 个 git source 恢复；干净目录 `--locked` 构建 EXIT=0 |
| P0-2 依赖未发布 core API | **已修复** | `Cargo.toml` 升至 `74060a7`（已推送）；9 个符号在该 rev 全部存在；干净构建通过 |
| P0-3 `[REDACTED]` 写回 | **已修复** | 新增 `snapshot_before_raw/after_raw`（AES-256-GCM 加密，AAD 绑定 project/target）；还原优先解密 raw；无 raw 且含 `[REDACTED]` 时 `can_restore=false` 且 400 拒绝；全部快照写入点均调用 `with_snapshot_encryption`（脚本扫描 0 漏网）；`audit_restore_e2e.rs:1436-1605` 新增回归 |
| P0-4 预设数据源可写 | **已修复** | `ensure_caller_can_bind_datasource(..., is_write)` 在 create/patch 拒绝 `is_write=true`；`run_bank_operation_core` 执行前再次拒绝；错误码 `server.preset_datasource_readonly`；`data_bank_e2e.rs:589/661` 回归 |
| P0-5 缺 `base_hashes` 跳过 CAS | **已修复** | 冲突检测移出 `if let Some`：缺失时用空基线做三方比较，任何 `pull_count>0`/`conflict_count>0` 返回 409；`sync_and_environments_e2e.rs:1154` 断言 409 `server.sync_conflict` |
| P0-6 pull 撕裂读 | **已修复** | `SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY` 事务内读 envelope |
| P0-7 `entity_key` 溢出 | **已修复** | 0005 迁移 `ALTER COLUMN entity_key TYPE TEXT`；`simmock_schema.sql` 同步为 `TEXT`；schema_parity 通过 |
| P0-8 代理自环无跳数上限 | **已修复** | `MAX_PROXY_HOPS=5` 超限 502 `server.proxy_hop_limit_exceeded`；`.with_local_mock_port(state.listen_port())`；core `ServerStrictPolicy` 使用 `ctx.local_mock_port` 判 `self_loop`；`mock_gateway_e2e.rs:1667` 回归 |

# P1 复核结果

| 编号 | 结论 | 核验要点 |
|---|---|---|
| P1-1 容器重建丢 AI 图片 | **已修复** | compose 增加 `simmock_storage_data:/app/.simmock-storage` 与 `SIMMOCK_STORAGE_DIR` |
| P1-2 只读门禁不拦函数 | **已修复** | core `sql_connector` 走 `START TRANSACTION READ ONLY`；`bank_guard` 新增函数黑名单（`pg_terminate_backend`/`pg_sleep`/`lo_import`/`LOAD_FILE`/`set_config`/`information_schema` 等），core 单测覆盖 |
| P1-3 preview 可写 HTTP 无审计 | **已修复** | `preview` 仅允许 GET/HEAD，其余 403；结尾补 `record_audit_log` |
| P1-4 审计列表返回全量快照 | **已修复** | 默认 `include_snapshots=false`（`parse_include_snapshots`），列表改摘要查询，快照需显式 `?include_snapshots=true` |
| P1-5 keyword 全表 TOAST 扫描 | **已修复** | keyword 过滤不再 `snapshot_*::text ILIKE`，只搜 `target_id`/`actor_label`/`detail` |
| P1-6 `api.delete` 快照整体截断 | **已修复** | `truncate_object_fields(map, recurse_examples=true)` 下沉到 `examples[]` 元素级 |
| P1-7 cancel 锁死 scope | **已修复** | `cancel` 对 `awaiting_reconcile` 返回 409；`reconcile` 要求任务状态为 `awaiting_reconcile` 且 `FOR UPDATE` 锁任务行 |
| P1-8 AI 图片内存放大 | **已修复** | 历史图片改元数据 `LIMIT` + 4 MiB 总字节预算；provider 设 `max_response_bytes`（4 MiB / 1 MiB probe） |
| P1-9 DNS rebinding TOCTOU | **已修复** | core 新增 `resolve_and_check_url` 返回已校验地址，连接阶段直接使用 `checked_addrs`，不再二次解析 |
| P1-10 登录限流伪造 IP 绕过 | **已修复** | 新增 `trusted_proxies`（`SIMMOCK_TRUSTED_PROXIES`）；`extract_client_ip` 仅当 peer 属可信代理才读 `Forwarded`/XFF（从右向左取首个非可信 IP） |
| P1-11 配额绕过/孤儿对象 | **已修复** | `put_asset_blob` 必须有 pending asset 行（否则 409）；配额按 `size_bytes` 差值计算；新增 `cleanup_orphan_local_objects` 定时 GC（1h 阈值） |
| P1-12 Admin 可禁用项目 | **已修复** | `is_public`/`is_disabled` 变更要求 `Owner+`（`projects.rs:704-710`）；`auth_rbac_e2e.rs:1559` 回归 |
| P1-13 成员邮箱泄露 | **已修复** | 非 Admin+ 只见本人邮箱，其余置 `null`；`auth_rbac_e2e.rs:1594` 回归 |
| P1-14 模板 HTTP 线程耗尽 | **已修复** | 改为共享 multi-thread runtime（`shared_blocking_http_runtime`，2 worker）；`timeout_ms` 钳到渲染预算与 `MAX_TEMPLATE_HTTP_TIMEOUT_MS`；`/api/template/*` 按用户限流 120/10s |
| P1-15 S3 >16MiB 下载失败 | **已修复** | `s3_get_object` 设 `max_response_bytes = MAX_BLOB_BODY_BYTES`，超限返回 413 |
| P1-16 物理删除 TOCTOU | **部分修复** | `store_object_tracked` 与 `delete_unreferenced_storage_object_in_tx` 在同一把 `pg_advisory_xact_lock` 下串行；但 `delete_physical_object_best_effort` 仍在提交后、锁外做 `EXISTS` 复查再 `remove_file`，复查到删文件之间仍有窗口（见「遗留」） |
| P1-17 先写物理对象后提交 | **部分修复** | `store_object_tracked` 失败补偿已接入 `assets.rs`（create/upload 路径）；但 `auth.rs`（头像）、`ai_assistant.rs`（AI 图片）、`assets.rs` 的 `put_asset_blob` 仍调用丢弃 locator 的 `store_object`，后续语句失败会留下孤儿；本地 orphan GC 只扫 `local`，S3 孤儿无回收 |
| P1-18 CAS 与 REST 非原子 | **已修复** | 全路由统一 `lock_project_for_update`（29 处调用，覆盖 apis/bank/examples/assets/directories/ai_workflows/port） |
| P1-19 同步绕过配额 | **已修复** | `sync.rs:2941-2956` 校验 `total_asset_bytes <= quota_bytes` |
| P1-20 环境密钥静默销毁 | **已修复** | 未带 `confirm_secret_drop` 返回 `SecretDropConfirmationRequired`；`sync_and_environments_e2e.rs:1874-1904` 回归 |
| P1-21 `asset_refs` 被伪造为空 | **已修复** | `snapshot_asset_refs` 取自已存在示例行，不再恒 `json!([])` |
| P1-22 协议无墓碑 | **已修复（缓解）** | P0-5 修复后空基线必冲突，删除通过 `base_hashes` 三方比较可区分；core 新增 `distinguishes_remote_addition_from_local_deletion_with_base_hashes` 测试 |
| P1-23 代理转发凭据/跟随重定向 | **已修复** | `is_sensitive_forwarding_header` 增加 `authorization`/`proxy-authorization`/`cookie`/`x-mock-token`；`proxy_req.follow_redirects = false` |
| P1-24 网关写步骤门永不通 | **已修复** | `is_write: op.is_write`（`mod.rs:1359`） |

# P2 抽查结果

| 编号 | 结论 | 核验要点 |
|---|---|---|
| P2-1 `.env.example` | 已修复 | 补充注释版 `DATABASE_URL` 与 `SIMMOCK_TRUSTED_PROXIES` |
| P2-2 遗留 `.env`/`db_url` | 已清理 | 两文件已删除 |
| P2-3 英文手册无消费者 | 已修复 | `manual()` 支持 `?lang=`/`Accept-Language`，有 `user-manual.en.md` 候选路径 |
| P2-4 AGENTS 端口表 | 已修复 | 已改为 8000 表述 |
| P2-5 全局还原 IDOR | 已修复 | `restore_global_audit_log` 要求 `require_super_admin` |
| P2-6 重复还原不幂等 | 已修复 | 各 `restore_*_in_tx` 返回 `noop=true`，响应带 `"noop"` 字段且不写版本/审计 |
| P2-7 缺字段静默降级 | 已修复 | `snap_req_str` / `snap_req_uuid` 等强校验，缺字段 400 |
| P2-8 审计无保留策略 | 已修复 | `audit_log_retention_days`（默认 90）+ 批量清理 + 定时任务 |
| P2-9 scenario 密钥剥离顺序 | 已修复 | `normalize_incoming_envelope` 在 `validate_project_secrets` 之前 |
| P2-10 多 default 示例 | 已修复 | 0005 迁移去重并建 `uq_simmock_api_examples_default_per_api` 部分唯一索引 |
| P2-11 删除资源泄漏对象 | 已修复 | comments/sync 删除路径接入 `delete_unreferenced_storage_object_in_tx` |
| P2-12 密钥设置降级明文 | 已修复 | `is_secret=true → false` 且未传新值时 400 |
| P2-13 `asset_batch_files` 死设置 | **未修复** | 仍只在 `assets.rs` 响应里出现，无批量上传路由 |
| P2-14 出站名单解析失败放行 | 已修复 | 写入时严格校验（`validate_registered_str_setting`）；运行时逐条容错并 `tracing::warn` |
| P2-15 `revision_no` 只写不读 | **未修复** | 仍只写不读；新增的 `expected_revision` CAS 是另一套逻辑 |
| P2-16 导入 overwrite 无审计 | 已修复 | 写 `with_snapshot_before` + `with_snapshot_encryption` + `record_audit_log` |
| P2-17 导入无规模上限 | 已修复 | 新增 `MAX_OPENAPI_SPEC_BYTES=2MiB`、目录/接口/示例数量上限常量 |
| P2-18 `clear_logs` 无界 DELETE | 已修复 | 改为批量循环删除（`LIMIT $2`） |
| P2-19 级联删除审计 | 已修复 | `directory.delete` 审计含 `cascade_directory_ids`/`affected_api_ids` 等 |
| P2-20 项目存在性 oracle | 已修复 | 非公开且无权限返回 404 `项目不存在` |
| P2-21 模板预算超时粒度 | 已修复 | 预算 `deadline` 传入 ctx，函数调用层检查 `check_deadline` |
| P2-22 评论图片无配额 | 已修复 | `MAX_COMMENT_IMAGES_PER_COMMENT = 8` |
| P2-23 工作流 undo 静默删数据 | 已修复 | undo 前校验「已修改/冲突即拒绝」；delete 类 undo 处理唯一冲突 |
| P2-24 confirm-token 明文无清理 | 已修复 | uses 表改存 `token_digest`（`actions.rs:1022`）；签发时顺带删除过期 bindings 与 1 天前 uses |
| P2-25 `create_api` 未校验目录归属 | 已修复 | `SELECT id FROM simmock_directories WHERE id=$1 AND project_id=$2` |
| P2-26 审批摘要绑未解析 `$ref` | 已修复 | 执行前按 `resolved_input` 重算并 `verify_approval_digest_match` |
| P2-27 上游响应无上限/无超时 | 已修复 | provider `max_response_bytes` 4 MiB；probe 1 MiB |
| P2-28 reconcile 不锁任务行 | 已修复 | `SELECT status ... FOR UPDATE` |
| P2-29 模板响应头未剥离 | 已修复 | `should_strip_gateway_response_header` 剥离 `content-length`/`transfer-encoding`/`connection`/`upgrade`（101 例外） |
| P2-30 代理 16MiB 全量缓冲 | 已修复 | `MAX_PROXY_RESPONSE_BYTES = 2MiB`，超限加 `x-mock-truncated: 1` |
| P2-31 每请求全量重载项目 | 已修复 | `gateway_cache` 缓存 + `invalidate_gateway_cache` 失效 |

# 遗留项（未修复 / 部分修复）

1. **P1-16 物理删除 TOCTOU（部分）**：advisory 锁是 xact 级，提交后释放；`delete_physical_object_best_effort` 提交后 `EXISTS` 复查与 `remove_file`/`s3_delete_object` 之间仍有窗口。建议：物理删除纳入同一事务，或引入待删 outbox 表按 `(source,key)` 加锁延后删除。
2. **P1-17 孤儿对象补偿不完整（部分）**：`auth.rs:610`、`ai_assistant.rs:746`、`assets.rs:1101` 仍走 `store_object`（丢弃 external locator），事务后续失败会留孤儿；`cleanup_orphan_local_objects` 只扫 `local`，S3 无 GC。建议：这三处改用 `store_object_tracked` 并接 `compensate_external_write`。
3. **P2-13 `asset_batch_files`**：仍是只读响应字段，未接批量上传路由。
4. **P2-15 `revision_no`**：仍只写不读。

---

# 回归风险提示

- 新增的 `include_snapshots` 默认 false：列表只返回 `has_snapshots` 摘要。前端 `AuditLogsView.vue:554-570` 已在展开时按需调详情接口（`getGlobalAuditLogDetail`）补快照，已适配；其他直接消费列表快照的调用方需显式带 `?include_snapshots=true`。
- `put_asset_blob` 现在要求先有 pending asset 行（否则 409），旧客户端「直接 PUT blob 再建资产」的流程不再被接受。
- `extract_client_ip` 需要 `peer_addr` 才返回 IP；`peer_addr=None` 时返回 `None`，限流 key 落到 `"unknown"`。
- `trusted_proxies` 默认为空：反向代理部署必须配置 `SIMMOCK_TRUSTED_PROXIES`，否则审计/限流拿到的都是代理 IP。
