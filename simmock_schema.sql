-- ============================================================================
-- SimMock Server Canonical PostgreSQL 16 Schema
-- Synced 1:1 between backend/migrations/*.sql and simmock_schema.sql
-- ============================================================================

CREATE EXTENSION IF NOT EXISTS pg_trgm;

-- ============================================================================
-- Domain 1: Identity, RBAC, Audit & System Settings (8 tables)
-- ============================================================================

CREATE TABLE simmock_users (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    username VARCHAR(64) NOT NULL,
    password_hash VARCHAR(255) NOT NULL,
    display_name VARCHAR(120) NULL,
    email VARCHAR(255) NULL,
    avatar_object_id UUID NULL,
    locale VARCHAR(16) NULL,
    is_super_admin BOOLEAN NOT NULL DEFAULT FALSE,
    is_disabled BOOLEAN NOT NULL DEFAULT FALSE,
    must_change_password BOOLEAN NOT NULL DEFAULT FALSE,
    token_version INTEGER NOT NULL DEFAULT 0 CHECK (token_version >= 0),
    -- Plain pointer without FK to avoid circular dependency with simmock_ai_configs
    default_ai_config_id UUID NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE UNIQUE INDEX uq_simmock_users_username_lower
    ON simmock_users (LOWER(username));
CREATE INDEX ix_simmock_users_avatar_object_id
    ON simmock_users (avatar_object_id);
CREATE INDEX ix_simmock_users_username_trgm
    ON simmock_users USING GIN (username gin_trgm_ops);
CREATE INDEX ix_simmock_users_display_name_trgm
    ON simmock_users USING GIN (display_name gin_trgm_ops);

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

CREATE TABLE simmock_projects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    code VARCHAR(64) NOT NULL UNIQUE,
    name VARCHAR(120) NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    faker_locale VARCHAR(16) NOT NULL DEFAULT 'zh_CN',
    base_path VARCHAR(255) NOT NULL DEFAULT '',
    default_port INTEGER NOT NULL DEFAULT 8080 CHECK (default_port BETWEEN 1 AND 65535),
    global_headers JSONB NOT NULL DEFAULT '{}'::jsonb,
    cors_origins JSONB NULL,
    upstream_proxy JSONB NULL,
    -- Plain pointer without FK to avoid circular dependency with simmock_data_sources
    default_datasource_id UUID NULL,
    owner_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE RESTRICT,
    is_public BOOLEAN NOT NULL DEFAULT FALSE,
    is_disabled BOOLEAN NOT NULL DEFAULT FALSE,
    record_misses BOOLEAN NOT NULL DEFAULT FALSE,
    log_retention_days INTEGER NULL CHECK (log_retention_days IS NULL OR log_retention_days > 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_projects_owner_id
    ON simmock_projects (owner_id);
CREATE INDEX ix_simmock_projects_default_datasource_id
    ON simmock_projects (default_datasource_id);
CREATE INDEX ix_simmock_projects_code_trgm
    ON simmock_projects USING GIN (code gin_trgm_ops);
CREATE INDEX ix_simmock_projects_name_trgm
    ON simmock_projects USING GIN (name gin_trgm_ops);
CREATE INDEX ix_simmock_projects_global_headers_gin
    ON simmock_projects USING GIN (global_headers);
CREATE INDEX ix_simmock_projects_cors_origins_gin
    ON simmock_projects USING GIN (cors_origins);
CREATE INDEX ix_simmock_projects_upstream_proxy_gin
    ON simmock_projects USING GIN (upstream_proxy);

CREATE TABLE simmock_project_members (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    role VARCHAR(16) NOT NULL DEFAULT 'member' CHECK (role IN ('viewer', 'member', 'admin', 'owner')),
    joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_project_members_project_user UNIQUE (project_id, user_id)
);

CREATE INDEX ix_simmock_project_members_user_id
    ON simmock_project_members (user_id);

CREATE TABLE simmock_project_tokens (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    name VARCHAR(120) NOT NULL,
    token_prefix VARCHAR(24) NOT NULL,
    token_hash CHAR(64) NOT NULL UNIQUE,
    scopes VARCHAR(16) NOT NULL DEFAULT 'read' CHECK (scopes IN ('read', 'write')),
    expires_at TIMESTAMPTZ NULL,
    revoked_at TIMESTAMPTZ NULL,
    created_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_project_tokens_project_id
    ON simmock_project_tokens (project_id);
CREATE INDEX ix_simmock_project_tokens_created_by
    ON simmock_project_tokens (created_by);

CREATE TABLE simmock_audit_logs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE SET NULL,
    actor_type VARCHAR(24) NOT NULL CHECK (actor_type IN ('user', 'project_token', 'system', 'anonymous')),
    actor_id UUID NULL,
    actor_label VARCHAR(120) NOT NULL DEFAULT '',
    action VARCHAR(64) NOT NULL,
    target_type VARCHAR(48) NOT NULL,
    target_id VARCHAR(128) NULL,
    detail JSONB NOT NULL DEFAULT '{}'::jsonb,
    request_id VARCHAR(64) NULL,
    client_ip VARCHAR(64) NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    snapshot_before JSONB NULL,
    snapshot_after JSONB NULL,
    snapshot_before_raw TEXT NULL,
    snapshot_after_raw TEXT NULL
);

CREATE INDEX ix_simmock_audit_logs_created_at
    ON simmock_audit_logs (created_at DESC);
CREATE INDEX ix_simmock_audit_logs_project_created
    ON simmock_audit_logs (project_id, created_at DESC);
CREATE INDEX ix_simmock_audit_logs_actor
    ON simmock_audit_logs (actor_type, actor_id, created_at DESC);
CREATE INDEX ix_simmock_audit_logs_action
    ON simmock_audit_logs (action, created_at DESC);
CREATE INDEX ix_simmock_audit_logs_detail_gin
    ON simmock_audit_logs USING GIN (detail);

CREATE TABLE simmock_system_settings (
    key VARCHAR(128) PRIMARY KEY,
    value_text TEXT NULL,
    value_ciphertext TEXT NULL,
    is_secret BOOLEAN NOT NULL DEFAULT FALSE,
    description VARCHAR(500) NOT NULL DEFAULT '',
    updated_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT ck_simmock_system_settings_secret_slot CHECK (
        (is_secret = FALSE AND value_ciphertext IS NULL)
        OR (is_secret = TRUE AND value_text IS NULL)
    )
);

-- ============================================================================
-- Domain 2: Assets & Dual-Track Environments (7 tables)
-- ============================================================================

CREATE TABLE simmock_environments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    slug VARCHAR(64) NOT NULL,
    name VARCHAR(120) NOT NULL,
    scope VARCHAR(16) NOT NULL CHECK (scope IN ('local', 'server')),
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    variables_json JSONB NOT NULL DEFAULT '[]'::jsonb,
    secrets_ciphertext TEXT NULL,
    canonical_hash CHAR(64) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_environments_project_slug UNIQUE (project_id, slug)
);

CREATE INDEX ix_simmock_environments_variables_gin
    ON simmock_environments USING GIN (variables_json);

CREATE TABLE simmock_directories (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    parent_id UUID NULL REFERENCES simmock_directories(id) ON DELETE CASCADE,
    path VARCHAR(512) NOT NULL,
    name VARCHAR(120) NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    canonical_hash CHAR(64) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_directories_project_path UNIQUE (project_id, path)
);

CREATE INDEX ix_simmock_directories_parent_id
    ON simmock_directories (parent_id);

CREATE TABLE simmock_apis (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    directory_id UUID NULL REFERENCES simmock_directories(id) ON DELETE SET NULL,
    protocol VARCHAR(16) NOT NULL DEFAULT 'http' CHECK (protocol IN ('http', 'graphql', 'sse', 'websocket', 'grpc')),
    method VARCHAR(16) NOT NULL,
    path VARCHAR(512) NOT NULL,
    match_type VARCHAR(24) NOT NULL DEFAULT 'exact' CHECK (match_type IN ('exact', 'template', 'contains', 'regex')),
    priority INTEGER NOT NULL DEFAULT 0,
    sort_order INTEGER NOT NULL DEFAULT 0,
    name VARCHAR(120) NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    pre_steps JSONB NOT NULL DEFAULT '[]'::jsonb,
    post_steps JSONB NOT NULL DEFAULT '[]'::jsonb,
    grpc_spec JSONB NULL,
    assertions JSONB NOT NULL DEFAULT '[]'::jsonb,
    canonical_hash CHAR(64) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_apis_route UNIQUE (project_id, protocol, method, path)
);

CREATE INDEX ix_simmock_apis_directory_id
    ON simmock_apis (directory_id);
CREATE INDEX ix_simmock_apis_route_lookup
    ON simmock_apis (project_id, protocol, method, path);
CREATE INDEX ix_simmock_apis_path_trgm
    ON simmock_apis USING GIN (path gin_trgm_ops);
CREATE INDEX ix_simmock_apis_name_trgm
    ON simmock_apis USING GIN (name gin_trgm_ops);
CREATE INDEX ix_simmock_apis_pre_steps_gin
    ON simmock_apis USING GIN (pre_steps);
CREATE INDEX ix_simmock_apis_post_steps_gin
    ON simmock_apis USING GIN (post_steps);
CREATE INDEX ix_simmock_apis_grpc_spec_gin
    ON simmock_apis USING GIN (grpc_spec);
CREATE INDEX ix_simmock_apis_assertions_gin
    ON simmock_apis USING GIN (assertions);

CREATE TABLE simmock_api_examples (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    api_id UUID NOT NULL REFERENCES simmock_apis(id) ON DELETE CASCADE,
    name VARCHAR(120) NOT NULL DEFAULT '默认响应',
    match_headers JSONB NOT NULL DEFAULT '{}'::jsonb,
    match_query JSONB NOT NULL DEFAULT '{}'::jsonb,
    match_body JSONB NOT NULL DEFAULT '{}'::jsonb,
    match_mode VARCHAR(8) NOT NULL DEFAULT 'all' CHECK (match_mode IN ('all', 'any')),
    match_path_params JSONB NOT NULL DEFAULT '{}'::jsonb,
    pre_steps JSONB NOT NULL DEFAULT '[]'::jsonb,
    status_code INTEGER NOT NULL DEFAULT 200 CHECK (status_code BETWEEN 100 AND 599),
    response_headers JSONB NOT NULL DEFAULT '{}'::jsonb,
    response_body TEXT NOT NULL DEFAULT '',
    response_format VARCHAR(16) NOT NULL DEFAULT 'json',
    asset_refs JSONB NOT NULL DEFAULT '[]'::jsonb,
    response_delay INTEGER NOT NULL DEFAULT 0 CHECK (response_delay >= 0),
    delay_strategy VARCHAR(20) NOT NULL DEFAULT 'none',
    delay_min INTEGER NULL CHECK (delay_min IS NULL OR delay_min >= 0),
    delay_max INTEGER NULL CHECK (delay_max IS NULL OR delay_max >= 0),
    asset_delivery VARCHAR(16) NULL CHECK (asset_delivery IS NULL OR asset_delivery IN ('inline', 'attachment')),
    is_recorded BOOLEAN NOT NULL DEFAULT FALSE,
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    sse_events JSONB NULL,
    ws_rules JSONB NULL,
    latest_version_no INTEGER NOT NULL DEFAULT 0 CHECK (latest_version_no >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_api_examples_api_name UNIQUE (api_id, name)
);

CREATE INDEX ix_simmock_api_examples_api_sort
    ON simmock_api_examples (api_id, sort_order);
CREATE UNIQUE INDEX uq_simmock_api_examples_default_per_api
    ON simmock_api_examples (api_id)
    WHERE is_default = TRUE;
CREATE INDEX ix_simmock_api_examples_match_headers_gin
    ON simmock_api_examples USING GIN (match_headers);
CREATE INDEX ix_simmock_api_examples_match_query_gin
    ON simmock_api_examples USING GIN (match_query);
CREATE INDEX ix_simmock_api_examples_match_body_gin
    ON simmock_api_examples USING GIN (match_body);
CREATE INDEX ix_simmock_api_examples_sse_events_gin
    ON simmock_api_examples USING GIN (sse_events);
CREATE INDEX ix_simmock_api_examples_ws_rules_gin
    ON simmock_api_examples USING GIN (ws_rules);

CREATE TABLE simmock_example_versions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    example_id UUID NOT NULL REFERENCES simmock_api_examples(id) ON DELETE CASCADE,
    version_no INTEGER NOT NULL CHECK (version_no >= 0),
    snapshot JSONB NOT NULL,
    source VARCHAR(24) NOT NULL DEFAULT 'manual' CHECK (source IN ('manual', 'rollback', 'recorded')),
    created_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_example_versions_no UNIQUE (example_id, version_no)
);

CREATE INDEX ix_simmock_example_versions_created_by
    ON simmock_example_versions (created_by);
CREATE INDEX ix_simmock_example_versions_snapshot_gin
    ON simmock_example_versions USING GIN (snapshot);

CREATE TABLE simmock_storage_objects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    source VARCHAR(16) NOT NULL DEFAULT 'local' CHECK (source IN ('local', 's3', 'db')),
    storage_key VARCHAR(500) NULL,
    thumb_key VARCHAR(500) NULL,
    content_bytes BYTEA NULL,
    mime VARCHAR(120) NOT NULL,
    size_bytes BIGINT NOT NULL DEFAULT 0 CHECK (size_bytes >= 0),
    thumb_size_bytes BIGINT NOT NULL DEFAULT 0 CHECK (thumb_size_bytes >= 0),
    sha256 CHAR(64) NOT NULL,
    width INTEGER NULL,
    height INTEGER NULL,
    created_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_storage_objects_source_sha256 UNIQUE (source, sha256)
);

CREATE INDEX ix_simmock_storage_objects_sha256
    ON simmock_storage_objects (sha256);

CREATE TABLE simmock_assets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    asset_key VARCHAR(128) NOT NULL,
    kind VARCHAR(24) NOT NULL DEFAULT 'mock_attachment' CHECK (kind IN ('proto', 'dataset_csv', 'mock_attachment', 'url')),
    name VARCHAR(120) NOT NULL,
    relative_path VARCHAR(512) NOT NULL DEFAULT '',
    mime_type VARCHAR(120) NOT NULL,
    filename VARCHAR(255) NOT NULL,
    sha256 CHAR(64) NOT NULL DEFAULT '',
    size_bytes BIGINT NOT NULL DEFAULT 0 CHECK (size_bytes >= 0),
    object_id UUID NULL REFERENCES simmock_storage_objects(id) ON DELETE SET NULL,
    url VARCHAR(2048) NULL,
    delivery VARCHAR(16) NOT NULL DEFAULT 'attachment' CHECK (delivery IN ('inline', 'attachment')),
    metadata_json JSONB NOT NULL DEFAULT '{}'::jsonb,
    canonical_hash CHAR(64) NOT NULL DEFAULT '',
    created_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_assets_project_key UNIQUE (project_id, asset_key),
    CONSTRAINT uq_simmock_assets_project_name UNIQUE (project_id, name)
);

CREATE INDEX ix_simmock_assets_object_id
    ON simmock_assets (object_id);
CREATE INDEX ix_simmock_assets_project_created
    ON simmock_assets (project_id, created_at, id);
CREATE INDEX ix_simmock_assets_metadata_gin
    ON simmock_assets USING GIN (metadata_json);

-- ============================================================================
-- Domain 3: Data Bank (6 tables)
-- ============================================================================

CREATE TABLE simmock_datasource_presets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name VARCHAR(120) NOT NULL UNIQUE,
    db_type VARCHAR(16) NOT NULL DEFAULT 'mysql' CHECK (db_type IN ('mysql', 'postgres', 'sqlite', 'redis')),
    host VARCHAR(255) NOT NULL DEFAULT '127.0.0.1',
    port INTEGER NULL CHECK (port IS NULL OR port BETWEEN 1 AND 65535),
    database_name VARCHAR(120) NOT NULL DEFAULT '',
    username VARCHAR(120) NOT NULL DEFAULT '',
    secrets_ciphertext TEXT NULL,
    is_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    sort_order INTEGER NOT NULL DEFAULT 0,
    remark VARCHAR(500) NOT NULL DEFAULT '',
    last_test_ok BOOLEAN NOT NULL DEFAULT FALSE,
    last_test_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE simmock_datasource_preset_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    preset_id UUID NOT NULL REFERENCES simmock_datasource_presets(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    is_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    granted_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_datasource_preset_grants UNIQUE (preset_id, project_id)
);

CREATE INDEX ix_simmock_datasource_preset_grants_project_id
    ON simmock_datasource_preset_grants (project_id);

CREATE TABLE simmock_data_sources (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    key VARCHAR(128) NOT NULL,
    name VARCHAR(120) NOT NULL,
    scope VARCHAR(16) NOT NULL DEFAULT 'server' CHECK (scope IN ('local', 'server')),
    managed_by_server BOOLEAN NOT NULL DEFAULT FALSE,
    db_type VARCHAR(16) NOT NULL DEFAULT 'postgres' CHECK (db_type IN ('mysql', 'postgres', 'sqlite', 'redis')),
    host VARCHAR(255) NOT NULL DEFAULT '',
    port INTEGER NULL CHECK (port IS NULL OR port BETWEEN 1 AND 65535),
    database_name VARCHAR(120) NOT NULL DEFAULT '',
    username VARCHAR(120) NOT NULL DEFAULT '',
    secrets_ciphertext TEXT NULL,
    description VARCHAR(500) NOT NULL DEFAULT '',
    preset_id UUID NULL REFERENCES simmock_datasource_presets(id) ON DELETE CASCADE,
    is_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_data_sources_project_key UNIQUE (project_id, key),
    CONSTRAINT uq_simmock_data_sources_project_preset UNIQUE (project_id, preset_id)
);

CREATE INDEX ix_simmock_data_sources_preset_id
    ON simmock_data_sources (preset_id);

CREATE TABLE simmock_datasource_user_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    preset_id UUID NOT NULL REFERENCES simmock_datasource_presets(id) ON DELETE CASCADE,
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_datasource_user_grants_triple UNIQUE (preset_id, project_id, user_id)
);

CREATE INDEX ix_simmock_datasource_user_grants_project_id
    ON simmock_datasource_user_grants (project_id);
CREATE INDEX ix_simmock_datasource_user_grants_user_id
    ON simmock_datasource_user_grants (user_id);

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

CREATE TABLE simmock_bank_variables (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    key VARCHAR(128) NOT NULL,
    name VARCHAR(120) NOT NULL,
    value TEXT NULL,
    secrets_ciphertext TEXT NULL,
    is_secret BOOLEAN NOT NULL DEFAULT FALSE,
    source VARCHAR(24) NOT NULL DEFAULT 'manual',
    description VARCHAR(500) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    set_id UUID NOT NULL REFERENCES simmock_bank_variable_sets(id) ON DELETE CASCADE,
    CONSTRAINT ck_simmock_bank_variables_secret_slot CHECK (
        (is_secret = FALSE AND secrets_ciphertext IS NULL)
        OR (is_secret = TRUE AND value IS NULL)
    ),
    CONSTRAINT uq_simmock_bank_variables_set_name UNIQUE (set_id, name),
    CONSTRAINT uq_simmock_bank_variables_set_key UNIQUE (set_id, key)
);

CREATE INDEX ix_simmock_bank_variables_project_id
    ON simmock_bank_variables (project_id);

CREATE TABLE simmock_bank_operations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    key VARCHAR(128) NOT NULL,
    name VARCHAR(120) NOT NULL,
    op_type VARCHAR(24) NOT NULL CHECK (op_type IN ('db_query', 'redis_cmd', 'http_call')),
    datasource_id UUID NULL REFERENCES simmock_data_sources(id) ON DELETE SET NULL,
    sql_text TEXT NULL,
    redis_command VARCHAR(64) NULL,
    redis_args JSONB NULL,
    http_config JSONB NULL,
    capture_rules JSONB NOT NULL DEFAULT '[]'::jsonb,
    timeout_ms INTEGER NOT NULL DEFAULT 5000 CHECK (timeout_ms > 0),
    max_rows INTEGER NOT NULL DEFAULT 100 CHECK (max_rows > 0),
    is_write BOOLEAN NOT NULL DEFAULT FALSE,
    description VARCHAR(500) NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    set_id UUID NOT NULL REFERENCES simmock_bank_variable_sets(id) ON DELETE CASCADE,
    personal_datasource_id UUID NULL,
    CONSTRAINT ck_simmock_bank_operations_datasource_scope CHECK (
        (op_type = 'http_call' AND datasource_id IS NULL AND personal_datasource_id IS NULL)
        OR (op_type IN ('db_query', 'redis_cmd') AND project_id IS NOT NULL AND personal_datasource_id IS NULL)
        OR (op_type IN ('db_query', 'redis_cmd') AND project_id IS NULL AND datasource_id IS NULL AND personal_datasource_id IS NOT NULL)
    )
);

CREATE INDEX ix_simmock_bank_operations_datasource_id
    ON simmock_bank_operations (datasource_id);
CREATE INDEX ix_simmock_bank_operations_capture_rules_gin
    ON simmock_bank_operations USING GIN (capture_rules);
CREATE INDEX ix_simmock_bank_operations_http_config_gin
    ON simmock_bank_operations USING GIN (http_config);
CREATE UNIQUE INDEX uq_simmock_bank_operations_set_key
    ON simmock_bank_operations (set_id, key);
CREATE INDEX ix_simmock_bank_operations_personal_datasource_id
    ON simmock_bank_operations (personal_datasource_id)
    WHERE personal_datasource_id IS NOT NULL;

CREATE OR REPLACE FUNCTION simmock_enforce_bank_set_project_match()
RETURNS TRIGGER
LANGUAGE plpgsql
AS $$
DECLARE
    v_set_project_id UUID;
    v_set_owner_user_id UUID;
BEGIN
    SELECT s.project_id, s.owner_user_id
    INTO v_set_project_id, v_set_owner_user_id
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

    IF v_set_project_id IS NULL AND TG_TABLE_NAME = 'simmock_bank_operations' THEN
        IF NEW.personal_datasource_id IS NOT NULL THEN
            PERFORM 1
            FROM simmock_personal_data_sources ds
            WHERE ds.id = NEW.personal_datasource_id
              AND ds.owner_user_id = v_set_owner_user_id;

            IF NOT FOUND THEN
                RAISE EXCEPTION 'Personal datasource % must belong to variable set owner %',
                    NEW.personal_datasource_id, v_set_owner_user_id
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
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
    BEFORE INSERT OR UPDATE OF project_id, set_id, personal_datasource_id
    ON simmock_bank_operations
    FOR EACH ROW
    EXECUTE FUNCTION simmock_enforce_bank_set_project_match();

-- ============================================================================
-- Domain 4: Sync & Personal Space (5 tables)
-- ============================================================================

CREATE TABLE simmock_sync_revisions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    entity_kind VARCHAR(24) NOT NULL CHECK (entity_kind IN ('directory', 'api', 'environment', 'bank_ds', 'bank_set', 'asset')),
    entity_key TEXT NOT NULL,
    canonical_hash CHAR(64) NOT NULL,
    revision_no BIGINT NOT NULL DEFAULT 1 CHECK (revision_no >= 1),
    updated_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_sync_revisions_entity UNIQUE (project_id, entity_kind, entity_key)
);

CREATE INDEX ix_simmock_sync_revisions_project_updated
    ON simmock_sync_revisions (project_id, updated_at DESC);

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
    entity_kind VARCHAR(24) NOT NULL CHECK (entity_kind IN ('request', 'environment', 'bank_ds', 'bank_set')),
    entity_key TEXT NOT NULL,
    canonical_hash CHAR(64) NOT NULL,
    revision_no BIGINT NOT NULL DEFAULT 1 CHECK (revision_no >= 1),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    deleted_at TIMESTAMPTZ NULL,
    seq BIGINT,
    CONSTRAINT uq_simmock_personal_sync_revisions_entity UNIQUE (owner_user_id, entity_kind, entity_key)
);

CREATE INDEX ix_simmock_personal_sync_revisions_owner_updated
    ON simmock_personal_sync_revisions (owner_user_id, updated_at DESC);
CREATE INDEX ix_simmock_personal_sync_revisions_owner_seq
    ON simmock_personal_sync_revisions (owner_user_id, seq DESC);

-- ============================================================================
-- Domain 5: Request Logs (1 partitioned table + partition maintenance function)
-- ============================================================================

CREATE TABLE simmock_request_logs (
    id UUID NOT NULL DEFAULT gen_random_uuid(),
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE SET NULL,
    api_id UUID NULL REFERENCES simmock_apis(id) ON DELETE SET NULL,
    example_id UUID NULL REFERENCES simmock_api_examples(id) ON DELETE SET NULL,
    protocol VARCHAR(16) NOT NULL DEFAULT 'http',
    api_name VARCHAR(200) NULL,
    example_name VARCHAR(120) NULL,
    request_method VARCHAR(16) NULL,
    request_path VARCHAR(512) NULL,
    request_headers JSONB NULL,
    request_query JSONB NULL,
    request_body TEXT NULL,
    response_status INTEGER NULL,
    response_headers JSONB NULL,
    response_body TEXT NULL,
    response_body_raw TEXT NULL,
    match_diagnostics JSONB NULL,
    ai_step_id UUID NULL,
    ai_actor VARCHAR(64) NULL,
    latency_ms INTEGER NULL,
    delay_ms INTEGER NULL,
    total_ms INTEGER NULL,
    client_ip VARCHAR(64) NULL,
    matched_rule VARCHAR(120) NULL,
    steps_detail JSONB NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (id, created_at)
) PARTITION BY RANGE (created_at);

CREATE TABLE simmock_request_logs_default
    PARTITION OF simmock_request_logs DEFAULT;

CREATE INDEX ix_simmock_request_logs_project_created
    ON simmock_request_logs (project_id, created_at DESC);
CREATE INDEX ix_simmock_request_logs_api_created
    ON simmock_request_logs (api_id, created_at DESC, example_id);
CREATE INDEX ix_simmock_request_logs_req_headers_gin
    ON simmock_request_logs USING GIN (request_headers);
CREATE INDEX ix_simmock_request_logs_req_query_gin
    ON simmock_request_logs USING GIN (request_query);
CREATE INDEX ix_simmock_request_logs_match_diag_gin
    ON simmock_request_logs USING GIN (match_diagnostics);

-- ============================================================================
-- Domain 6: AI Workflow Engine (19 tables)
-- ============================================================================

CREATE TABLE simmock_ai_configs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    scope VARCHAR(20) NOT NULL DEFAULT 'system' CHECK (scope IN ('system', 'personal')),
    owner_user_id UUID NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    name VARCHAR(120) NOT NULL,
    base_url VARCHAR(500) NOT NULL,
    api_key_ciphertext TEXT NULL,
    model VARCHAR(120) NOT NULL,
    timeout_s INTEGER NOT NULL DEFAULT 180 CHECK (timeout_s > 0),
    max_tokens INTEGER NULL,
    context_window INTEGER NULL,
    probe_mode VARCHAR(16) NOT NULL DEFAULT 'auto',
    api_format VARCHAR(24) NOT NULL DEFAULT 'openai_chat',
    proxy_url VARCHAR(500) NULL,
    is_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    thinking_meta JSONB NULL,
    input_price_per_1m NUMERIC(12, 6) NULL,
    output_price_per_1m NUMERIC(12, 6) NULL,
    remark VARCHAR(500) NOT NULL DEFAULT '',
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    default_all BOOLEAN NOT NULL DEFAULT FALSE,
    supports_vision BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_configs_scope_owner
    ON simmock_ai_configs (scope, owner_user_id);
CREATE INDEX ix_simmock_ai_configs_thinking_meta_gin
    ON simmock_ai_configs USING GIN (thinking_meta);

CREATE TABLE simmock_ai_config_user_prefs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    system_config_id UUID NOT NULL REFERENCES simmock_ai_configs(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    is_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_ai_config_user_prefs_pair UNIQUE (system_config_id, user_id)
);

CREATE INDEX ix_simmock_ai_config_user_prefs_user_id
    ON simmock_ai_config_user_prefs (user_id);

CREATE TABLE simmock_ai_config_user_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    system_config_id UUID NOT NULL REFERENCES simmock_ai_configs(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    granted_by UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_ai_config_user_grants_pair UNIQUE (system_config_id, user_id)
);

CREATE INDEX ix_simmock_ai_config_user_grants_user_id
    ON simmock_ai_config_user_grants (user_id);

CREATE TABLE simmock_user_ai_permissions (
    user_id UUID PRIMARY KEY REFERENCES simmock_users(id) ON DELETE CASCADE,
    allow_create BOOLEAN NOT NULL DEFAULT FALSE,
    allow_update BOOLEAN NOT NULL DEFAULT FALSE,
    allow_delete BOOLEAN NOT NULL DEFAULT FALSE,
    allow_datasource_query BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE simmock_ai_conversations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    user_id UUID NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    scope VARCHAR(20) NOT NULL DEFAULT 'project' CHECK (scope IN ('project', 'global')),
    kind VARCHAR(24) NOT NULL DEFAULT 'template',
    title VARCHAR(200) NOT NULL,
    selected_config_id UUID NULL REFERENCES simmock_ai_configs(id) ON DELETE SET NULL,
    op_id UUID NULL REFERENCES simmock_bank_operations(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_conversations_project_user
    ON simmock_ai_conversations (project_id, user_id, updated_at DESC);

CREATE TABLE simmock_ai_messages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    conversation_id UUID NOT NULL REFERENCES simmock_ai_conversations(id) ON DELETE CASCADE,
    role VARCHAR(20) NOT NULL,
    content TEXT NOT NULL,
    meta JSONB NULL,
    context JSONB NULL,
    ai_config_id UUID NULL REFERENCES simmock_ai_configs(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_messages_conv_created
    ON simmock_ai_messages (conversation_id, created_at);
CREATE INDEX ix_simmock_ai_messages_meta_gin
    ON simmock_ai_messages USING GIN (meta);
CREATE INDEX ix_simmock_ai_messages_context_gin
    ON simmock_ai_messages USING GIN (context);

CREATE TABLE simmock_ai_capability_grants (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    conversation_id UUID NOT NULL REFERENCES simmock_ai_conversations(id) ON DELETE CASCADE,
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    capability VARCHAR(64) NOT NULL,
    action VARCHAR(20) NOT NULL CHECK (action IN ('create', 'update')),
    scope_key CHAR(64) NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_capability_grants_user_conv
    ON simmock_ai_capability_grants (user_id, conversation_id);

CREATE TABLE simmock_ai_actions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    conversation_id UUID NULL REFERENCES simmock_ai_conversations(id) ON DELETE SET NULL,
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE SET NULL,
    capability VARCHAR(64) NOT NULL,
    action_type VARCHAR(32) NOT NULL CHECK (action_type IN ('grant', 'proposal', 'confirm_request', 'applied', 'undone', 'error')),
    status VARCHAR(24) NOT NULL,
    target_type VARCHAR(32) NOT NULL,
    target_id UUID NULL,
    payload_digest CHAR(64) NOT NULL DEFAULT '',
    payload JSONB NULL,
    snapshot_before JSONB NULL,
    snapshot_after JSONB NULL,
    applied_at TIMESTAMPTZ NULL,
    undone_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    actor_type VARCHAR(24) NOT NULL DEFAULT 'user',
    project_token_id UUID NULL REFERENCES simmock_project_tokens(id) ON DELETE SET NULL,
    mcp_session_id VARCHAR(64) NULL,
    CONSTRAINT ck_simmock_ai_actions_actor_type CHECK (actor_type IN ('user', 'project_token')),
    CONSTRAINT ck_simmock_ai_actions_actor CHECK (
        (actor_type = 'user' AND user_id IS NOT NULL)
        OR actor_type = 'project_token'
    )
);

CREATE INDEX ix_simmock_ai_actions_user_project
    ON simmock_ai_actions (user_id, project_id, created_at DESC);
CREATE INDEX ix_simmock_ai_actions_conv_target
    ON simmock_ai_actions (conversation_id, target_type, target_id);
CREATE INDEX ix_simmock_ai_actions_payload_digest
    ON simmock_ai_actions (payload_digest);
CREATE INDEX ix_simmock_ai_actions_payload_gin
    ON simmock_ai_actions USING GIN (payload);
CREATE INDEX ix_simmock_ai_actions_project_token
    ON simmock_ai_actions (project_token_id, project_id, created_at DESC);

CREATE TABLE simmock_ai_usage (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE SET NULL,
    user_id UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    ai_config_id UUID NULL REFERENCES simmock_ai_configs(id) ON DELETE SET NULL,
    model VARCHAR(120) NOT NULL DEFAULT '',
    prompt_tokens INTEGER NOT NULL DEFAULT 0,
    completion_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd NUMERIC(12, 6) NULL,
    purpose VARCHAR(32) NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_usage_project_created
    ON simmock_ai_usage (project_id, created_at DESC);
CREATE INDEX ix_simmock_ai_usage_user_created
    ON simmock_ai_usage (user_id, created_at DESC);

CREATE TABLE simmock_ai_images (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    conversation_id UUID NULL REFERENCES simmock_ai_conversations(id) ON DELETE SET NULL,
    message_id UUID NULL REFERENCES simmock_ai_messages(id) ON DELETE SET NULL,
    object_id UUID NOT NULL REFERENCES simmock_storage_objects(id) ON DELETE RESTRICT,
    thumb_object_id UUID NULL REFERENCES simmock_storage_objects(id) ON DELETE SET NULL,
    expires_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_images_user_id
    ON simmock_ai_images (user_id);
CREATE INDEX ix_simmock_ai_images_expires_at
    ON simmock_ai_images (expires_at);

CREATE TABLE simmock_ai_workflow_tasks (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    conversation_id UUID NULL REFERENCES simmock_ai_conversations(id) ON DELETE SET NULL,
    project_id UUID NULL REFERENCES simmock_projects(id) ON DELETE SET NULL,
    request_text TEXT NOT NULL,
    context_json JSONB NULL,
    goal VARCHAR(1000) NOT NULL,
    summary VARCHAR(2000) NOT NULL DEFAULT '',
    plan_json JSONB NOT NULL,
    plan_version INTEGER NOT NULL DEFAULT 1,
    status VARCHAR(32) NOT NULL DEFAULT 'draft',
    cancel_requested BOOLEAN NOT NULL DEFAULT FALSE,
    pause_requested BOOLEAN NOT NULL DEFAULT FALSE,
    lease_owner VARCHAR(100) NULL,
    lease_expires_at TIMESTAMPTZ NULL,
    lease_token VARCHAR(64) NULL,
    crash_count INTEGER NOT NULL DEFAULT 0,
    last_error_code VARCHAR(80) NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    proposed_plan_json JSONB NULL,
    proposed_revision INTEGER NULL,
    replan_feedback TEXT NULL,
    replan_error_json JSONB NULL,
    replan_target_key VARCHAR(48) NULL,
    completed_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_workflow_tasks_user_status_updated
    ON simmock_ai_workflow_tasks (user_id, status, updated_at DESC);
CREATE INDEX ix_simmock_ai_workflow_tasks_plan_gin
    ON simmock_ai_workflow_tasks USING GIN (plan_json);
CREATE INDEX ix_simmock_ai_workflow_tasks_context_gin
    ON simmock_ai_workflow_tasks USING GIN (context_json);

CREATE TABLE simmock_ai_workflow_steps (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    task_id UUID NOT NULL REFERENCES simmock_ai_workflow_tasks(id) ON DELETE CASCADE,
    step_key VARCHAR(48) NOT NULL,
    tool_name VARCHAR(120) NOT NULL,
    input_json JSONB NOT NULL,
    dependency_keys JSONB NOT NULL DEFAULT '[]'::jsonb,
    status VARCHAR(32) NOT NULL DEFAULT 'pending',
    approval_digest CHAR(64) NULL,
    approved_at TIMESTAMPTZ NULL,
    output_json JSONB NULL,
    error_code VARCHAR(80) NULL,
    error_detail JSONB NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    idempotency_key VARCHAR(96) NOT NULL UNIQUE,
    lease_owner VARCHAR(100) NULL,
    lease_expires_at TIMESTAMPTZ NULL,
    lease_token VARCHAR(64) NULL,
    crash_count INTEGER NOT NULL DEFAULT 0,
    impact_digest CHAR(64) NULL,
    body_text TEXT NULL,
    started_at TIMESTAMPTZ NULL,
    finished_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_ai_workflow_steps_task_step UNIQUE (task_id, step_key)
);

CREATE INDEX ix_simmock_ai_workflow_steps_claim
    ON simmock_ai_workflow_steps (task_id, status, lease_expires_at);
CREATE INDEX ix_simmock_ai_workflow_steps_input_gin
    ON simmock_ai_workflow_steps USING GIN (input_json);
CREATE INDEX ix_simmock_ai_workflow_steps_output_gin
    ON simmock_ai_workflow_steps USING GIN (output_json);

CREATE TABLE simmock_ai_workflow_plan_history (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    task_id UUID NOT NULL REFERENCES simmock_ai_workflow_tasks(id) ON DELETE CASCADE,
    plan_version INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    plan_json JSONB NOT NULL,
    reason TEXT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_workflow_plan_history_task
    ON simmock_ai_workflow_plan_history (task_id, plan_version);
CREATE INDEX ix_simmock_ai_workflow_plan_history_plan_gin
    ON simmock_ai_workflow_plan_history USING GIN (plan_json);

CREATE TABLE simmock_ai_workflow_approval_records (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    task_id UUID NULL REFERENCES simmock_ai_workflow_tasks(id) ON DELETE SET NULL,
    step_key VARCHAR(48) NOT NULL,
    effect_ordinal INTEGER NOT NULL DEFAULT 0,
    approval_digest CHAR(64) NOT NULL,
    input_digest CHAR(64) NOT NULL,
    preview_digest CHAR(64) NOT NULL,
    target_snapshot_digest CHAR(64) NOT NULL,
    permission_snapshot_digest CHAR(64) NOT NULL,
    plan_revision INTEGER NOT NULL,
    approved_by UUID NOT NULL REFERENCES simmock_users(id) ON DELETE RESTRICT,
    approved_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_workflow_approval_slot
    ON simmock_ai_workflow_approval_records (task_id, step_key, effect_ordinal);

CREATE TABLE simmock_ai_workflow_effect_scopes (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES simmock_users(id) ON DELETE CASCADE,
    effect_scope_key VARCHAR(64) NOT NULL,
    -- Plain pointer without FK to avoid circular dependency with simmock_ai_workflow_effects
    active_effect_id UUID NULL,
    epoch INTEGER NOT NULL DEFAULT 0,
    state_version INTEGER NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_ai_workflow_effect_scope UNIQUE (user_id, effect_scope_key)
);

CREATE TABLE simmock_ai_workflow_effects (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    effect_identity VARCHAR(64) NOT NULL UNIQUE,
    task_id UUID NULL REFERENCES simmock_ai_workflow_tasks(id) ON DELETE SET NULL,
    step_key VARCHAR(48) NOT NULL,
    effect_ordinal INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 0,
    tool_name VARCHAR(120) NULL,
    input_digest CHAR(64) NOT NULL,
    state VARCHAR(32) NOT NULL DEFAULT 'prepared',
    attempt_no INTEGER NOT NULL DEFAULT 0,
    scope_epoch INTEGER NOT NULL DEFAULT 0,
    dispatch_owner_token VARCHAR(64) NULL,
    external_deadline_at TIMESTAMPTZ NULL,
    reconcile_kind VARCHAR(32) NULL,
    approval_record_id UUID NULL REFERENCES simmock_ai_workflow_approval_records(id) ON DELETE SET NULL,
    effect_scope_key VARCHAR(64) NOT NULL,
    user_id UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    conversation_id UUID NULL REFERENCES simmock_ai_conversations(id) ON DELETE SET NULL,
    dispatched_at TIMESTAMPTZ NULL,
    finished_at TIMESTAMPTZ NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_ai_workflow_effects_scope_state
    ON simmock_ai_workflow_effects (user_id, effect_scope_key, state);
CREATE INDEX ix_simmock_ai_workflow_effects_slot
    ON simmock_ai_workflow_effects (task_id, step_key, effect_ordinal, generation);

CREATE TABLE simmock_ai_workflow_effect_generations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    task_id UUID NULL REFERENCES simmock_ai_workflow_tasks(id) ON DELETE SET NULL,
    step_key VARCHAR(48) NOT NULL,
    effect_ordinal INTEGER NOT NULL DEFAULT 0,
    from_generation INTEGER NOT NULL,
    token VARCHAR(64) NOT NULL UNIQUE,
    approval_record_id UUID NULL REFERENCES simmock_ai_workflow_approval_records(id) ON DELETE SET NULL,
    confirmation_digest CHAR(64) NOT NULL,
    reason VARCHAR(32) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT uq_simmock_ai_workflow_effect_gen_slot UNIQUE (task_id, step_key, effect_ordinal, from_generation)
);

CREATE TABLE simmock_confirm_token_bindings (
    token_digest CHAR(64) PRIMARY KEY,
    versions_json JSONB NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX ix_simmock_confirm_token_bindings_expires_at
    ON simmock_confirm_token_bindings (expires_at);
CREATE INDEX ix_simmock_confirm_token_bindings_versions_gin
    ON simmock_confirm_token_bindings USING GIN (versions_json);

CREATE TABLE simmock_confirm_token_uses (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    token VARCHAR(200) NOT NULL UNIQUE,
    consumed_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_confirm_token_uses_consumed_at
    ON simmock_confirm_token_uses (consumed_at);

-- ============================================================================
-- Partition Maintenance Helper (Concurrent-safe via pg_try_advisory_lock)
-- ============================================================================

CREATE OR REPLACE FUNCTION simmock_ensure_monthly_partition(
    p_parent_table TEXT,
    p_target_month DATE
) RETURNS TEXT
LANGUAGE plpgsql
AS $$
DECLARE
    v_month_start DATE;
    v_month_end DATE;
    v_partition_name TEXT;
    v_lock_key BIGINT;
    v_locked BOOLEAN := FALSE;
    v_from_ts TIMESTAMPTZ;
    v_to_ts TIMESTAMPTZ;
    v_attempt INTEGER;
BEGIN
    IF p_parent_table IS NULL OR p_parent_table NOT IN ('simmock_request_logs') THEN
        RAISE EXCEPTION 'Unsupported partitioned table: %', COALESCE(p_parent_table, '<NULL>')
            USING ERRCODE = 'invalid_parameter_value';
    END IF;

    IF p_target_month IS NULL THEN
        RAISE EXCEPTION 'Target month must not be NULL'
            USING ERRCODE = 'null_value_not_allowed';
    END IF;

    v_month_start := date_trunc('month', p_target_month)::date;
    v_month_end := (v_month_start + INTERVAL '1 month')::date;
    v_partition_name := p_parent_table || '_p' || to_char(v_month_start, 'YYYYMM');
    v_lock_key := hashtext('simmock_part:' || p_parent_table || ':' || to_char(v_month_start, 'YYYYMM'))::bigint;

    v_locked := pg_try_advisory_lock(v_lock_key);
    IF NOT v_locked THEN
        FOR v_attempt IN 1..50 LOOP
            IF to_regclass(format('%I', v_partition_name)) IS NOT NULL THEN
                RETURN v_partition_name;
            END IF;
            PERFORM pg_sleep(0.02);
            v_locked := pg_try_advisory_lock(v_lock_key);
            EXIT WHEN v_locked;
        END LOOP;

        IF NOT v_locked THEN
            IF to_regclass(format('%I', v_partition_name)) IS NOT NULL THEN
                RETURN v_partition_name;
            END IF;
            RAISE EXCEPTION 'Could not acquire partition advisory lock for %', v_partition_name;
        END IF;
    END IF;

    BEGIN
        IF to_regclass(format('%I', v_partition_name)) IS NULL THEN
            v_from_ts := v_month_start::timestamp AT TIME ZONE 'UTC';
            v_to_ts := v_month_end::timestamp AT TIME ZONE 'UTC';
            EXECUTE format(
                'CREATE TABLE IF NOT EXISTS %I PARTITION OF %I FOR VALUES FROM (%L) TO (%L)',
                v_partition_name,
                p_parent_table,
                v_from_ts,
                v_to_ts
            );
        END IF;
    EXCEPTION
        WHEN OTHERS THEN
            IF v_locked THEN
                PERFORM pg_advisory_unlock(v_lock_key);
            END IF;
            RAISE;
    END;

    IF v_locked THEN
        PERFORM pg_advisory_unlock(v_lock_key);
    END IF;

    RETURN v_partition_name;
END;
$$;

-- ============================================================================
-- Collaboration Comments & Comment Image Attachments
-- ============================================================================

CREATE TABLE simmock_comments (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    project_id UUID NOT NULL REFERENCES simmock_projects(id) ON DELETE CASCADE,
    api_id UUID NULL REFERENCES simmock_apis(id) ON DELETE CASCADE,
    example_id UUID NULL REFERENCES simmock_api_examples(id) ON DELETE CASCADE,
    user_id UUID NULL REFERENCES simmock_users(id) ON DELETE SET NULL,
    body TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_comments_scope_created
    ON simmock_comments (project_id, api_id, example_id, created_at);

CREATE TABLE simmock_comment_images (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    comment_id UUID NOT NULL REFERENCES simmock_comments(id) ON DELETE CASCADE,
    storage_object_id UUID NOT NULL REFERENCES simmock_storage_objects(id) ON DELETE RESTRICT,
    filename VARCHAR(255) NOT NULL DEFAULT '',
    mime_type VARCHAR(120) NOT NULL,
    size_bytes BIGINT NOT NULL DEFAULT 0 CHECK (size_bytes >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX ix_simmock_comment_images_comment_id
    ON simmock_comment_images (comment_id);
