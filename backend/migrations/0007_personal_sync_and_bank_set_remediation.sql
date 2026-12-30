-- ============================================================================
-- Personal Sync Incremental/Tombstone & Bank Variable Set Remediation
-- Runs inside SQLx migration transaction. Synced 1:1 with simmock_schema.sql.
-- ============================================================================

-- 1. Drop legacy project-wide operation key uniqueness (allow same key across sets;
--    keep uq_simmock_bank_operations_set_key for uniqueness within a set).
ALTER TABLE simmock_bank_operations
    DROP CONSTRAINT IF EXISTS uq_simmock_bank_operations_project_key;
DROP INDEX IF EXISTS uq_simmock_bank_operations_project_key;

-- 2. Deduplicate duplicate (set_id, key) rows in simmock_bank_variables, then enforce uniqueness.
DO $$
DECLARE
    r RECORD;
    v_seq INTEGER;
    v_suffix TEXT;
    v_candidate VARCHAR(128);
BEGIN
    FOR r IN
        SELECT id, set_id, key, rn
        FROM (
            SELECT
                id,
                set_id,
                key,
                ROW_NUMBER() OVER (
                    PARTITION BY set_id, key
                    ORDER BY created_at ASC, id ASC
                ) AS rn
            FROM simmock_bank_variables
        ) ranked
        WHERE rn > 1
        ORDER BY set_id, key, rn
    LOOP
        v_seq := r.rn;
        LOOP
            v_suffix := '_k' || v_seq::text;
            v_candidate := left(r.key, 128 - char_length(v_suffix)) || v_suffix;
            EXIT WHEN NOT EXISTS (
                SELECT 1
                FROM simmock_bank_variables x
                WHERE x.set_id = r.set_id
                  AND x.key = v_candidate
                  AND x.id <> r.id
            );
            v_seq := v_seq + 1;
        END LOOP;

        UPDATE simmock_bank_variables
        SET key = v_candidate
        WHERE id = r.id;

        RAISE WARNING 'Renamed colliding bank variable key % (set %) from "%" to "%"',
            r.id, r.set_id, r.key, v_candidate;
    END LOOP;
END;
$$;

ALTER TABLE simmock_bank_variables
    DROP CONSTRAINT IF EXISTS uq_simmock_bank_variables_set_key;
ALTER TABLE simmock_bank_variables
    ADD CONSTRAINT uq_simmock_bank_variables_set_key UNIQUE (set_id, key);

-- 3. Strengthen set ownership trigger to also guard personal_datasource_id ownership.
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

DROP TRIGGER IF EXISTS trg_simmock_bank_operations_set_project_match ON simmock_bank_operations;
CREATE TRIGGER trg_simmock_bank_operations_set_project_match
    BEFORE INSERT OR UPDATE OF project_id, set_id, personal_datasource_id
    ON simmock_bank_operations
    FOR EACH ROW
    EXECUTE FUNCTION simmock_enforce_bank_set_project_match();

DELETE FROM simmock_personal_sync_revisions
WHERE entity_kind NOT IN ('request', 'environment', 'bank_ds', 'bank_set');

ALTER TABLE simmock_personal_sync_revisions
    DROP CONSTRAINT IF EXISTS simmock_personal_sync_revisions_entity_kind_check;
ALTER TABLE simmock_personal_sync_revisions
    ADD CONSTRAINT simmock_personal_sync_revisions_entity_kind_check
    CHECK (entity_kind IN ('request', 'environment', 'bank_ds', 'bank_set'));

-- 4. Upgrade simmock_personal_sync_revisions with tombstones, monotonic seq, and valid entity_kind CHECK.
ALTER TABLE simmock_personal_sync_revisions
    ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ NULL,
    ADD COLUMN IF NOT EXISTS seq BIGINT;

WITH ranked AS (
    SELECT
        id,
        ROW_NUMBER() OVER (
            PARTITION BY owner_user_id
            ORDER BY updated_at ASC, id ASC
        ) AS rn
    FROM simmock_personal_sync_revisions
    WHERE seq IS NULL
)
UPDATE simmock_personal_sync_revisions r
SET seq = ranked.rn
FROM ranked
WHERE r.id = ranked.id;

CREATE INDEX IF NOT EXISTS ix_simmock_personal_sync_revisions_owner_seq
    ON simmock_personal_sync_revisions (owner_user_id, seq DESC);
