# SimMock Database Guide

[简体中文](database.md) | English

This guide documents the **PostgreSQL 16+** database architecture, SQLx migrations (`0001`..`0007`), complete catalog of all **50 tables**, key triggers, and monthly partition maintenance for `simmock-server`.

---

## 1. Database Requirements

- **PostgreSQL 16+ Only**: Application storage and test baselines support PostgreSQL exclusively. MySQL, SQLite, and Redis are supported solely as external Data Bank target connectors.
- **Indexes & Constraints**: Uses `JSONB`, `GIN`, `pg_trgm` trigram search indexes, partial unique indexes, foreign keys, and check constraints to enforce tenant and ownership isolation.
- **Partitioning**: `simmock_request_logs` uses native declarative monthly range partitioning (`PARTITION BY RANGE (created_at)`).
- **Time Zone**: Timestamp columns use `TIMESTAMPTZ` and are written and queried in UTC.
- **Table Prefix & DDL Source of Truth**: All **50** tables use the `simmock_` prefix. [simmock_schema.sql](../simmock_schema.sql) reflects the full schema snapshot synced 1:1 with `backend/migrations/`.

---

## 2. Schema Governance & SQLx Migrations (`0001`..`0007`)

The Rust backend applies migrations transactionally on startup via `sqlx::migrate!`:

| Migration | Summary |
|---|---|
| `0001_initial_schema.sql` | Normalized PostgreSQL 16 baseline (users, projects, APIs/stubs/versions, log partitions, Data Bank, storage, AI configs & workflows) |
| `0002_comments.sql` | Collaboration comments and attachment tables (`simmock_comments`, `simmock_comment_images`) |
| `0003_drop_scenarios_and_load.sql` | Drops legacy server-side scenario/load tables |
| `0004_audit_log_snapshots.sql` | Adds before/after snapshots to `simmock_audit_logs` for audit restore |
| `0005_defect_remediation.sql` | Baseline defect and constraint fixes |
| `0006_user_tokens_bank_sets_and_personal_space.sql` | Adds `smu_` user tokens, `simmock_desktop_auth_codes`, named `simmock_bank_variable_sets`, personal space tables, and personal sync revisions |
| `0007_personal_sync_and_bank_set_remediation.sql` | Drops legacy project-wide `operation.key` uniqueness (keeping per-set uniqueness), enforces `(set_id, key)` uniqueness on `simmock_bank_variables`, upgrades `simmock_enforce_bank_set_project_match` to verify `personal_datasource_id` ownership, and adds `deleted_at` tombstones + monotonic `seq` to `simmock_personal_sync_revisions` |

> **Upgrade Note**: Never re-run [simmock_schema.sql](../simmock_schema.sql) on an existing production database. Always take a `pg_dump` backup first. If upgrading across `0006` encounters legacy `http_call` dirty rows, run the diagnostic SQL in [User Manual §7.9](user-manual.en.md#79-variables-and-the-data-bank-data-bank).

---

## 3. Complete Catalog of 50 Tables (Verified Against `simmock_schema.sql`)

### 3.1 Users, Desktop Tokens, Permissions & System Settings (6)

| Table | Purpose |
|---|---|
| `simmock_users` | Platform users (`Argon2id` hash, `token_version` revocation, `locale`, `default_ai_config_id`, avatar pointer) |
| `simmock_user_tokens` | `smu_` personal desktop access tokens (SHA-256 hash, TTL, revocation; never inherits `super_admin`) |
| `simmock_desktop_auth_codes` | One-time MengDeck Desktop PKCE authorization code exchange records |
| `simmock_user_ai_permissions` | Per-user AI capability flags (fail-closed defaults) |
| `simmock_system_settings` | Global settings key-value store (storage backend, SSRF outbound policy, AI cleanup) |
| `simmock_audit_logs` | Platform audit trail (before/after snapshots, scrubbed metadata, `request_id`, `ai_step_id`) |

### 3.2 Projects, Environments, APIs, Sync & Template Versions (9)

| Table | Purpose |
|---|---|
| `simmock_projects` | Mock projects (globally unique `code`, global headers, CORS allowlist, Faker locale, fallback/recording) |
| `simmock_project_members` | Project membership and 4-tier RBAC (`viewer < member < admin < owner`) |
| `simmock_project_tokens` | `smp_` project API tokens (SHA-256 hash, `read`/`write` scopes) |
| `simmock_environments` | Dual-track environments (`local`/`server` scope, default flag, `AES-256-GCM` secret ciphertext) |
| `simmock_directories` | Hierarchical API directory tree |
| `simmock_apis` | Mock API endpoints (5 protocols, method, path, match type, priority, canonical `pre_steps`/`post_steps`) |
| `simmock_api_examples` | Response stubs/templates (matchers, body/SSE/WS/gRPC specs, optimistic version) |
| `simmock_example_versions` | Automatic template save snapshots supporting diff and rollback |
| `simmock_sync_revisions` | Project-level three-way sync revision ledger |

### 3.3 Personal Space & Incremental Sync (4)

| Table | Purpose |
|---|---|
| `simmock_personal_requests` | Per-user saved request assets (strictly isolated by `owner_user_id`) |
| `simmock_personal_environments` | Personal environments (only `scope='server'` syncs; `local` never leaves the device) |
| `simmock_personal_data_sources` | Personal data sources (encrypted passwords, owner-checked via trigger) |
| `simmock_personal_sync_revisions` | Personal incremental sync revisions (`entity_kind` CHECK, `deleted_at` tombstones, per-owner monotonic `seq`) |

### 3.4 Call Logs & Partitions (2)

| Table | Purpose |
|---|---|
| `simmock_request_logs` | Mock call logs parent table (`PARTITION BY RANGE (created_at)`) |
| `simmock_request_logs_default` | Default catch-all partition for `simmock_request_logs` |

### 3.5 Data Bank & Asset Library (8)

| Table | Purpose |
|---|---|
| `simmock_datasource_presets` | Global administrator-managed data source presets (encrypted credentials) |
| `simmock_datasource_preset_grants` | Project-level grants for system presets |
| `simmock_data_sources` | Project data sources (self-built or preset-backed `<server-managed>` placeholders) |
| `simmock_datasource_user_grants` | Per-user grants for preset-backed data sources within a project |
| `simmock_bank_variable_sets` | Named variable sets (immutable built-in `global`; supports project and personal sets) |
| `simmock_bank_variables` | Data Bank variables (unique `(set_id, key)` and per-set name; encrypted `is_secret` values) |
| `simmock_bank_operations` | Reusable operations (`db_query` / `redis_cmd` / `http_call`; unique `(set_id, key)`) |
| `simmock_assets` | Content-addressed project static assets linked to `simmock_storage_objects` |

### 3.6 Unified Object Storage & Collaboration Comments (4)

| Table | Purpose |
|---|---|
| `simmock_storage_objects` | Unified object metadata & DB byte backend (`db`/`local`/`s3`) |
| `simmock_ai_images` | AI chat & workflow image references with `expires_at` TTL |
| `simmock_comments` | Collaboration comments attached to projects, APIs, or stubs |
| `simmock_comment_images` | Image attachment links for comments |

### 3.7 AI Configs, Conversations, Confirmation Tokens & Workflows (17)

| Table | Purpose |
|---|---|
| `simmock_ai_configs` | System (`scope=system`) and personal (`scope=personal`) AI configs with encrypted keys |
| `simmock_ai_config_user_prefs` | Per-user enable/disable preferences for granted system AI configs |
| `simmock_ai_config_user_grants` | Per-user grants for system AI configs |
| `simmock_ai_conversations` | AI assistant conversations (`project` and `global`) |
| `simmock_ai_messages` | Conversation messages and page context snapshots |
| `simmock_ai_capability_grants` | Session-scoped capability approvals |
| `simmock_ai_actions` | Single-step AI action lifecycle audit and undo snapshots |
| `simmock_ai_usage` | Token usage and estimated cost ledger |
| `simmock_confirm_token_bindings` | One-time confirmation token bindings (shared by AI writes and two-hop Data Bank writes) |
| `simmock_confirm_token_uses` | One-time confirmation token replay guard |
| `simmock_ai_workflow_tasks` | Durable AI workflow task state |
| `simmock_ai_workflow_steps` | Workflow steps (`idempotency_key` and lease fencing) |
| `simmock_ai_workflow_plan_history` | Workflow plan revision history |
| `simmock_ai_workflow_approval_records` | Multi-digest approval snapshots bound at approval time |
| `simmock_ai_workflow_effect_scopes` | Effect scope locks and `scope_epoch` |
| `simmock_ai_workflow_effects` | Idempotent effect ledger and timeout reconciliation |
| `simmock_ai_workflow_effect_generations` | Generation transition tokens for superseded effects |

---

## 4. Key Database Functions & Triggers

### 4.1 Trigger Function `simmock_enforce_bank_set_project_match()`

Attached to `simmock_bank_variables` (`trg_simmock_bank_variables_set_project_match`) and `simmock_bank_operations` (`trg_simmock_bank_operations_set_project_match`):

- Enforces that every variable/operation row's `project_id` strictly matches its owning `simmock_bank_variable_sets.project_id` (preventing cross-project or project/personal mixing).
- For personal-space sets (`project_id IS NULL`), verifies that any referenced `personal_datasource_id` belongs to the set's `owner_user_id`.

### 4.2 Partition Function `simmock_ensure_monthly_partition(...)`

`simmock_request_logs` uses declarative `PARTITION BY RANGE (created_at)`. Startup and maintenance jobs call `simmock_ensure_monthly_partition` idempotently to provision upcoming monthly partitions so rows do not spill into `simmock_request_logs_default`.

---

## 5. Backup & Restore

```bash
# Full logical backup (mandatory before upgrades/maintenance)
pg_dump "$SIMMOCK_DATABASE_URL" --format=custom --no-owner -f "simmock-backup-$(date +%F-%H%M).dump"

# Restore into an empty database
pg_restore --clean --if-exists --no-owner -d "$SIMMOCK_DATABASE_URL" simmock-backup-YYYY-MM-DD-HHMM.dump
```
