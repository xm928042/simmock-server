# SimMock Server Deployment Guide

English | [简体中文](DEPLOY.md)

This guide covers containerized and standalone production deployment for **SimMock Server** (pure Rust backend + Vue 3 SPA + PostgreSQL 16). For full schema details across all 43 normalized tables, GIN/trigram indexes, and monthly declarative partitions, see [Database Architecture](docs/database.en.md).

---

## Prerequisites

- A Linux (`x86_64` or `arm64`) host with Docker Engine (24+) and Docker Compose v2
- Or an external managed **PostgreSQL 16+** database (`simmock-server` strictly supports PostgreSQL only: `postgres://` or `postgresql://`)
- Privileges to enable the `pg_trgm` extension (applied automatically by `sqlx::migrate!`; on locked-down managed DBs, pre-create `CREATE EXTENSION IF NOT EXISTS pg_trgm;`)

---

## Option 1: Docker Compose Deployment (Recommended)

The repository ships a multi-stage Rust + Vue 3 [Dockerfile](Dockerfile), [docker-compose.yml](docker-compose.yml), and [.env.example](.env.example). One container serves static frontend assets (`/app/static`), management APIs (`/api/...`), and the unified multi-protocol Mock Gateway (`/mock/...` and HTTP/2 gRPC) from the same origin.

### 1. Create `.env` with Strong Random Secrets

```bash
cp .env.example .env
```

Generate high-entropy keys using `openssl rand -hex 32` (**never reuse placeholder values, and back up `SIMMOCK_MASTER_KEY` securely—encrypted data-source credentials and AI provider keys cannot be decrypted without it**):

```env
SIMMOCK_PORT=8000
SIMMOCK_PG_USER=simmock
SIMMOCK_PG_DB=simmock
SIMMOCK_PG_PASSWORD=<strong-random-password>
SIMMOCK_JWT_SECRET=<openssl rand -hex 32>
SIMMOCK_MASTER_KEY=<openssl rand -hex 32>
RUST_LOG=info
```

### 2. Build and Start Services

```bash
docker compose up -d --build
```

Startup flow:
1. `postgres:16-alpine` initializes and passes `pg_isready` healthchecks;
2. `simmock-server` automatically runs embedded transactional `sqlx::migrate!`, provisioning all **43 tables**, partial unique indexes, `simmock_ensure_monthly_partition`, and initial monthly partitions;
3. Container `HEALTHCHECK` probes `GET http://127.0.0.1:8000/api/health/ready` every 15 seconds (verifying both database connectivity and core table readiness).

> To inspect or audit the complete baseline SQL offline, refer to [simmock_schema.sql](simmock_schema.sql).

### 3. Bootstrap the Initial Super Admin

No default hardcoded password exists. Once healthy on an empty database, call the concurrency-safe one-time setup endpoint:

```bash
curl -f http://127.0.0.1:8000/api/health/ready

curl -sSf -X POST http://127.0.0.1:8000/api/auth/setup \
  -H 'Content-Type: application/json' \
  -d '{"username":"admin","password":"YourStrongPassword!2026"}'
```

Open `http://<server-ip>:8000/` in a browser and sign in.

---

## Option 2: External PostgreSQL 16 Single-Container Run

When running against an external managed PostgreSQL 16 instance:

```bash
docker build -t simmock-server:latest .

docker run -d \
  --name simmock-server \
  --restart unless-stopped \
  -p 8000:8000 \
  -e DATABASE_URL="postgres://simmock:${SIMMOCK_PG_PASSWORD}@pg-host:5432/simmock?sslmode=require" \
  -e SIMMOCK_JWT_SECRET="${SIMMOCK_JWT_SECRET}" \
  -e SIMMOCK_MASTER_KEY="${SIMMOCK_MASTER_KEY}" \
  -e SIMMOCK_STATIC_DIR="/app/static" \
  -e SIMMOCK_SERVE_STATIC="true" \
  simmock-server:latest
```

---

## Environment Variables

| Variable | Required | Default | Description |
| :--- | :--- | :--- | :--- |
| `DATABASE_URL` / `SIMMOCK_DATABASE_URL` | Required | — | PostgreSQL connection URL (`postgres://` or `postgresql://`) |
| `SIMMOCK_JWT_SECRET` | Required | — | Non-empty high-entropy secret for HS256 JWT signing |
| `SIMMOCK_MASTER_KEY` | Required | — | Non-empty high-entropy master key for HKDF-SHA256 + AES-256-GCM encryption |
| `SIMMOCK_BIND_ADDR` | Optional | `0.0.0.0:8000` | HTTP / HTTP/2 bind socket address |
| `SIMMOCK_STATIC_DIR` | Optional | Unset (`/app/static` in container) | Read-only directory hosting built Vue 3 `dist/` assets |
| `SIMMOCK_SERVE_STATIC` | Optional | `true` | Enable static SPA hosting (`false`/`0` disables; always preserves `/api/*` & `/mock/*` JSON 404s and blocks traversal/escaping symlinks) |
| `SIMMOCK_JWT_TTL_SECS` | Optional | `86400` | JWT lifetime in seconds |
| `SIMMOCK_MAX_DB_CONNECTIONS` | Optional | `20` | SQLx PostgreSQL connection pool cap |
| `RUST_LOG` | Optional | `info` | `tracing` log filter directive |

---

## Reverse Proxy Guidelines (Nginx / Caddy)

When placing Nginx or a cloud load balancer in front of `simmock-server`:
1. Forward `Upgrade` and `Connection` headers for WebSocket mock traffic (`/mock/...`);
2. Disable proxy buffering for SSE streams (`/api/ai/assistant/stream`, `/api/ai/workflows/*/stream`, and `/mock/...` SSE): `proxy_buffering off;`;
3. For HTTP/2 gRPC mock traffic (`x-simmock-project` metadata or `<project_code>.grpc.<domain>` authority), enable downstream HTTP/2 pass-through;
4. Content-addressed asset blob uploads allow up to 32 MiB (10 MiB for AI raster images), so configure `client_max_body_size 40m;` accordingly.

---

## Integrating Distributed `simmock-cli` Load Workers

Use `simmock-cli` (from `simmock-core`) as a headless runner or distributed HTTP/2 gRPC worker cluster and push losslessly merged `HdrHistogram` load reports back to `simmock-server`:

```bash
# Start distributed gRPC workers on load generator nodes
SIMMOCK_WORKER_TOKEN=cluster-secret simmock-cli worker --grpc-listen 0.0.0.0:50051 --auth-token-env SIMMOCK_WORKER_TOKEN

# Dispatch sharded execution and archive merged percentiles to SimMock Server
SIMMOCK_WORKER_TOKEN=cluster-secret SIMMOCK_TOKEN=smp_your_project_token \
  simmock-cli load ./mock --plan peak-load \
  --remote-workers https://worker1.internal:50051,https://worker2.internal:50051 \
  --worker-token-env SIMMOCK_WORKER_TOKEN \
  --push-server https://mock.example.internal \
  --token-env SIMMOCK_TOKEN \
  --confirm-target
```

---

## Operations & Health Checks

- **Backups**: Snapshot PostgreSQL regularly via `pg_dump -Fc` and maintain an offline encrypted backup of `SIMMOCK_MASTER_KEY`.
- **Upgrades**: Run `git pull && docker compose up -d --build`. `simmock-server` drains cleanly on `SIGTERM`/`SIGINT` before closing database pools, and new containers apply idempotent `sqlx::migrate!` upgrades automatically.
- **Probes**:
  - Liveness: `GET /api/health` -> `200 {"status":"ok"}`
  - Readiness: `GET /api/health/ready` -> `200 {"status":"ready","dialect":"postgresql"}` (`503` if PostgreSQL or schema is not ready).
