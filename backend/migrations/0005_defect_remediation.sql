-- P0-3: encrypted raw audit snapshots for secret-safe restoration
ALTER TABLE simmock_audit_logs
    ADD COLUMN IF NOT EXISTS snapshot_before_raw TEXT NULL,
    ADD COLUMN IF NOT EXISTS snapshot_after_raw TEXT NULL;

CREATE INDEX IF NOT EXISTS ix_simmock_audit_logs_created_at
    ON simmock_audit_logs (created_at DESC);

-- P0-7: widen sync revision entity_key so max-length API/directory paths (512 chars) never overflow VARCHAR(512)
ALTER TABLE simmock_sync_revisions
    ALTER COLUMN entity_key TYPE TEXT;

-- P2-10: normalize any duplicate default examples per API, then enforce partial unique index
WITH ranked_defaults AS (
    SELECT
        id,
        ROW_NUMBER() OVER (
            PARTITION BY api_id
            ORDER BY updated_at DESC, created_at DESC, id DESC
        ) AS rn
    FROM simmock_api_examples
    WHERE is_default = TRUE
)
UPDATE simmock_api_examples e
SET is_default = FALSE
FROM ranked_defaults r
WHERE e.id = r.id
  AND r.rn > 1;

CREATE UNIQUE INDEX IF NOT EXISTS uq_simmock_api_examples_default_per_api
    ON simmock_api_examples (api_id)
    WHERE is_default = TRUE;
