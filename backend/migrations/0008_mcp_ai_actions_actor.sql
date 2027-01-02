-- Allow ProjectToken (smp_) and MCP session actors inside `simmock_ai_actions`
-- while keeping all existing Web user rows backward-compatible.

ALTER TABLE simmock_ai_actions
    ALTER COLUMN user_id DROP NOT NULL;

ALTER TABLE simmock_ai_actions
    ADD COLUMN IF NOT EXISTS actor_type VARCHAR(24) NOT NULL DEFAULT 'user';

ALTER TABLE simmock_ai_actions
    ADD COLUMN IF NOT EXISTS project_token_id UUID NULL
        REFERENCES simmock_project_tokens(id) ON DELETE SET NULL;

ALTER TABLE simmock_ai_actions
    ADD COLUMN IF NOT EXISTS mcp_session_id VARCHAR(64) NULL;

ALTER TABLE simmock_ai_actions
    ADD CONSTRAINT ck_simmock_ai_actions_actor_type
        CHECK (actor_type IN ('user', 'project_token'));

ALTER TABLE simmock_ai_actions
    ADD CONSTRAINT ck_simmock_ai_actions_actor
        CHECK (
            (actor_type = 'user' AND user_id IS NOT NULL)
            OR actor_type = 'project_token'
        );

CREATE INDEX IF NOT EXISTS ix_simmock_ai_actions_project_token
    ON simmock_ai_actions (project_token_id, project_id, created_at DESC);
