-- ============================================================================
-- User Tokens (smu_), Desktop PKCE Auth Codes, Bank Variable Sets & Personal Space
-- Synced 1:1 with simmock_schema.sql
-- ============================================================================

-- 1. User-level revocable tokens (smu_)
CREATE TABLE simmock_user_tokens (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    name VARCHAR(120) NOT NULL,
    token_prefix VARCHAR(24) NOT NULL,
    token_hash CHAR(64) NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ NULL,
    last_used_at TIMESTAMPTZ NULL,
    revoked_at TIMESTAMPTZ NULL,
    token_version INTEGER NOT NULL DEFAULT 0 CHECK (token_version >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_user_tokens_user_id
    ON simmock_user_tokens (user_id);

-- 2. Single-use short-lived PKCE desktop authorization codes
CREATE TABLE simmock_desktop_auth_codes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    code_hash CHAR(64) NOT NULL UNIQUE,
    code_challenge VARCHAR(128) NOT NULL,
    code_challenge_method VARCHAR(16) NOT NULL CHECK (code_challenge_method = 'S256'),
    redirect_uri TEXT NOT NULL,
    token_name VARCHAR(120) NOT NULL,
    token_ttl_days INTEGER NOT NULL DEFAULT 90 CHECK (token_ttl_days BETWEEN 1 AND 365),
    expires_at TIMESTAMPTZ NOT NULL,
    consumed_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_desktop_auth_codes_user_id
    ON simmock_desktop_auth_codes (user_id);
CREATE INDEX ix_simmock_desktop_auth_codes_expires_at
    ON simmock_desktop_auth_codes (expires_at);

-- 3. Named Data Bank variable sets (shared by projects and personal spaces via XOR owner)
CREATE TABLE simmock_bank_variable_sets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    owner_user_id UUID NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    slug VARCHAR(80) NOT NULL,
    name VARCHAR(120) NOT NULL,
    description VARCHAR(500) NOT NULL DEFAULT '',
    is_builtin BOOLEAN NOT NULL DEFAULT FALSE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT ck_simmock_bank_variable_sets_owner_xor CHECK (
        (project_id IS NOT NULL) <> (owner_user_id IS NOT NULL)
    ),
    CONSTRAINT ck_simmock_bank_variable_sets_slug_format CHECK (
        slug ~ '^[a-z_][a-z0-9_]*$'
    ),
    CONSTRAINT ck_simmock_bank_variable_sets_slug_reserved CHECK (
        slug NOT IN ('env', 'scenario', 'interface', 'api', 'mock', 'auth', 'request', 'req')
    ),
    CONSTRAINT ck_simmock_bank_variable_sets_builtin_global CHECK (
        (slug = 'global') = is_builtin
    )
);

CREATE UNIQUE INDEX uq_simmock_bank_variable_sets_project_slug
    ON simmock_bank_variable_sets (project_id, slug)
    WHERE project_id IS NOT NULL;
CREATE UNIQUE INDEX uq_simmock_bank_variable_sets_owner_slug
    ON simmock_bank_variable_sets (owner_user_id, slug)
    WHERE owner_user_id IS NOT NULL;
CREATE INDEX ix_simmock_bank_variable_sets_project_sort
    ON simmock_bank_variable_sets (project_id, sort_order, slug)
    WHERE project_id IS NOT NULL;
CREATE INDEX ix_simmock_bank_variable_sets_owner_sort
    ON simmock_bank_variable_sets (owner_user_id, sort_order, slug)
    WHERE owner_user_id IS NOT NULL;

-- Backfill one built-in `global` variable set for every existing project
INSERT INTO simmock_bank_variable_sets (
    project_id,
    owner_user_id,
    slug,
    name,
    description,
    is_builtin,
    sort_order
)
SELECT
    p.id,
    NULL,
    'global',
    'Global',
    'Built-in global variable set',
    TRUE,
    0
FROM simmock_projects p
WHERE NOT EXISTS (
    SELECT 1
    FROM simmock_bank_variable_sets s
    WHERE s.project_id = p.id
      AND s.slug = 'global'
);

-- 4. Upgrade simmock_bank_variables: attach all legacy global/api rows to project's `global` set
ALTER TABLE simmock_bank_variables
    ADD COLUMN set_id UUID;

UPDATE simmock_bank_variables v
SET set_id = s.id
FROM simmock_bank_variable_sets s
WHERE s.project_id = v.project_id
  AND s.slug = 'global'
  AND v.set_id IS NULL;

-- Deterministically disambiguate name collisions (keeping global rows first, handling chained collisions & 120-char limit)
DO $$
DECLARE
    r RECORD;
    v_seq INTEGER;
    v_suffix TEXT;
    v_candidate VARCHAR(120);
BEGIN
    FOR r IN
        SELECT id, project_id, api_id, set_id, name, scope, rn
        FROM (
            SELECT
                id,
                project_id,
                api_id,
                set_id,
                name,
                scope,
                ROW_NUMBER() OVER (
                    PARTITION BY set_id, name
                    ORDER BY CASE WHEN scope = 'global' THEN 0 ELSE 1 END, created_at ASC, id ASC
                ) AS rn
            FROM simmock_bank_variables
        ) ranked
        WHERE rn > 1
        ORDER BY set_id, name, rn
    LOOP
        v_seq := r.rn;
        LOOP
            v_suffix := '_api_' || v_seq::text;
            v_candidate := left(r.name, 120 - char_length(v_suffix)) || v_suffix;
            EXIT WHEN NOT EXISTS (
                SELECT 1
                FROM simmock_bank_variables x
                WHERE x.set_id = r.set_id
                  AND x.name = v_candidate
                  AND x.id <> r.id
            );
            v_seq := v_seq + 1;
        END LOOP;

        UPDATE simmock_bank_variables
        SET name = v_candidate
        WHERE id = r.id;

        RAISE WARNING 'Renamed colliding bank variable % (project %, scope %, api %) from "%" to "%"',
            r.id, r.project_id, r.scope, r.api_id, r.name, v_candidate;
    END LOOP;
END;
$$;

DROP INDEX IF EXISTS uq_simmock_bank_variables_global;
DROP INDEX IF EXISTS uq_simmock_bank_variables_api;
DROP INDEX IF EXISTS ix_simmock_bank_variables_api_id;

ALTER TABLE simmock_bank_variables
    DROP CONSTRAINT IF EXISTS ck_simmock_bank_variables_scope_refs;
ALTER TABLE simmock_bank_variables
    DROP CONSTRAINT IF EXISTS simmock_bank_variables_scope_check;
ALTER TABLE simmock_bank_variables
    DROP COLUMN IF EXISTS scope,
    DROP COLUMN IF EXISTS api_id;

ALTER TABLE simmock_bank_variables
    ALTER COLUMN project_id DROP NOT NULL,
    ALTER COLUMN set_id SET NOT NULL,
    ADD CONSTRAINT simmock_bank_variables_set_id_fkey
        FOREIGN KEY (set_id) REFERENCES simmock_bank_variable_sets(id) ON DELETE CASCADE,
    ADD CONSTRAINT uq_simmock_bank_variables_set_name
        UNIQUE (set_id, name);

CREATE INDEX ix_simmock_bank_variables_project_id
    ON simmock_bank_variables (project_id);

-- 5. Upgrade simmock_bank_operations: attach legacy rows to project's `global` set
ALTER TABLE simmock_bank_operations
    ADD COLUMN set_id UUID,
    ADD COLUMN personal_datasource_id UUID NULL;

UPDATE simmock_bank_operations o
SET set_id = s.id
FROM simmock_bank_variable_sets s
WHERE s.project_id = o.project_id
  AND s.slug = 'global'
  AND o.set_id IS NULL;

ALTER TABLE simmock_bank_operations
    ALTER COLUMN project_id DROP NOT NULL,
    ALTER COLUMN set_id SET NOT NULL,
    ADD CONSTRAINT simmock_bank_operations_set_id_fkey
        FOREIGN KEY (set_id) REFERENCES simmock_bank_variable_sets(id) ON DELETE CASCADE,
    ADD CONSTRAINT ck_simmock_bank_operations_datasource_scope CHECK (
        (op_type = 'http_call' AND datasource_id IS NULL AND personal_datasource_id IS NULL)
        OR (op_type IN ('db_query', 'redis_cmd') AND project_id IS NOT NULL AND personal_datasource_id IS NULL)
        OR (op_type IN ('db_query', 'redis_cmd') AND project_id IS NULL AND datasource_id IS NULL AND personal_datasource_id IS NOT NULL)
    );

CREATE UNIQUE INDEX uq_simmock_bank_operations_set_key
    ON simmock_bank_operations (set_id, key);
CREATE INDEX ix_simmock_bank_operations_personal_datasource_id
    ON simmock_bank_operations (personal_datasource_id)
    WHERE personal_datasource_id IS NOT NULL;

-- Enforce (project_id, set_id) ownership match on both simmock_bank_variables and simmock_bank_operations
CREATE OR REPLACE FUNCTION simmock_enforce_bank_set_project_match()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
DECLARE
    v_set_project_id UUID;
BEGIN
    SELECT s.project_id
    INTO v_set_project_id
    FROM simmock_bank_variable_sets s
    WHERE s.id = NEW.set_id;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'Bank variable set % does not exist', NEW.set_id
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    IF NEW.project_id IS DISTINCT FROM v_set_project_id THEN
        RAISE EXCEPTION 'Bank row project_id (%) must match variable set % project_id (%)',
            NEW.project_id, NEW.set_id, v_set_project_id
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END;
$$;

CREATE TRIGGER trg_simmock_bank_variables_set_project_match
    BEFORE INSERT OR UPDATE OF project_id, set_id
    ON simmock_bank_variables
    FOR EACH ROW
    EXECUTE FUNCTION simmock_enforce_bank_set_project_match();

CREATE TRIGGER trg_simmock_bank_operations_set_project_match
    BEFORE INSERT OR UPDATE OF project_id, set_id
    ON simmock_bank_operations
    FOR EACH ROW
    EXECUTE FUNCTION simmock_enforce_bank_set_project_match();

-- 6. Split simmock_sync_revisions entity_kind ('bank' -> 'bank_ds', 'bank_set')
DELETE FROM simmock_sync_revisions
WHERE entity_kind = 'bank';

ALTER TABLE simmock_sync_revisions
    DROP CONSTRAINT IF EXISTS simmock_sync_revisions_entity_kind_check;

ALTER TABLE simmock_sync_revisions
    ADD CONSTRAINT simmock_sync_revisions_entity_kind_check
    CHECK (entity_kind IN ('directory', 'api', 'environment', 'bank_ds', 'bank_set', 'asset'));

-- 7. Personal Space tables (strictly isolated by owner_user_id; zero plaintext/ciphertext secrets)
CREATE TABLE simmock_personal_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    request_key VARCHAR(255) NOT NULL,
    directory_path VARCHAR(512) NOT NULL DEFAULT '',
    protocol VARCHAR(16) NOT NULL DEFAULT 'http' CHECK (protocol IN ('http', 'graphql', 'sse', 'websocket', 'grpc')),
    method VARCHAR(16) NOT NULL DEFAULT 'GET',
    path VARCHAR(512) NOT NULL DEFAULT '',
    payload_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    canonical_hash CHAR(64) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_personal_requests_owner_key UNIQUE (owner_user_id, request_key)
);

CREATE INDEX ix_simmock_personal_requests_owner_dir
    ON simmock_personal_requests (owner_user_id, directory_path);
CREATE INDEX ix_simmock_personal_requests_payload_gin
    ON simmock_personal_requests USING GIN (payload_json);

CREATE TABLE simmock_personal_environments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    slug VARCHAR(64) NOT NULL,
    name VARCHAR(120) NOT NULL,
    scope VARCHAR(16) NOT NULL DEFAULT 'local' CHECK (scope IN ('local', 'server')),
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    variables_json JSONB NOT NULL DEFAULT '[]'::jsonb,
    canonical_hash CHAR(64) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_personal_environments_owner_slug UNIQUE (owner_user_id, slug)
);

CREATE INDEX ix_simmock_personal_environments_variables_gin
    ON simmock_personal_environments USING GIN (variables_json);

CREATE TABLE simmock_personal_data_sources (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    key VARCHAR(128) NOT NULL,
    name VARCHAR(120) NOT NULL,
    scope VARCHAR(16) NOT NULL DEFAULT 'local' CHECK (scope IN ('local', 'server')),
    managed_by_server BOOLEAN NOT NULL DEFAULT FALSE,
    db_type VARCHAR(16) NOT NULL DEFAULT 'postgres' CHECK (db_type IN ('mysql', 'postgres', 'sqlite', 'redis')),
    host VARCHAR(255) NOT NULL DEFAULT '',
    port INTEGER NULL CHECK (port IS NULL OR port BETWEEN 1 AND 65535),
    database_name VARCHAR(120) NOT NULL DEFAULT '',
    username VARCHAR(120) NOT NULL DEFAULT '',
    secret_ref VARCHAR(512) NULL,
    description VARCHAR(500) NOT NULL DEFAULT '',
    is_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_personal_data_sources_owner_key UNIQUE (owner_user_id, key)
);

ALTER TABLE simmock_bank_operations
    ADD CONSTRAINT simmock_bank_operations_personal_datasource_id_fkey
        FOREIGN KEY (personal_datasource_id) REFERENCES simmock_personal_data_sources(id) ON DELETE CASCADE;

CREATE TABLE simmock_personal_sync_revisions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    entity_kind VARCHAR(24) NOT NULL CHECK (entity_kind IN ('directory', 'request', 'environment', 'bank_ds', 'bank_set', 'asset')),
    entity_key TEXT NOT NULL,
    canonical_hash CHAR(64) NOT NULL,
    revision_no BIGINT NOT NULL DEFAULT 1 CHECK (revision_no >= 1),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_personal_sync_revisions_entity UNIQUE (owner_user_id, entity_kind, entity_key)
);

CREATE INDEX ix_simmock_personal_sync_revisions_owner_updated
    ON simmock_personal_sync_revisions (owner_user_id, updated_at DESC);
