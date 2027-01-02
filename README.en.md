# SimMock — Self-Hosted Dynamic API Mock & Collaboration Platform

English | [简体中文](README.md)

> **Self-Hosted Multi-Protocol API Mock & Collaboration Platform** · `minijinja` Programmable Templates (`$if` / `$repeat` / `$set` / `$switch` / `$raw`) · Data Bank (SQL / Redis) · Dual-Track Sync · `simmock-cli` & Pure-Rust AI Workflow Engine

<p align="center">
  <img src="frontend/public/logo.svg" alt="SimMock" width="140" />
</p>

> Built from hands-on QA engineering experience to solve upstream/downstream environment coupling, dynamic mocking, dual-track environment isolation, and test data management with flexible programmatic responses.

**SimMock** is an **open-source, self-hosted API Mocking and Collaboration Platform** built on a pure safe Rust backend (**`hyper 1` / `tower 0.5` + `sqlx 0.8` + PostgreSQL 16** embedding the upstream **`simmock-core`** shared kernel) and a **Vue 3 + TypeScript + Element Plus** frontend. All management routes use clean unversioned `/api/...` paths backed by **50 normalized PostgreSQL tables** (`JSONB`, `GIN`, `pg_trgm`, partial unique indexes, and monthly declarative range partitions), and production ships via a **single-container Rust + Vue 3 Docker image** with zero Python/JS sandbox dependencies.

<p align="center">
  <img src="docs/showcase/assets/en/hero.gif" alt="SimMock workbench demo" width="900" />
</p>

**Highlights:**

- 🎯 **Multi-Response Rule Routing per API**: Configure multiple response templates (stubs) per endpoint with Header / Query / Path / Body condition matching (equals, regex, existence; `all` / `any` modes), priority ordering, default fallback, weak-network latency simulation, and content-addressed asset responses.
- ⚡ **Pure-Rust Programmable Template Engine + 12-Locale Faker (`simmock-core`)**: Sandboxed `minijinja` evaluation with `$if / $repeat / $set / $switch / $raw` directives, 30+ built-in helpers, native arithmetic (`${random_int(1, 100) - 1}`), checksum-valid Chinese identity/financial generators, and 12 embedded locales (`${faker_zh.name()}`, `${faker.mobile()}`), with zero JS or Python runtime.
- 🧩 **Managed Data Bank (MySQL / PostgreSQL / SQLite / Redis) & Pre/Post Steps**: Connect external SQL and Redis data sources (enforcing lexical read-only gates by default and `ServerStrictPolicy` SSRF/DNS-rebinding protection; application storage itself strictly uses PostgreSQL 16) plus `super_admin` server-managed presets (`<server-managed>` placeholders) and two-scope (`global` / `api`) variables (`${vars.*}`).
- 🔀 **Single-Port Multi-Protocol Mock Gateway & Dual-Track Sync**: Mounts HTTP, GraphQL, SSE, and WebSocket on `/mock/{project_code}/{*sub_path}` (plus HTTP/2 gRPC multi-project routing via `x-simmock-project` metadata or `<project_code>.grpc.<domain>`), strict CORS origin allowlists (rejecting `*`), policy-guarded fallback proxy & miss recording, monthly partitioned call logs, and dual-track (`local`/`server`) three-way sync (`/api/projects/{ref}/sync/pull|push`).
- 📜 **Multi-Format Contract Importers & `simmock-cli`**: Native project JSON, Postman, OpenAPI 3 / Swagger, cURL, HAR, and `.proto` import/export paired with `simmock-cli` (`validate`, `mock`, `run`, `sync`) for CI gates and contract sync.
- 🤖 **Pure-Rust AI Assistant & Multi-Step Workflow Engine**: OpenAI-compatible provider management (`HKDF+AES-256-GCM` encryption + `ServerStrictPolicy`), fail-closed user permission toggles, context trimming, 10 MiB raster-only multimodal uploads (SVG blocked), SSE streaming, replay-resistant single-use Confirm Tokens, and two-stage DAG Workflow orchestration (`plan` / `clarifications` / 4-digest approval / `active_effect_id` scope locks / reconcile / replan / strict LIFO `scope_epoch` undo) via the floating AI Assistant dock.
- 🛡️ **Team Governance & Cryptographic Security**: `super_admin` platform governance + 4-tier project RBAC (`viewer < member < admin < owner`), single-display `smp_` project tokens, RFC 9106 `Argon2id`, `HKDF-SHA256 + AES-256-GCM` AAD encryption, HS256 JWT session revocation (`token_version`), advisory concurrency locks, and recursive secret scrubbing across audit logs and traces.
- 🔌 **Unified MCP Control Plane (`/mcp`)**: Built-in Streamable HTTP `/mcp` server compatible with Cursor, Claude Code, Codex, Antigravity, and `simmock-cli mcp-bridge` for projects, templates, logs, transactional changes, and read-only team audit queries (destructive writes and data-bank execution disabled by default).

---

## Table of Contents

1. [10-Second Template Tour](#10-second-template-tour)
2. [Capabilities Overview](#capabilities-overview)
3. [Quickstart](#quickstart)
4. [UI Tour](#ui-tour)
5. [Architecture](#architecture)
6. [Documentation](#documentation)
7. [License](#license)

---

## 10-Second Template Tour

### 1. Request-Driven Dynamic Rendering (Locals, Arithmetic, Embedded Faker, Loops & Conditions)

**1. Request** (project `demo`, endpoint `/orders/preview`):

```bash
curl 'http://localhost:8000/mock/demo/orders/preview?vip=1'
```

**2. Response template** (combines `$set`, `${raw_score - 1}`, embedded Faker, `$repeat`, `$if`, and `default()`):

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
    "$then": "VIP priority lane",
    "$else": "Standard lane"
  }
}
```

**3. Live response** (assuming `vars.global.env="staging"`, `count=2`, and `raw_score=95`):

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
  "vip_notice": "VIP priority lane"
}
```

---

### 2. Cross-API Upstream Response Chaining (Stateful via `X-Mock-Session`)

**1. Call API A first (create order, `id=12`)**:

```bash
curl -H 'X-Mock-Session: s-1001' 'http://localhost:8000/mock/demo/orders/create'
```

API A template:

```json
{
  "order_id": "${uuid_short()}",
  "pay_status": "${random_choice(['paid', 'unpaid'])}",
  "amount": "${random_int(10, 99)}"
}
```

Suppose API A returns:

```json
{
  "order_id": "a93e71b2",
  "pay_status": "paid",
  "amount": 68
}
```

**2. Call API B with the same `X-Mock-Session` (query order status, `id=13`)**:

```bash
curl -H 'X-Mock-Session: s-1001' 'http://localhost:8000/mock/demo/orders/status'
```

API B template (reads API A's actual response in the same session and branches accordingly):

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

**3. API B actual response**:

```json
{
  "code": 0,
  "order_id": "a93e71b2",
  "upstream_http_status": 200,
  "paid": true
}
```

> If API A randomly returned `"unpaid"`, API B takes `$else` and returns `{"code": 404, "order_id": "a93e71b2", "paid": false}`. If API A has not been called yet, `default()` falls back `order_id` to `""` without raising an error.

---

## Capabilities Overview

| Module | Capabilities | Manual |
|---|---|---|
| **Multi-Stub Routing** | Project -> Directory -> API -> Multiple Stubs; Header / Query / Path / Body condition matching (`all` / `any`), priority, default fallback | [§4](docs/user-manual.en.md#4-apis-and-templates-api-and-stubs) · [§5](docs/user-manual.en.md#5-match-conditions-match-conditions) |
| **Upstream Proxy & Recording** | Forward misses via upstream `base_url`; automatic miss recording & one-click stub promotion (protected by `ServerStrictPolicy`) | [§4.5](docs/user-manual.en.md#45-upstream-fallback-and-recording-fallback-upstream) |
| **Rust Template Engine & Faker** | Sandboxed `minijinja` + `$if / $repeat / $set / $switch / $raw` directives + 30+ helpers + checksum-valid CN & 12-locale Faker | [§7](docs/user-manual.en.md#7-template-syntax-template-syntax) · [§8](docs/user-manual.en.md#8-built-in-function-library-functions) |
| **Cross-API Chaining & Steps** | Structured three-phase steps and context extraction; MySQL / PostgreSQL / SQLite / Redis & HTTP steps (`ServerStrictPolicy` + lexical write gates) | [§7.9b](docs/user-manual.en.md#79b-referencing-upstream-responses-upstream-response) |
| **Data Bank & Variables** | External datasource controlled operations, dual-track environments (`${env.*}`), and variable sets (`${vars.global.*}` / `${vars.<set_slug>.*}`) | [§7.9](docs/user-manual.en.md#79-variables-and-the-data-bank-data-bank) |
| **Multi-Format Contracts & CLI** | Native JSON, Postman, OpenAPI 3/Swagger, cURL, HAR, `.proto`; `simmock-cli` (`validate` / `run` / `sync`) | [§9](docs/user-manual.en.md#9-multi-protocol-support-multi-protocol) · [§19](docs/user-manual.en.md#19-import-and-export-port) · [§24](docs/user-manual.en.md#24-command-line-openapi--ci-cli-openapi) |
| **Latency & Asset Library** | Fixed, ranged random, and weak-network latency simulation; content-addressed inline image and binary asset responses | [§7.12](docs/user-manual.en.md#712-delay-simulation-delay) · [§7.13](docs/user-manual.en.md#713-asset-library-and-asset-responses-assets) |
| **Global AI Assistant (Multi-Step Orchestration)** | Multi-provider chat, replay-protected Confirm Tokens, and DAG Workflows with 4-digest approvals, scope locks & LIFO undo | [§16](docs/user-manual.en.md#16-ai-assistant-ai-assistant) |
| **Collaboration, Sync & Audit** | `super_admin` + 4-tier RBAC, `smp_` tokens, 50-table PG16 schema, dual-track sync (`/sync/pull` · `/sync/push` · 32 MiB blobs), and audit logs | [§4.7](docs/user-manual.en.md#47-collaboration-comments-version-diff-optimistic-locking-collaboration) · [§18](docs/user-manual.en.md#18-members-and-permissions-members) · [§20](docs/user-manual.en.md#20-audit-log-and-change-history-audit) |
| **Try It & Observability** | Partitioned call logs (`PARTITION BY RANGE`), `pg_trgm` search, and traffic stats | [§11](docs/user-manual.en.md#11-try-it-drawer-try-runner) · [§12](docs/user-manual.en.md#12-call-logs-log-rules) |
| **Security & Render Guardrails** | RFC 9106 Argon2id, HKDF+AES-256-GCM AAD, HS256 JWT revocation, `smp_` tokens, audit scrubbing, SSRF & render budgets | [§15](docs/user-manual.en.md#15-ssrf-and-security-safety) |
| **Container & Compose Delivery** | Multi-stage Rust + Vue 3 SPA image (`SIMMOCK_STATIC_DIR`), `/api/health/ready`, and `docker compose up -d` | [DEPLOY.en.md](DEPLOY.en.md) |

---

## Quickstart

### Option 1: Docker Compose (Recommended)

```bash
cp .env.example .env
# Edit .env with strong PostgreSQL credentials and `openssl rand -hex 32` values for SIMMOCK_JWT_SECRET / SIMMOCK_MASTER_KEY
docker compose up -d --build

# Verify readiness and initialize the first super_admin account (empty DB only)
curl -f http://127.0.0.1:8000/api/health/ready
curl -sSf -X POST http://127.0.0.1:8000/api/auth/setup \
  -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"YourStrongPassword!2026"}'
```

### Option 2: Local Development & PostgreSQL 16 Verification

```bash
# 1. Start PostgreSQL 16 test instance
docker run -d --name simmock-pg-test \
  -e POSTGRES_USER=simmock \
  -e POSTGRES_PASSWORD=simmock_test_pass \
  -e POSTGRES_DB=simmock_test \
  -p 127.0.0.1:15432:5432 \
  postgres:16

# 2. Check, run PG16 E2E suites, Clippy, and launch backend
cd backend
export SIMMOCK_DATABASE_URL="postgres://simmock:simmock_test_pass@127.0.0.1:15432/simmock_test"
export SIMMOCK_JWT_SECRET="replace-with-random-jwt-secret"
export SIMMOCK_MASTER_KEY="replace-with-random-master-key"

SIMMOCK_TEST_DB_URL="$SIMMOCK_DATABASE_URL" cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked

# 3. Bootstrap first super_admin and check readiness
curl -sSf -X POST http://127.0.0.1:8000/api/auth/setup \
  -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"YourStrongPassword!2026"}'
curl -f http://127.0.0.1:8000/api/health/ready
```

| Component | Endpoint | Notes |
|---|---|---|
| Rust Backend | `http://127.0.0.1:8000` | `hyper` + `tower` + `sqlx`, unversioned `/api/...`, auto-runs `migrations/` |
| PostgreSQL 16 | `127.0.0.1:15432` | 42 normalized tables (`pg_trgm`/`GIN`/partial unique indexes/monthly partitions), see [simmock_schema.sql](simmock_schema.sql) |
| Frontend Workbench | `http://localhost:5173` | Vue 3 + Vite developer console (in production served same-origin from `/app/static`) |

---

## UI Tour

Recorded from the running system (English UI, data from the showcase project):

**Dynamic templates: `$repeat` / `$if` / variables**

<p align="center">
  <img src="docs/showcase/assets/en/template.gif" alt="Dynamic templates: $repeat / $if / variables" width="880" />
</p>

**Send a request, inspect the response and log**

<p align="center">
  <img src="docs/showcase/assets/en/try-log.gif" alt="Try runner and call logs" width="880" />
</p>

**Data bank: SQL queries and reusable variables**

<p align="center">
  <img src="docs/showcase/assets/en/databank.gif" alt="Data bank: SQL queries and reusable variables" width="880" />
</p>

| APIs & template matching | Call logs |
|---|---|
| ![APIs and template matching](docs/showcase/assets/en/shots/shot-api-stub.png) | ![Call logs](docs/showcase/assets/en/shots/shot-logs.png) |

| AI assistant | Projects |
|---|---|
| ![AI template assistant](docs/showcase/assets/en/shots/shot-ai.png) | ![Projects](docs/showcase/assets/en/shots/shot-projects.png) |

| Template editor and live preview | Data bank and variables |
|---|---|
| ![Template editor and live preview](docs/showcase/assets/en/shots/shot-template.png) | ![Data bank and variables](docs/showcase/assets/en/shots/shot-databank.png) |

> Assets are recorded and generated from the real system by `scripts/showcase/run.sh`; see
> [docs/showcase/README.md](docs/showcase/README.md) to re-run them.

---

## Architecture

| Layer | Technology |
|---|---|
| Backend Server | Pure safe Rust (`hyper 1` + `tower 0.5` + `sqlx 0.8`, `#![forbid(unsafe_code)]`), embedding upstream `simmock-core` |
| Database | **PostgreSQL 16** (strict single dialect: `pg_trgm`, `JSONB` + `GIN`, partial unique indexes, monthly partitions + `sqlx::migrate!`) |
| Cryptography & Auth | RFC 9106 `Argon2id` · `HKDF-SHA256 + AES-256-GCM` (`smenc:` + AAD) · HS256 JWT (`token_version`) · `smp_` project tokens |
| Frontend Workbench | Vue 3 + TypeScript + Vite + Element Plus (unversioned `/api/...` routes, same-origin static SPA or `http://localhost:5173` dev) |

---

## Documentation

- Simplified Chinese README: [README.md](README.md)
- User Manual (24 Chapters): [docs/user-manual.en.md](docs/user-manual.en.md) · [简体中文](docs/user-manual.md)
- Deployment Guide: [DEPLOY.en.md](DEPLOY.en.md) · [简体中文](DEPLOY.md)
- Database Architecture: [docs/database.en.md](docs/database.en.md) · [简体中文](docs/database.md)

---

## License

Released under the [Apache License 2.0](LICENSE).
