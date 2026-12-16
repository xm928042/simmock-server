# SimMock Server 缺陷审查报告

- **审查日期**：2026-12-14
- **审查对象**：`simmock-server/backend`（Rust，hyper 1 + sqlx 0.8 + PostgreSQL 16），约 3.9 万行服务端代码
- **基线提交**：`4fca5af4` + 工作区 228 个未提交改动（含新增 `comments`/`port`/`search`/`template`/`settings_registry`/`storage` 等模块）
- **审查方式**：只读静态审查 + 真实 PostgreSQL 16 实测。**未修改任何项目代码**
- **审查性质**：本报告只描述问题、分析与复现方法，不含修复补丁

## 验证基线

| 检查项 | 命令 | 结果 |
|---|---|---|
| 静态检查 | `cargo clippy --all-targets` | 通过，0 warning |
| 全量测试 | `DATABASE_URL=...:15432 cargo test` | **50 passed / 0 failed**，退出码 0 |
| 干净环境锁定构建 | 干净目录 `cargo check --locked` | **失败**（见 P0-1） |

结论：现有测试全部通过，所以下列问题均为**测试未覆盖的缺口**，不是回归。

---

## 严重程度定义

| 级别 | 含义 |
|---|---|
| **P0** | 阻断发布或静默损坏数据，必须修复 |
| **P1** | 数据丢失、越权、资源耗尽，发布前应修复 |
| **P2** | 行为与设计不符、局部风险，需修复或写明 defer 理由 |
| **P3** | 记档，攒批清理 |

每条问题标注证据强度：
- **实测** = 在真实环境跑过命令复现
- **核验** = 逐行读过代码，触发路径可完整说清
- **静态** = 子代理静态审查结论，尚未独立核验

---

# P0 — 阻断级

## P0-1 `Cargo.lock` 被本地 patch 污染，Docker 与 CI 必然构建失败

**证据强度：实测**

### 问题

`backend/Cargo.lock` 中 5 个 `simmock-*` 依赖的 `source` 字段全部丢失，文件末尾多出一条 `[[patch.unused]] simmock-cli`：

```diff
 [[package]]
 name = "simmock-faker"
 version = "0.1.0"
-source = "git+https://github.com/xm928042/simmock-core.git?rev=3c8cbff...#3c8cbff..."
 dependencies = [ ... ]
```

### 根因

工作区根目录 `/Users/zhouxiongwang/Documents/SimMock-Workspace/.cargo/config.toml` 有 `[patch."https://github.com/xm928042/simmock-core.git"]`，把 6 个 crate 指向 `simmock-core/crates/*` 的本地路径。在该目录下执行任何 cargo 命令，lock 文件都会被重写为"本地路径依赖"，并记录 `simmock-cli` 为未使用的 patch。

`backend/Cargo.toml` 本身声明的是 git rev 依赖，两者不一致。

### 影响

- `Dockerfile:23` — `cargo build --release --locked`
- `.github/workflows/ci.yml` — `cargo check --all-targets --locked`、`cargo clippy --all-targets --locked`、`cargo test --locked`

三处全部使用 `--locked`，提交这份 lock 后镜像打不出来、CI 全红。

### 复现

```bash
rm -rf /tmp/t && mkdir -p /tmp/t && cd simmock-server
git archive HEAD backend | tar -x -C /tmp/t
cp simmock_schema.sql /tmp/t/
cp backend/Cargo.lock /tmp/t/backend/          # 用工作区的 lock
cd /tmp/t/backend && cargo check --locked --offline --bin simmock-server
```

实测输出：

```
error: cannot update the lock file /tmp/t/backend/Cargo.lock
       because --locked was passed to prevent this
EXIT=101
```

对照组：`git show HEAD:backend/Cargo.lock`（已提交版本）在同一干净环境下 `--locked` 阶段通过。

### 修复方向

在不含 `.cargo/config.toml` 的目录重新生成 lock 并提交。`AGENTS.md` 已写明"提交前务必临时注释 `[patch]` 验证"，该规则未被执行。

---

## P0-2 服务端依赖 simmock-core 未发布的 API

**证据强度：实测**

### 问题

工作区代码引用了 9 个 `simmock-core` 符号，其中 8 个在 `Cargo.toml` 锁定的 `rev=3c8cbff` 中**不存在**：

| 符号 | 锁定 rev 3c8cbff | core HEAD d743119 | core 工作区（含未提交） |
|---|---|---|---|
| `TemplateRequestContext` | 无 | 无 | **有** |
| `parse_urlencoded_form` | 无 | 无 | **有** |
| `is_form_urlencoded_headers` | 无 | 无 | **有** |
| `parse_outbound_rules` / `ServerOutboundRules` | 无 | 有 | 有 |
| `with_proxy_url` | 无 | 有 | 有 |
| `update_sqlite_root` | 无 | 有 | 有 |
| `with_rules` | 无 | 有 | 有 |
| `build_template_context` | 有（未从 lib.rs 导出） | 有 | 有 |

### 根因

代码是贴着 `simmock-core` 的**未提交工作区**写的（core 有 8 个文件、+492/-98 行未提交），而 `Cargo.toml` 锁的还是 `3c8cbff`。`simmock-core` 的 `origin/main` 已推进到 `d743119`（含 6 个符号），剩余 3 个（`TemplateRequestContext`、`parse_urlencoded_form`、`is_form_urlencoded_headers`）只存在于未提交的工作区。

### 复现

```bash
# 干净目录 + 锁定依赖
cd /tmp/t/backend && cargo build --locked --offline --bin simmock-server
```

实测输出：

```
error[E0432]: unresolved imports `simmock_template::build_template_context`,
  `simmock_template::is_form_urlencoded_headers`,
  `simmock_template::parse_urlencoded_form`, `simmock_template::TemplateRequestContext`
error[E0432]: unresolved imports `simmock_template::parse_outbound_rules`,
  `simmock_template::ServerOutboundRules`
error[E0599]: no method named `with_proxy_url` found for struct `RunnerHttpClient`
error[E0599]: no method named `update_sqlite_root` found for `&BankConnectorManager`
error[E0599]: no method named `with_rules` found for struct `ServerStrictPolicy`
error: could not compile `simmock-server` (lib) due to 7 previous errors
```

### 影响

即使修好 P0-1，干净环境仍然编不过。必须先把 core 的改动提交并推送，再把 `Cargo.toml` 的 rev 更新到包含这些符号的提交。

---

## P0-3 审计还原把 `[REDACTED]` 占位符写回业务字段（静默数据损坏）

**证据强度：实测**

### 问题

审计快照入库前会做敏感字段脱敏，而还原功能读的正是这份**已脱敏**的快照，写回时不做任何占位符检测。

完整链路：

1. `src/audit.rs:322-323` — `snapshot_before` / `snapshot_after` 入库前都经过 `prepare_audit_snapshot`
2. `src/audit.rs:189` — `prepare_audit_snapshot` 第一步就是 `crypto::scrub_json_secrets(&value)`
3. `src/crypto.rs:1204-1212` — 键名命中 `is_sensitive_json_key`（含 `authorization`、`cookie`、`*token`、`*secret`、`api-key`）时，值被替换为字面量字符串 `"[REDACTED]"`
4. `src/routers/audit.rs:682` — 还原读取 `row.snapshot_before`（库内已脱敏的值）
5. `src/routers/audit.rs:1280`、`1434`、`1018` — `ex_snap.match_headers` 原样绑定写回
6. `src/routers/audit.rs:2062-2075` — `global_headers` / `upstream_proxy` 原样写回

`grep "REDACTED" src/routers/audit.rs src/audit.rs` 零命中——还原路径没有任何占位符检测。

### 实测证据

用临时测试直接调用 `prepare_audit_snapshot`（已删除该文件）：

```
输入: {"name":"vip-order","match_headers":{"Authorization":"Bearer real-token-abc"}}
输出: {"match_headers":{"Authorization":"[REDACTED]"},"name":"vip-order", ...}
```

还原前的校验函数 `validate_example_snapshot_fields`（`audit.rs:515-568`）只检查名称、状态码、`match_mode`、延迟等标量字段，**完全不校验** `match_headers` / `response_headers` 的内容。

### 触发场景

1. 创建一个示例，`match_headers` 设为 `{"Authorization": "Bearer xxx"}`（最常见的鉴权头匹配）
2. 把该示例的状态码改成 500（产生一条带 `snapshot_before` 的 `example.update` 审计）
3. 在审计日志页点「还原此变更」

结果：该示例的匹配规则变成 `{"Authorization": "[REDACTED]"}`，**永远匹配不到真实请求**。接口返回 200 OK，无任何警告。

项目级同理：`global_headers` 里的 `Authorization` / `Cookie` 被还原成 `[REDACTED]` 后，会由网关的 `merge_headers` 原样下发给客户端。

### 修复方向

还原路径必须读未脱敏数据（新增 `snapshot_before_raw` / `snapshot_after_raw` 列，或对已知白名单字段跳过脱敏），或检测到 `[REDACTED]` 即拒绝还原并返回 400。当前的 scrub 只能用于**读响应**，不能用于写回源。

### 测试缺口

`tests/audit_restore_e2e.rs` 全文无 `global_headers` / `response_headers` / `match_headers` / `Authorization` 任何用例。§4 的 Secret 零泄露断言只扫环境变量明文与 `smenc:` 前缀，不覆盖"脱敏占位符写回"这一反向缺陷。

---

## P0-4 系统预设数据源可被授权用户写入（DML/DDL 逃逸）

**证据强度：核验**

### 问题

`is_write` 完全由请求体控制，预设数据源的执行授权只校验"有没有授权"，不校验"能不能写"。

- `src/routers/bank.rs:2081` — `let is_write = body.is_write.unwrap_or(false);`，`create`/`patch` 仅需 `Member+`
- `src/routers/bank.rs:2514-2545` — `ensure_caller_can_bind_datasource` 对 `managed_by_server` / `preset_id` 的数据源只调用 `authorize_datasource_execution_conn`
- `src/bank.rs:433-520` — `authorize_datasource_execution` 只检查 grant 与用户角色，返回的 `AuthorizedDatasource` 结构（`bank.rs:415-418`）只有 `spec` 和 `preset_redactions`，**没有只读标记**
- `src/routers/bank.rs:2688` — `op_spec.is_write = input.is_write`，请求值原样传递

预设凭据是平台共享的生产库连接。

### 触发场景

1. 超管 grant 预设 P 给项目 X
2. 项目 Admin 给 Member U 添加 user-grant
3. U 调用 `POST /api/projects/X/bank-operations`：

```json
{
  "op_type": "db_query",
  "datasource_id": "<占位数据源 ID>",
  "sql_text": "DELETE FROM users",
  "is_write": true
}
```

4. U 调用 `POST /api/projects/X/bank-operations/{op_id}/execute`

`DELETE` / `DROP TABLE` / `COPY` 同样通过。

### 与 PRD 的冲突

PRD `2026-12-07-mock-gateway-and-data-bank.md:22` 声称"系统预设数据源对项目严格脱敏只读占位"，`:31` 声称有"防越权/防写/防 SSRF 护栏"。实际实现只有词法防写门禁，且该门禁由请求方自己开关。

### 测试缺口

`tests/data_bank_e2e.rs:1413-1450` 只验证了 `is_write=false` 时 `INSERT`/`DELETE`/`DROP` 被拦，没有覆盖 `is_write=true` + 预设数据源这个组合。

### 修复方向

预设数据源在服务端强制 `is_write=false`（在 `authorize_datasource_execution` 返回的 spec 上打只读标记，`run_bank_operation_core` 用它覆盖 `input.is_write`），或为预设单独建只读 DB 角色。

---

## P0-5 同步 push 缺 `base_hashes` 时 CAS 整体跳过，静默全量覆盖

**证据强度：核验**

### 问题

`src/routers/sync.rs:1485` 的冲突检测包在 `if let Some(ref client_base) = parsed.base_hashes` 里。客户端不传 `base_hashes` 时，整块冲突检测不执行。

更值得注意的是 `src/routers/sync.rs:1476-1481`：

```rust
// Check scope collisions even when client omits `base_hashes`.
let scope_check_plan = compute_project_sync_plan(...)?;
let _ = scope_check_plan;   // ← 算出来就丢弃
```

注释说"即使客户端省略 base_hashes 也要检查范围冲突"，但结果被 `let _ =` 丢弃——这是一个**未接线的守卫**。

### `base_hashes` 何时为空

- `src/routers/sync.rs:783-790` — 裸 `SimMockProjectEnvelope`（带 `format` 字段）推送时，直接返回 `base_hashes: None`
- `src/routers/sync.rs:807-835` — 请求体省略 `base_hashes` 和 `plan`，或两者为 `null`

### 触发场景

CLI 裸 envelope 推送 → 冲突检测被跳过 → `src/routers/sync.rs:1589/1799/2298/2414/2575/2750` 处的 `DELETE` 把清单外的 directory / environment / api / bank 变量 / bank 操作 / asset 全部删除。并发期间服务端新增的实体一并消失，且不返回 409。

### 测试把该行为固化成了"期望行为"

`tests/sync_and_environments_e2e.rs:1140-1165` 正是裸 envelope 推送，并断言 `StatusCode::OK`。

### 修复方向

缺 `base_hashes` 时必须先做 pull 语义校验，或对 `pull_count > 0` / `conflict_count > 0` 无条件返回 409。

---

## P0-6 同步 pull 跨 8 条独立语句的撕裂读

**证据强度：核验**

### 问题

`src/routers/sync.rs:763` 用 `ctx.state.pool.acquire()` 取连接，**不开事务**。`load_project_envelope_from_db`（`src/routers/sync.rs:372-720`）内的 8 条 `SELECT` 各自隐式提交。

### 触发场景

客户端 A 调用 `GET /sync/pull`，服务端同时处理客户端 B 的 push。8 条 SELECT 之间穿插 B 的写入 → 返回的 envelope 与 `base_hashes` 描述一个**从未存在过**的状态。A 据此推送，CAS 判定为 Unchanged，覆盖 B 的改动。

### 修复方向

在 `REPEATABLE READ` 事务内读取。

---

## P0-7 同步 `entity_key` 溢出 `VARCHAR(512)`，确定性 500

**证据强度：实测**

### 问题

| 环节 | 位置 | 值 |
|---|---|---|
| 接口路径上限 | `src/routers/apis.rs:192`、`src/routers/sync.rs:1020` | 512 字符 |
| 方法上限 | `src/routers/sync.rs:1011` | 16 字符 |
| key 格式 | `simmock-protocol/src/sync.rs:285-289` | `api:{协议}:{方法}:{路径}` |
| 协议名最长 | `protocol_wire_name` | `websocket`（9 字符） |
| 列宽 | `migrations/0001_initial_schema.sql:568` | `VARCHAR(512)` |

最坏情况：`4 + 9 + 1 + 16 + 1 + 512 = 543 > 512`。路径超过 **497** 字符时 key 即溢出。

目录 key `dir:{路径}`（`simmock-core/crates/simmock-protocol/src/sync.rs:238`）路径上限同样是 512（`src/routers/sync.rs:346`），`4 + 512 = 516 > 512`，路径超过 **508** 字符即溢出。

### 实测证据

```sql
CREATE TEMP TABLE t_vc (k VARCHAR(512) NOT NULL);
INSERT INTO t_vc (k) VALUES (repeat('x', 516));
-- ERROR:  value too long for type character varying(512)
```

SQLSTATE `22001`。

### 为什么是 500

`src/routers/sync.rs:1310` 的 `map_sync_tx_error` 只处理唯一约束（23505）和外键违规（23503），其余落到 `ServerError::from(db_err)` → 500。`grep "22001" src/routers/sync.rs src/error.rs` 零命中。

### 触发场景

1. 用 REST 创建一个 500 字符路径的接口（合法，返回 200）
2. 对该项目做任何一次 sync push

结果：500，整事务回滚。该项目从此每次同步都 500。

### 修复方向

写库前截断或哈希 `entity_key`，或把列扩到 640。

---

## P0-8 透传代理自环无跳数上限，匿名请求可触发无限递归

**证据强度：核验**

### 问题

`x-simmock-hop` 跳数头被解析并传递，但服务端策略完全忽略它：

- `src/gateway/proxy.rs:215-220` — 解析 `x-simmock-hop` 得到 `current_hop`，`next_hop = current_hop + 1`
- `src/gateway/proxy.rs:228` — 插入 `x-simmock-hop: {next_hop}` 到转发头
- `src/gateway/proxy.rs:240` — `execute_with_hop(proxy_req, next_hop)` 传入跳数
- `simmock-core/crates/simmock-runner/src/http_client.rs:328-336` — 跳数写入 `OutboundContext { hop_count, local_mock_port }` 后传给 `policy.check_url`
- `simmock-core/crates/simmock-template/src/outbound.rs:760-762` — `ServerStrictPolicy::check_url(&self, url, _ctx: &OutboundContext)`，**ctx 参数带下划线前缀，完全未使用**
- `simmock-core/crates/simmock-template/src/outbound.rs:945-989` — `max_hops` / `self_loop` 逻辑只在 `DesktopLocalPolicy` 中实现
- `grep "with_local_mock_port" src` 零命中 — 服务端未设置自端口守卫

跳数头在服务端是死代码。

### 触发场景

1. 项目 `upstream_proxy.base_url` 指向本网关自身的公网地址（同域多项目透传是常见配法）
2. 任意匿名请求 `GET /mock/{code}/x`（未命中任何示例）
3. 转发到 `https://self/mock/{code}/x` → 再次未命中 → 再次转发

无限自递归。每层一次全量项目加载（5+ 条 SQL）+ 新 TCP 连接，直至 fd / 连接池耗尽。SSRF 基础策略不拦（公网 IP 合法）。

### 与 core 测试的落差

`simmock-core/crates/simmock-runner/src/http_client.rs:1447` 有测试 `execute_with_hop_blocks_mock_passthrough_self_loop_and_max_hops`，但它用的是 `DesktopLocalPolicy::new()` + `.with_local_mock_port(addr.port())`——服务端用的是 `ServerStrictPolicy`，该测试覆盖不到服务端路径。

### 修复方向

在服务端策略或 `handle_upstream_proxy` 内强制 `current_hop >= 5` 即返回 502；给 client 设 `with_local_mock_port`；把 `base_url` 与自身监听 `host:port` 相等判为自环。

---

# P1 — 高危

## P1-1 容器重建后 AI 图片全部丢失

**证据强度：核验**

- `src/settings_registry.rs:339` — `ai_image_storage_backend` 默认 `local`
- `src/config.rs:159` — 存储目录默认 `./.simmock-storage`
- `docker-compose.yml` — `simmock-server` 服务**没有任何 volume**，只有 postgres 挂了 `simmock_pg_data`
- `Dockerfile` / `docker-compose.yml` / `DEPLOY.md` 中均搜不到 `SIMMOCK_STORAGE_DIR`

**触发**：默认配置起 compose → 上传一张 AI 图片 → `docker compose up -d --force-recreate simmock-server` → `GET /api/ai/assistant/images/{id}` 返回 404。数据库行还在，`storage_key` 指向的文件没了。

头像和资源默认是 `db`（存 `content_bytes`），不受影响；`local` / `s3` 后端才有此问题。

**修复方向**：compose 为 `simmock-server` 挂存储卷，或把 `ai_image_storage_backend` 默认改为 `db`。

---

## P1-2 SQL 只读词法门禁不拦带副作用的函数调用

**证据强度：核验**

`simmock-core/crates/simmock-runner/src/bank_guard.rs`：

- `:363` — `READ_ONLY_LEADING_KEYWORDS = ["SELECT", "WITH", "SHOW", "EXPLAIN"]`
- `:365-406` — `SQL_WRITE_KEYWORDS` 只覆盖语句关键字（INSERT/UPDATE/DELETE/CREATE/DROP/COPY/SET/…）
- `:1025-1075` — `classify_statement` 只看首词 + 关键字扫描

`grep "pg_terminate_backend\|pg_sleep\|lo_import\|LOAD_FILE\|information_schema\|pg_catalog\|set_config" bank_guard.rs` **零命中**——无函数黑名单。`sql_connector.rs` 中搜 `default_transaction_read_only` / `READ ONLY` **零命中**——无会话级只读兜底。

**触发**（`is_write=false` 即可通过校验）：

| SQL | 后果 |
|---|---|
| `SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE pid <> pg_backend_pid()` | 打死同库其他连接（PG 中该函数 EXECUTE 默认给 PUBLIC） |
| `SELECT lo_import('/etc/passwd')` | 读服务器文件 |
| `SELECT LOAD_FILE('/etc/passwd')`（MySQL） | 读服务器文件 |
| `SELECT pg_sleep(60000)` | 占满连接 |
| `SELECT * FROM information_schema.tables` | 探测平台共享库结构 |

**测试缺口**：`grep "pg_sleep\|pg_terminate\|lo_import" tests src` 零命中。

**修复方向**：连接池 connect options 强制 `default_transaction_read_only=on`（真正的兜底）；词法层加 `pg_`/`lo_`/`load_file`/`set_config` 函数名黑名单 + `information_schema`/`pg_catalog` 屏蔽。

---

## P1-3 `preview` 接口可发任意写 HTTP 且无审计

**证据强度：核验**

- `src/routers/bank.rs:2915-2920` — `is_write` 强制 false，但只作用于 SQL/Redis
- `src/routers/bank.rs:2934-2955` — `http_call` 分支把 `body.http_method` 原样放进 `http_config.method`
- `src/bank.rs:1031-1039` — `validate_http_config` 只校验 method 是合法 HTTP 方法，不限制取值
- `src/routers/bank.rs:2704-2720` — 执行时 `http_call` 分支完全不看 `is_write`
- `src/routers/bank.rs:2971-2994` — `preview_bank_operation` 结尾**没有** `record_audit_log`（对比 `execute_bank_operation:2787` 有）

**触发**：

```
POST /api/projects/X/bank-operations/preview
{"op_type":"http_call","http_url":"https://api.stripe.com/v1/charges",
 "http_method":"POST","http_body":{...}}
```

真实外发 POST，无任何留痕。接口文档称之为"预览"。

**修复方向**：preview 限 `GET`/`HEAD`，并补审计。

---

## P1-4 审计列表返回全量 JSONB 快照，响应体积无上限

**证据强度：核验**

- `src/routers/audit.rs:252-283` — `SELECT ... snapshot_before, snapshot_after` + `fetch_all` 一次性物化
- `src/routers/audit.rs:86-95` — `into_response_item` 再深拷贝一遍
- `src/routers/mod.rs:110` — `page_size` 上限 100
- `src/audit.rs:13` — 单字段截断上限 256 KiB，是**逐字段**而非整行

**触发**：示例快照有 22 个顶层字段，100 行 ×（before + after）单次响应可达数百 MiB，服务端峰值内存再翻倍。接口无 `include_snapshots=false` 之类降级开关。

**修复方向**：列表默认只返回 `can_restore` 与快照摘要，详情走单条查询。

---

## P1-5 审计 `keyword` 过滤触发全表 TOAST 解压扫描，且执行两次

**证据强度：核验**

- `src/routers/audit.rs:215-231` — `snapshot_before::text ILIKE` / `snapshot_after::text ILIKE` / `detail::text ILIKE`
- `src/routers/audit.rs:234-250` — `COUNT(*)` 用同一谓词
- 审计表无保留策略：`grep "DELETE FROM simmock_audit_logs" src` 零命中
- 快照列无索引；`detail` 的 GIN 索引用不上 `::text ILIKE`

**触发**：项目 Admin 反复请求 `?keyword=a`，每次请求做两遍全表 detoast。

**修复方向**：关键词只搜 `detail`/`target_id`/`actor_label`；快照搜索走独立接口 + GIN `tsvector`/trigram 索引；`COUNT` 走索引估算。

---

## P1-6 `api.delete` 快照整体截断，导致大接口永久不可还原

**证据强度：核验**

- `src/routers/apis.rs:866-878` — 把该接口下**全部示例**塞进顶层 `examples` 数组
- `src/audit.rs:189-215` — 只对**顶层字段**做 256 KiB 截断

**触发**：接口下挂 20 个各 20 KiB 的示例 → `examples` 字段 > 256 KiB → 整数组被替换为 `{"__truncated__": true, ...}` → `can_restore=false` → 接口与其全部示例**永久无法还原**。

这是审计恢复功能的目标场景（误删接口）的直接失败。

**修复方向**：截断下沉到 `examples[]` 的每个元素字段；或 `api.delete` 快照改为独立行存储。

---

## P1-7 工作流 `cancel` 不终止任务，且会永久锁死 effect scope

**证据强度：核验**

- `src/routers/ai_workflows.rs:2629-2643` — `cancel` 只特判 `completed`，其他状态一律置 `cancelled`，**不检查 `awaiting_reconcile`**
- `src/routers/ai_workflows.rs:1732-1740` — `reconcile` 调 `load_owned_writable_task`，该函数（`:136-168`）只校验归属与角色，**不校验任务状态**
- `src/routers/ai_workflows.rs:1914-1931` — `mark_succeeded` 把任务改回 `completed` 或 `running`
- `src/routers/ai_workflows.rs:1935-1942` — 释放 scope（`active_effect_id = NULL`）的**唯一**位置
- `src/routers/ai_workflows.rs:1489-1493` — scope 占用时任何 `run` 返回 409
- `src/ai/workflow.rs:174-179` — scope key 为 `project:{id}` 或 `global`，按 `(user_id, scope_key)` 隔离

**触发**：

1. run 一个含 `_simulate_ambiguous` 的步骤 → 任务进入 `awaiting_reconcile`
2. `POST /cancel` → 状态变 `cancelled`，但 effect 仍 `ambiguous`、`active_effect_id` 仍非空
3. 若不调 reconcile：该用户该项目的 scope 永久 `active_effect_id != NULL`，后续**任何**任务的 `run` 都返回 409

若调了 `POST /reconcile {mark_succeeded}`：已取消的终态任务被改回 `running` / `completed`。

**修复方向**：cancel 时对 `awaiting_reconcile` 返回 409 或原子地释放 scope；reconcile 加 `task.status == 'awaiting_reconcile'` 前置条件并 `SELECT ... FOR UPDATE` 任务行。

---

## P1-8 AI 图片内存放大（可达 ~1 GiB/请求）

**证据强度：核验**

- `src/routers/ai_assistant.rs:1175-1186` — 历史图片 `fetch_all` 一次性取回 `content_bytes`
- `src/routers/ai_assistant.rs:1101-1103`、`:1200-1205` — 全量 base64 驻留
- `src/ai/provider.rs:511` — `to_vec` 再复制一份 payload
- `ai_image_per_request_max` 默认 8、上限 32，预算按**张数**而非字节计
- `ai_image_quota` 默认 500 MB/用户

**触发**：单会话内分批上传 10 MiB PNG，再发一条普通消息。`db` 后端下 `fetch_all` 在 `break` 前就已把整个会话的图片字节全部物化。

**修复方向**：历史图片查询加 `LIMIT per_request_max` 并只 select 元数据后按需读；增加 `ai_image_per_request_bytes` 总量上限；payload 用流式写出而非 `Value` + `to_vec` 双份。

---

## P1-9 DNS rebinding TOCTOU 使 SSRF 策略失效

**证据强度：核验**

- `src/ai/provider.rs:483-534` — provider `base_url` 由任意用户的个人配置可控
- `simmock-core/crates/simmock-template/src/outbound.rs:895-922` — `check_url` 内部解析一次 DNS，对受限 IP 返回 `ssrf_dns_rebinding` 拦截
- `simmock-core/crates/simmock-runner/src/http_client.rs:366` — 连接时调 `resolve_socket_addrs`
- `simmock-core/crates/simmock-runner/src/http_client.rs:690-707` — 该函数**独立再解析一次**，返回的地址**不复检**（`Ok(addrs)`）

**触发**：用户把个人 provider 的 `base_url` 指向自己控制的 0-TTL 域名。首次解析返回公网 IP（通过 `ssrf_dns_rebinding` 校验），第二次返回 `127.0.0.1` 或 `169.254.169.254`。

**修复方向**：复用策略校验得到的地址列表建连（resolve once, connect to checked addrs）。

---

## P1-10 登录限流可被伪造 IP 绕过

**证据强度：核验**

- `src/http_app.rs:122-150` — `extract_client_ip` 无条件信任 `Forwarded` / `X-Forwarded-For` 的第一个值
- 全仓库无 trusted-proxy 配置
- `src/settings_registry.rs:1168-1175` — 以该值作为限流 key
- `src/settings_registry.rs:191` — 默认 `10/minute`
- `src/settings_registry.rs:1066-1118` — `LoginRateLimiter` 是单进程 `Mutex<HashMap>`，上限 10000 个 key

**触发**：直连部署时，攻击者每请求换一个 `X-Forwarded-For` 即可绕过限流，实施密码喷洒。同一 key 也用于审计的 `client_ip`，所以审计里的来源 IP 同样不可信。

多副本部署时实际限流额度 = N × 配置值。

**修复方向**：增加可信代理白名单配置，非可信来源只用 peer address。

---

## P1-11 资源配额可被绕过，产生无限孤儿存储对象

**证据强度：核验**

- `src/routers/assets.rs:1020-1032` — `has_pending_asset_row` 为 false 时 `additional_bytes` 传 0
- `src/routers/assets.rs` 的 `enforce_project_asset_quota` — 已用量算的是 `SUM(size_bytes) FROM simmock_assets`，不含未关联的 `simmock_storage_objects`
- `src/routers/assets.rs:1067-1085` — `UPDATE ... WHERE object_id IS NULL` 影响 0 行时，事务仍 `commit`，`store_object` 已写入对象
- `src/main.rs` 只有日志与 AI 图片两个清理任务，**无 storage GC**

**触发**：Member 以任意不同内容反复 `PUT /api/projects/{p}/assets/blobs/{sha}`（每次 ≤32 MiB），`used_bytes` 恒为 0 → 配额永不触发，磁盘无限增长。

**修复方向**：`rows_affected == 0` 时回滚（或先建 pending asset 行），并加孤儿对象定期 GC。

---

## P1-12 项目 Admin 可禁用项目，把 Owner 锁在门外

**证据强度：核验**

- `src/routers/projects.rs:584-585` — `patch_project` 只要求 `ProjectRole::Admin`
- `src/routers/projects.rs:699-700` — `is_public` / `is_disabled` 由请求体直接控制
- `src/auth.rs:491-496` — `authorize_project_access` 对 disabled 项目拒绝一切非 super_admin

**触发**：Admin 发 `PATCH {"is_disabled": true}` → Owner 与 Admin 自身立即 403，只能由 super_admin 恢复。`is_public: true` 则把该项目全部 API / 日志 / 资源暴露给所有登录用户。

**修复方向**：`is_disabled` / `is_public` 提升到 Owner（或 super_admin）级别。

---

## P1-13 公开项目成员邮箱泄露给任意登录用户

**证据强度：核验**

- `src/routers/members.rs:53-58` — `list_members` 仅要求 `ProjectRole::Viewer`
- `src/routers/members.rs:64-72` — SELECT 含 `u.email`
- `src/auth.rs:590-600` — 公开项目对任何 JWT 用户授予 Viewer

**触发**：`GET /api/projects/{公开项目}/members` → 返回全部成员邮箱。

**修复方向**：邮箱仅在 Admin+ 返回，Viewer 只给 `username` / `display_name`。

---

## P1-14 模板 HTTP 函数可耗尽线程，无速率限制

**证据强度：核验**

- `simmock-core/crates/simmock-template/src/functions.rs:1280-1292` — `extract_http_timeout` 只校验 `timeout_ms > 0`，**无上限**
- `simmock-core/crates/simmock-template/src/http.rs:247-263` — `execute_detailed_blocking` 每次调用 `std::thread::scope` 新建 OS 线程 + 新建 Tokio runtime
- `src/routers/template.rs` — `grep "Semaphore\|rate\|limit" src/routers/template.rs` 零命中，无限速
- `src/routers/template.rs` 的 `try_expression` 只要求 `require_user`（任意登录用户）

**触发**：任意 JWT 用户 `POST /api/template/try` 传 `${http_get("http://慢主机", {"timeout_ms": 99999999})}`；或 `resolve-vars` 一次提交上千 items（1 MiB body 内）→ 每个 item 一条阻塞线程。

**修复方向**：把 `timeout_ms` 钳到 ≤10 s；全局限制并发渲染数；对 `/api/template/*` 加限速。

---

## P1-15 S3 后端下 >16 MiB 的对象永远下载失败

**证据强度：核验**

- `src/storage.rs:316-322` — `s3_get_object` 未设置 `req.max_response_bytes`
- `simmock-core/crates/simmock-runner/src/http_client.rs:36` — 默认 `DEFAULT_MAX_RESPONSE_BYTES = 16 MiB`
- `src/http_app.rs:37` — 上传上限 `MAX_BLOB_BODY_BYTES = 32 MiB`
- `asset_max_file_mb` 最大 32

**触发**：S3 后端 + `asset_max_file_mb=32`，上传 20 MiB 资源 → PUT 成功 → `GET .../assets/{id}?download=true` → `runner.body_too_large` → 502。

**修复方向**：`s3_get_object` 设 `max_response_bytes = MAX_BLOB_BODY_BYTES`，或流式转发。

---

## P1-16 物理对象删除存在 TOCTOU，可删掉仍被引用的 blob

**证据强度：核验**

- `src/storage.rs:509-546` — 事务内计数 + 删行是安全的（FK 锁保护）
- `src/storage.rs:548-596` — 提交后的 `delete_physical_object_best_effort` 在**事务外**做 `EXISTS` 复查，复查与 `remove_file` / `s3_delete_object` 之间有窗口

**触发**：A 删除资源 → 提交 → 复查返回 false → 并发 B 上传同 sha 内容（`store_object` 写文件 + 插新行，`storage_key` 相同）→ A 删除文件 → B 的行变成悬空引用，下载 404。

**修复方向**：把物理删除纳入同一事务，或对 `(source, storage_key)` 加 advisory lock 串行化。

---

## P1-17 `store_object` 先写物理对象再提交事务，回滚即产生孤儿 blob

**证据强度：核验**

`src/storage.rs:403-457` — `write_local_object` / `s3_put_object` 在 `tx` 提交前完成，失败回滚无补偿。磁盘 / S3 静默泄漏，无 GC 任务扫 `simmock_storage_objects` 之外的 key。

**修复方向**：提交后再写，或记录待清理清单由定时任务回收。

---

## P1-18 同步 CAS 与 REST 写入非原子

**证据强度：核验**

`src/routers/sync.rs:1461` 持项目行 `FOR UPDATE`，但以下写路径不锁项目行：

- `src/routers/apis.rs:434`
- `src/routers/bank.rs:1421`（`create_bank_variable`）

对比 `src/routers/environments.rs:517/652/835`、`src/routers/bank.rs:830` 都锁。REST 写入可落在 sync 的"检查 → 写入"窗口内被静默覆盖。

**修复方向**：所有项目实体写路径统一取项目行锁或 `pg_advisory_xact_lock`。

---

## P1-19 同步推送绕过资源配额

**证据强度：核验**

- `src/routers/sync.rs` 对 `settings_snapshot` 零引用（grep 计数 0）
- `src/routers/sync.rs:2626` — 信任清单声明的 `size_bytes`，不校验实际字节数
- `src/routers/assets.rs:1019-1031` — 上传 blob 时因 `has_pending_asset_row` 传 `additional_bytes=0`

**触发**：清单声明 `size_bytes: 1`，上传 32 MiB → 配额按 1 字节计。

---

## P1-20 环境密钥被静默销毁

**证据强度：核验**

`src/routers/sync.rs:1719-1730` 的 `secret_map.retain(declared)`：客户端漏报或改名 `is_secret` 变量时直接丢弃密文，无 409、审计里也无记录，不可恢复。

---

## P1-21 `asset_refs` 被版本快照伪造为空

**证据强度：核验**

`src/routers/sync.rs:2147` 恒写 `json!([])`，而行本身保留原值。回滚到任一 sync 产生的版本（`src/routers/examples.rs:1396` 按快照恢复）即清空 `asset_refs`。

---

## P1-22 同步协议无墓碑

**证据强度：核验**

`simmock-core/crates/simmock-protocol/src/sync.rs:227-331` 的 `collect_project_snapshots` 只表达"存在"，删除不可表示。结合 P0-5，服务端新增实体与本地删除无法区分，被静默删除。

---

## P1-23 透传代理把客户端凭据原样转发到第三方上游，且跟随重定向

**证据强度：核验**

### 问题

`src/gateway/proxy.rs:140-152` 的 `is_sensitive_forwarding_header` 只剥离 `host` / `content-length` / `x-simmock-hop` / `forwarded` / `x-forwarded-*` / `x-real-ip`，**不剥 `Authorization` / `Cookie` / `X-Mock-Token`**。

`src/gateway/proxy.rs:229-231` 的 `RunnerHttpRequest::new` 未设置 `follow_redirects`，`grep "follow_redirects" src/gateway/proxy.rs` 零命中，用的是默认值 `true`（最多 5 跳）。

### 与手册的冲突

`docs/user-manual.md:209` 明确写：

> 不跟随重定向；剥离 `Authorization`/`Cookie`/`Host`/`Content-Length` 等头（除非在透传 headers 里显式配置）

实际实现三条都没做到。

### 触发场景

开启透传的项目，调用方为通过写步骤门禁在 `/mock/...` 上带 `Authorization: Bearer <JWT>` 或 `X-Mock-Token`（`src/gateway/mod.rs:985` 接受这两者），请求落到未命中路径 → JWT / 项目令牌明文发往上游。若上游 302 跳到其他域，仅跨域时剥 auth，同域 / 子域保留。

### 修复方向

默认剥离 `authorization` / `cookie` / `x-mock-token`（需显式白名单才转发）；显式 `follow_redirects = false` 或仅允许同源。

---

## P1-24 网关写步骤双重门永远走不通

**证据强度：核验**

`src/gateway/mod.rs:1334` 在构造 `BankOperationSpec` 时硬编码 `is_write: false`，无论门禁结果如何：

```rust
let op_spec = BankOperationSpec {
    ...
    is_write: false,   // ← 硬编码
    capture_rules,
};
```

**触发**：管理员开启 `mock_allow_write_steps`、调用方带 write 权限 token → 鉴权通过 → `bank_guard` 仍返回 `runner.write_not_allowed`（`db_query` / `redis_cmd` 全部如此）。

`docs/user-manual.md:1779` 向用户承诺的"双重门"实际是一道永远关着的门。

**修复方向**：改为 `is_write: op.is_write`。

---

# P2 — 中危

## P2-1 `.env.example` 缺 `DATABASE_URL` 说明

`src/config.rs:from_env` 只认 `DATABASE_URL` / `SIMMOCK_DATABASE_URL`，`.env.example` 里一个都没有（compose 是自己拼的）。裸机按 `.env.example` 配好环境后启动会直接报"缺少环境变量 DATABASE_URL"。

## P2-2 `backend/.env` 与 `db_url` 是上一代 Python 版遗留

`backend/.env` 内容为 `SIMMOCK_DB_URL=mysql+aiomysql://...`、`SIMMOCK_ENC_MASTER_KEY`、`SIMMOCK_LOGIN_RATE_LIMIT`——Rust 代码里这些变量名一个都不读（测试读 `SIMMOCK_TEST_DB_URL`，服务端读 `SIMMOCK_JWT_SECRET` / `SIMMOCK_MASTER_KEY`）。`db_url` 同样是 `mysql+aiomysql://` 的死内容。两者都被 `.gitignore` 排除，不会泄漏，但会误导人以为配好了。

## P2-3 英文用户手册在运行时没有任何消费者

- `Dockerfile:34` — `COPY docs/user-manual.md docs/user-manual.en.md /app/docs/`
- `src/routers/template.rs:1586-1591` — 候选路径只有 `user-manual.md`
- `src/routers/template.rs:1582-1607` — `manual()` 不看 `locale`
- `frontend/src/components/workbench/ManualDrawer.vue:287` — 直接 `getManual()`

全仓库搜 `user-manual.en`，运行时消费者只有 Dockerfile 那一行 COPY。英文界面下看到的仍是中文手册。

## P2-4 `AGENTS.md` 端口表与实际镜像相反

`AGENTS.md:39` 写「Docker app | 80（`Dockerfile` `EXPOSE 80` / `--port 80`，entrypoint `${SIMMOCK_PORT:-80}`）」。实际 `Dockerfile:40-50` 是 `SIMMOCK_BIND_ADDR=0.0.0.0:8000`、`EXPOSE 8000`、ENTRYPOINT 直接是二进制、没有 `--port` 参数。`SIMMOCK_PORT` 只在 compose 里用作宿主机映射端口。按文档写 `-p 80:80` 连不上。

## P2-5 全局还原路由泄露审计记录存在性

`src/routers/audit.rs:407-415` 的全局路由不要求 super_admin；`:613-627` 跨项目返回 403「无权访问该项目」，不存在才 404。任意登录用户枚举 `POST /api/audit-logs/{uuid}/restore`，403/404 差异即可确认该 audit_id 存在。PRD §6 要求跨项目探测返回 404——该保证只在项目级路由成立。

## P2-6 重复还原不幂等，污染版本历史

`src/routers/audit.rs:1395`（`next_version_number`）、`:1478`（追加 `simmock_example_versions`）、`:1191/1491`（每次追加新审计行）。对同一 `example.update` 连续点两次还原（第二次状态已一致），仍会 `latest_version_no + 1` 并写入一条 `source='rollback'` 版本 + 一条审计行。

## P2-7 快照字段缺失时静默降级为默认值

`src/routers/audit.rs:856-870`（`.filter(is_array)` 否则 `[]`）、`:2062-2075`（`.filter(is_object)` 否则 `{}`/`NULL`）、`:1231-1238`（`ExampleSnapshot` 全字段 `#[serde(default)]`）。快照缺字段时还原会**静默清空** `pre_steps` / `match_headers` / `global_headers`，用户看到 200 OK。

## P2-8 审计表无保留/清理策略

`src/audit.rs:322-323` 每条 update 都写 before + after 两份全量快照。`grep "DELETE FROM simmock_audit_logs" src` 零命中。长期运行后表体积与 `keyword` 扫描成本（见 P1-5）线性失控。

## P2-9 "静默剥离"不彻底

`src/routers/sync.rs:1370` 的 `validate_project_secrets` 早于 `:935` 的 `scenarios.clear()` / scenario 变量剥离。旧客户端带 scenario 作用域**密钥**变量（`is_secret: true` + value）时每次推送硬 400，永远无法同步。测试 `tests/sync_and_environments_e2e.rs:978` 用的是非密钥变量，未覆盖。

## P2-10 示例 `is_default` 在 sync 路径无归一化、无校验

`src/routers/sync.rs` 无 `src/routers/examples.rs:680/1009` 的清除语句，`validate_incoming_envelope` 也不像环境那样查重（对比 `:997`）。同一 API 可出现多个 default。

## P2-11 删除资源泄漏存储对象

`src/routers/sync.rs:2750` 直接 `DELETE FROM simmock_assets`，缺 `src/routers/assets.rs:833` 的 `delete_unreferenced_storage_object_in_tx`。每次清单移除资源都永久孤立 `simmock_storage_objects` 与本地/S3 物理对象。

`src/routers/comments.rs:509` 的 `delete_comment` 同样未调用该函数，评论图片删除后成为孤儿。

## P2-12 密钥设置被降级为明文

`src/routers/settings.rs:495-505` — 对自定义密钥设置发 `{"is_secret": false}` 且不带 `value` → 解密密文写入 `value_text`，随后 `GET` 的非密钥分支（`:190-220`）明文返回。

## P2-13 `asset_batch_files` 是死设置

仅在 `src/routers/assets.rs:444` 作为响应字段出现，`src/http_app.rs` 无批量上传路由。界面可配、服务端不执行。

## P2-14 出站名单解析失败静默放行

`src/settings_registry.rs:1005-1006` 用 `unwrap_or_default()`，畸形 denylist 解析失败即变为空 → 最高优先级 SSRF 拦截被静默移除。

## P2-15 `revision_no` 只写不读

全 `src/` 无任何读取点，CAS 完全依赖 hash。`simmock_sync_revisions` 的自增对幂等性不提供任何保证。

## P2-16 OpenAPI 导入 overwrite 静默删除示例并级联删评论

`src/routers/port.rs:376-381` — `DELETE FROM simmock_api_examples WHERE api_id=$1` 无审计快照（对比 `delete_api` 会快照）；`simmock_comments.example_id ON DELETE CASCADE` 使评论一并消失。Member 即可触发。

## P2-17 导入无规模上限且跑在 async worker 上

`src/routers/port.rs:106-108`、`191-196`、`211-512` — 1 MiB body 可展开为上千 API/示例，单事务内逐条 INSERT，并对项目全量 `simmock_directories` / `simmock_apis` 加 `FOR UPDATE`；未用 `spawn_blocking`。

## P2-18 `clear_logs` 单条无界 DELETE

`src/routers/logs.rs:332` — 与保留策略的批量删除（`:373-397`）不一致，大分区上长事务 + WAL 膨胀。

## P2-19 删除级联缺少审计完整性

`src/routers/directories.rs:519`、`src/routers/examples.rs:1187` — 目录 `parent_id ON DELETE CASCADE` 会静默删除整棵子树（仅审计被删的那一个）；删除示例级联删评论且无审计。

## P2-20 项目存在性预言机（403 vs 404）

`src/auth.rs:443-482`、`:573` — 任意登录用户可用 `GET /api/projects/{code}` 枚举项目编码：不存在 → 404，无权限 → 403。

## P2-21 模板渲染预算的超时只在表达式前后检查

`simmock-core/crates/simmock-template/src/ast.rs:325-362` — `evaluate_text_with_budget` 在 `eval_string_template` 前后各查一次 timeout，单个昂贵表达式（HTTP 调用、`random_str(1048576)`）可远超 5 s。

## P2-22 评论图片无配额/数量上限

`src/routers/comments.rs:332-405` — 单张 ≤5 MiB，sha 去重，无 per-comment / per-project 上限。

## P2-23 工作流 undo 会静默删数据 / 恢复出残缺记录

- `src/ai/workflow.rs:1039-1063` — `create_*` 的 undo 无条件 `DELETE`，无 `updated_at` 冲突检查，与 `update_example` 分支（`:1087`）的保护不一致
- `src/ai/workflow.rs:1123-1158` — `delete_example` / `delete_api` 的 undo 只回填部分字段，丢失 `directory_id` / `match_*` / `pre_steps` / `response_headers` / `sort_order` / 版本历史
- 同名路由或同 `(api_id, name)` 已被重建时，`ON CONFLICT (id)` 不覆盖 `uq_simmock_apis_route` / `uq_simmock_api_examples_api_name`，事务以 500 失败

## P2-24 confirm-token 明文落库且两张表无清理

- `src/ai/actions.rs:1008-1013` — 原始 `smct_…` 写入 `simmock_confirm_token_uses.token`
- `migrations/0001_initial_schema.sql:979-982` — `token VARCHAR(200) NOT NULL UNIQUE`（bindings 表用的是 `token_digest CHAR(64)`）
- `grep "DELETE FROM simmock_confirm_token" src` 零命中

每次预览确认都新增两行，永不回收；DB 备份 / 只读副本中留存明文票据（仍需同用户 JWT 才能使用）。

## P2-25 workflow `create_api` 未校验 `directory_id` 归属项目

- `src/ai/workflow.rs:689-700` — 仅解析 UUID 直接 insert
- 对比 `src/routers/apis.rs:436-449` 会 `FOR SHARE` 校验 `project_id`

**触发**：步骤 input 填另一项目的目录 UUID → 在项目 A 下创建指向项目 B 目录的接口。

## P2-26 审批摘要绑定的是未解析的 `$ref` 模板

- `src/routers/ai_workflows.rs:1444-1451` — 用 `next_step.input_json` 算 4 个摘要
- `src/routers/ai_workflows.rs:1578` — 才 `resolve_step_refs`
- `src/routers/ai_workflows.rs:1624` — 用解析后的输入执行

审批 `create_example`（`api_id: $ref:s1.output.api_id`）后，前置步骤输出变化不触发摘要失效。

## P2-27 上游响应体无上限 + 伪 SSE 的内存放大 + 无服务端超时

- `src/ai/provider.rs:519-523` — 未设置 `max_response_bytes`（默认 16 MiB）
- `src/ai/provider.rs:560`、`:562` — `body_text()` 与 `json()` 各留一份
- `src/routers/ai_assistant.rs:1376-1380` — `chars().collect()`（16 MiB → 64 MiB）
- `src/routers/ai_assistant.rs:1381-1397` — `done` 事件再嵌一份完整 `answer`
- `src/http_app.rs` — 无全局请求超时，`timeout_s` 允许到 600 s

## P2-28 `reconcile` 不锁任务行，与 `approve` / `run` 并发时丢失更新

`src/routers/ai_workflows.rs:1752-1799` 只 `FOR UPDATE` effect 与 scope；`approve`（`:1207`）/ `run`（`:1358`）锁的是任务行。reconcile 与 approve 同时改同一步骤 `status` / `approval_digest`，后写者覆盖前写者。

---

## P2-29 模板响应头未剥离 `content-length` / `transfer-encoding` / `connection`

**证据强度：核验**

`src/gateway/mod.rs:1742-1754` 的 `merge_headers` 原样合并项目与示例的响应头；`grep "content-length\|transfer-encoding" src/gateway/http_gql.rs src/gateway/sse.rs src/gateway/ws.rs` 零命中（`ws.rs:252` 只主动插入 `connection: Upgrade`）。示例与项目只校验"是 JSON 对象"，不校验头名。

**触发**：模板配了 `Content-Length: 10`（或录制 / 导入带入）→ HTTP 桩：hyper 信任该头，响应被截断或客户端挂起；SSE / WS：定长编码流式体 → 流被截断、连接悬挂。

**修复方向**：出站前统一 `retain` 掉 `content-length` / `transfer-encoding` / `connection` / `upgrade`（WS 除外）。

---

## P2-30 上游响应 16 MiB 全量缓冲，手册承诺的 2MB 截断头未实现

**证据强度：核验**

- `src/gateway/proxy.rs:271-277` — 默认 `max_response_bytes = 16 MiB` 全读入 `Vec<u8>`，再 `from_utf8_lossy` 复制一份用于日志
- `grep "X-Mock-Truncated\|X-Mock-Fallback" src` 零命中 — **未实现**
- `grep "timeout_s" src/gateway/*.rs` 零命中 — 超时固定 30 s，配置项无人读取

`docs/user-manual.md:210` 写：

> 上游响应最多 2MB，超出截断并带 `X-Mock-Truncated: 1`；成功响应带 `X-Mock-Fallback: upstream`

**触发**：上游返回 16 MB 响应 → 每请求约 48 MB 瞬时内存（body + 副本 + 日志串），并发下 OOM 风险。

**修复方向**：设 `max_response_bytes = 2 MiB` 并补 `X-Mock-Truncated` / `X-Mock-Fallback` 头；读取 `timeout_s`。

---

## P2-31 每请求全量重载项目，gRPC 每请求重编译 proto

**证据强度：核验**

- `src/gateway/mod.rs:590-782` — 无任何缓存，每次请求拉全量 apis / examples / envs / bank vars（并解密全部密钥）、读全部 proto 存储对象（`local` / `s3` 均走 IO）
- `src/gateway/grpc.rs:99` — 再 `spawn_blocking` 编译全部描述符

**触发**：proto 资产存 S3 的项目，单次 gRPC 调用 = 5+ 条 SQL + N 次 S3 GET + 全量 descriptor 编译。高 QPS 下打满 DB 与出站。

**修复方向**：按 `project_id + updated_at` 做 `Arc<GatewayProjectData>` / proto registry 缓存（带失效）。

---

# P3 — 低危

## 配置与部署

- **`master_key` / `jwt_secret` 无最小长度校验**（`src/config.rs:new` 只判空）。`dev-start.sh:133-134` 的默认值 `dev-only-jwt-secret-change-me-0123456789abcdef` 若被复制到生产，HS256 密钥可被离线爆破。`src/crypto.rs:771-800` 的 `derive_aes_key` 同样只拒绝空串。
- **无连接级超时**（`src/main.rs` 用 `Builder::new(TokioExecutor::new())`，未设 `header_read_timeout`，无连接数上限）。慢速连接可长期占用 tokio 任务。
- **请求体整份进内存**（`src/http_app.rs`）。32 MiB 的 blob 上传先 `collect()` 成 `Bytes` 再落盘，N 个并发上传 = N × 32 MiB 常驻内存。
- **强制改密只在前端拦截**（`must_change_password` 只在 `frontend/src/components/AppShell.vue:748` 弹窗，后端 `authenticate_request` 不检查）。带该标记的 JWT 可直接调所有 API。
- **`sqlite_data_dir` 不可达**（校验并热更新到 `bank_manager`，但 `src/routers/bank.rs:294-303` 强制所有 SQLite 数据源为 `:memory:`）。
- **`reload_settings` 在 commit 之后**（`src/routers/settings.rs:413/534`）— 重载失败返回 500，但值已落库，客户端重试会重复应用。
- **`include_local_envs=false` 推送仍为 local 环境写 revision**（`src/routers/sync.rs:2758` 硬编码 `true`），与返回的 `base_hashes` 范围不一致。

## 脱敏

- **`Proxy-Authorization` / `x-authorization` 未脱敏** — `src/crypto.rs:1163-1194` 只精确匹配 `"authorization"`。请求日志路径（`src/gateway/logs.rs:126` → `src/bank.rs:872`）确实调用了 `scrub_json_secrets`，所以按键名脱敏生效，但这两个变体不在列表内。
- **短密钥（<4 字符）仅精确匹配脱敏** — `src/bank.rs:759-811`，模板预览中可能被拼进文本输出。
- **预设错误脱敏有遗漏** — `src/bank.rs:899-924` 的 IP 正则只匹配点分十进制（IPv6 字面量、十六进制形式不脱敏）；端口仅替换 `:port` 形式。

## 审计

- **`project.delete` 还原无条件把 `default_datasource_id` 置 NULL** — PRD FR-07 只要求"**失效的** default_datasource_id 置 NULL"，应先查 `simmock_data_sources` 是否仍存在。
- **`project.update` 还原路径无错误映射** — `src/routers/audit.rs:2204` 起的 `UPDATE ... .await?`（其余四类资源都有 `unique_violation_constraint` / `is_foreign_key_violation` 分支）。当前各列均已前置校验故不可达，但与 PRD「无 500 逃逸」约定不一致。

## 接口

- **`search_users` 向任意用户暴露 `is_super_admin` / `is_disabled`** — `src/routers/users.rs:502-548`。
- **`get_user_avatar` 允许跨用户读取** — `src/routers/auth.rs:649-667`（仅 `require_user`）。
- **`patch_example` 乐观锁全可选** — `src/routers/examples.rs:394-424`，`If-Match` 与 `expected_version_no` 都不传时不校验。
- **列表接口无分页** — `src/routers/assets.rs:404`、`comments.rs:160`、`examples.rs:595`、`directories.rs:195`、`members.rs:62`。
- **`list_projects` / `global_search` 对成员仍显示已禁用项目** — `src/routers/projects.rs:317/375`、`search.rs:97/143/175/210`，与 `authorize_project_access` 的 disabled 拒绝不一致。
- **`get_log_stats` 时间跨度无上限** — `src/routers/logs.rs:482-503`，可触发跨全分区的重聚合。
- **`list_conversation_messages` / `list_workflow_tasks` 无分页** — `src/routers/ai_assistant.rs:627-635`、`ai_workflows.rs:532-535`；后者每任务 3 次查询（50 条 = 150 次）。

## AI 工作流

- **`grant_workflow_step` 写入的 grant 无任何读取方** — `src/routers/ai_workflows.rs:1163-1179`；`has_capability_grant` 只认 `template_edit` / `project_create` / `sql_operation`，`:237-241` 却对外标注 `grant_mode: "session_grantable"`；该接口无事务、无审计日志。
- **`resolve_step_refs` 未校验 `dependency_keys`** — `src/ai/workflow.rs:564-600` 从"所有 succeeded 步骤"取值，可绕过 DAG 声明依赖（仅导致 409，不越权）。
- **`WorkflowEffectRow` 派生 `Serialize`** — `src/ai/workflow.rs:114-136`，`assemble_task_payload` 把内部 `dispatch_owner_token` 返回给前端。
- **`redact_ai_json` 是死代码** — `src/ai/mod.rs:331`（审计走 `crypto::scrub_json_secrets`）。
- **`get_step_body` 硬编码 `"truncated": false`** — `src/routers/ai_workflows.rs:1116-1119`。
- **`compute_allowed_actions` 与实际可执行动作不符** — `src/ai/workflow.rs:325-348` 在 `awaiting_reconcile` 下仍给出 `cancel`（正是会锁死 scope 的操作，见 P1-7），并在存在 `pending` 步骤时给出 `run`，而 `run` 对无摘要的 pending 步骤在 `src/routers/ai_workflows.rs:1431-1441` 返回 403。

## 网关

- **上游 URL 用已解码的 `sub_path` 拼接且不重编码**（`src/gateway/proxy.rs:120-137`）— `/mock/p/items%23x` → `sub_path = /items#x` → `https://up/items#x`，`#x` 变 fragment 被丢弃；`%3F` 则注入查询串。修复：对每个 segment 做 `utf8_percent_encode` 后再拼。
- **响应头渲染错误被吞掉**（`src/gateway/mod.rs:1896-1922`）— `render_response_headers_async` 把渲染错误 `unwrap_or(v)`（模板原文 `${...}` 直接下发）；`spawn_blocking` panic 则 `unwrap_or_default()` 静默清空全部响应头。
- **gRPC 错误日志恒写 `response_status = 200` / `matched_rule = "miss"`**（`src/gateway/grpc.rs:718/730`）— 前置步骤失败 / 模板失败 / 编码失败全被记成"未命中"，统计与筛选失真。
- **分区创建或 INSERT 失败仅 `tracing::warn`**（`src/gateway/logs.rs:110-113/188-190`）— 调用日志静默丢失，调用方无感知。
- **WebSocket 不校验 `Sec-WebSocket-Version` 与 key 格式**（`src/gateway/ws.rs:152-163`）— 非法握手返回 101 而非 426/400。
- **`reply_delay_ms` 在读循环内 `sleep`**（`src/gateway/ws.rs:493-496`）— 上限 30 s × 规则数，期间 Ping 不回 Pong、`interval_push` 停摆。
- **`apply_cors_headers` 用 `insert` 覆盖已有 `Vary`**（`src/gateway/mod.rs:1414-1440`）— 模板设的 `Vary: Accept-Encoding` 被破坏。
- **`collect_headers_map` 对非 ASCII 头值静默丢弃**（`src/gateway/mod.rs:1714-1729`）— `to_str()` 失败即丢弃，匹配条件无声失效。
- **`POST /api.v2/foo` 被误判为 gRPC**（`src/gateway/mod.rs:212-220`）— 含点号首段、非 `/api/` 前缀时绕过管理路由的版本号 404 提示。

---

# 设计确认（非缺陷）

## 公开 mock 网关对所有未禁用项目免鉴权

`src/gateway/mod.rs` 的 `load_active_project_by_code` 只按 `WHERE code = $1 AND is_disabled = FALSE` 过滤，`is_public` 字段被查出但从未参与判断。任意人可访问任何未禁用项目的 `/mock/{project_code}/...`。

这是 PRD 明确的设计：

- `docs/prd/2026-12-07-mock-gateway-and-data-bank.md:32` — 「提供**免用户 JWT** 的 `/mock/{project_code}/{*sub_path}`」
- `README.md:26` — 「免用户 JWT 的 `/mock/{project_code}/{*sub_path}`」

`is_public` 只作用于管理 API 的读取权限。**不算缺陷**，但部署时需明确：mock 端点是公开的，项目编码是唯一的隐式凭据。

## 公开网关的写操作拦截

`src/gateway/mod.rs:970-985` 的 `verify_mock_write_step_authorization` 在 `mock_allow_write_steps` 为 false（默认，`src/settings_registry.rs:879`）时直接拒绝写模式的数据银行步骤。符合 README「公开网关严禁 `is_write`」的表述。

---

# 测试缺口汇总

现有 50 个测试全部通过，以下缺陷均无测试保护：

| 缺陷 | 缺失的测试 |
|---|---|
| P0-3 脱敏占位符写回 | 无 `match_headers` / `global_headers` / `Authorization` 用例 |
| P0-4 预设数据源写入 | 只测了 `is_write=false` 拦截，未测 `is_write=true` + 预设 |
| P0-5 裸 envelope 覆盖 | 测试反而把该行为断言为 200 OK |
| P0-7 entity_key 溢出 | 无长路径用例 |
| P1-2 副作用函数 | `pg_sleep` / `pg_terminate` / `lo_import` 零命中 |
| P1-7 cancel 锁死 scope | 无 cancel → reconcile 组合用例 |
| P1-11 配额绕过 | 无孤儿对象用例 |
| P1-12 Admin 禁用项目 | 无角色越权用例 |
| P1-13 成员邮箱泄露 | 无公开项目 + Viewer 用例 |
| P1-14 模板线程耗尽 | 无并发 / 超时用例 |
| P2-5 全局还原 IDOR | 只测项目级路由 |
| P2-6 重复还原 | 二次还原只测了 `api`，未测 `example` / `directory` / `environment` / `project` |
| P2-9 密钥变量剥离 | 用的是非密钥变量 |
| P2-16 导入数据丢失 | 无 overwrite 用例 |
| FR-08 筛选 | 只测泛动词 `update` 与非法 `since`；精确动作名、合法 `since`/`until`、`keyword` 命中快照、`action=restore`/`rollback` 均无断言 |

---

# 建议修复顺序

1. **P0-1 / P0-2** — 修构建链。这是发布阻断项，且会掩盖其他所有验证。
2. **P0-3** — 审计还原的数据损坏。该功能是新增的，尚未发布，修复成本最低。
3. **P0-4 / P1-2** — 数据银行写逃逸。涉及共享生产库凭据。
4. **P0-5 / P0-6 / P0-7** — 同步三件套。数据丢失风险 + 确定性 500。
5. **P1-10 / P1-12 / P1-13** — 越权与信息泄露。
6. 其余 P1 按模块归并处理，P2/P3 攒批清理。

---

# 审查覆盖范围

| 模块 | 文件数 | 审查深度 |
|---|---|---|
| 认证 / RBAC / 加密 | 4 | 全文 |
| HTTP 路由与中间件 | 2 | 全文 |
| Mock 网关（HTTP/GraphQL/SSE/WS/gRPC/代理） | 7 | 全文 + core 侧策略 |
| 数据银行与存储 | 4 | 全文 + core 侧 guard |
| 同步与环境 | 4 | 全文 + core 侧协议 |
| 审计与恢复 | 3 | 全文 + PRD 对照 |
| AI（provider / actions / workflow / 路由） | 8 | 全文 |
| 常规 CRUD 路由 | 15 | 逐 handler 鉴权核对 |
| 迁移脚本 | 4 | 全文 |
| 部署配置 | 6 | 全文 |

**未覆盖**（gateway 子代理自述）：`grpc.rs` 服务端流式的逐帧时序、`ws.rs` 二进制帧编码细节、`record_missed_stub` 的幂等性深查、环境变量密钥未纳入 `secret_values` 的渲染路径验证。

**已核查未发现问题**（gateway）：SSRF 基础面（scheme、私网/环回/CGNAT/元数据 IP、DNS rebinding fail-closed、重定向每跳复检）；响应头注入（`HeaderValue::from_str` 拒绝 CR/LF，SSE 剥 CR/LF，gRPC 百分号编码）；路径穿越（`decode_path_segments` 拒绝 `..`/`.`/`%2F`/NUL）；日志敏感信息（请求/响应头按键名脱敏，`smp_`/JWT/Bearer/URL 口令按正则脱敏）；请求路径上无 `unwrap`/`expect`；SSE/WS 任务随连接结束无泄漏；分区写入竞态（读写锁双重检查）。

