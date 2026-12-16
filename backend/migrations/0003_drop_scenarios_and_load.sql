-- ============================================================================
-- Decommission Scenarios, Load Plans, Load Reports & Scenario-Scoped Bank Vars
-- ============================================================================

DELETE FROM simmock_bank_variables
WHERE scope = 'scenario' OR scenario_id IS NOT NULL;

DELETE FROM simmock_sync_revisions
WHERE entity_kind IN ('scenario', 'load_plan');

DROP INDEX IF EXISTS uq_simmock_bank_variables_scenario;
DROP INDEX IF EXISTS ix_simmock_bank_variables_scenario_id;
DROP INDEX IF EXISTS uq_simmock_bank_variables_global;

ALTER TABLE simmock_bank_variables
    DROP CONSTRAINT IF EXISTS fk_simmock_bank_variables_scenario;
ALTER TABLE simmock_bank_variables
    DROP CONSTRAINT IF EXISTS ck_simmock_bank_variables_scope_refs;
ALTER TABLE simmock_bank_variables
    DROP CONSTRAINT IF EXISTS simmock_bank_variables_scope_check;
ALTER TABLE simmock_bank_variables
    DROP COLUMN IF EXISTS scenario_id;

ALTER TABLE simmock_bank_variables
    ADD CONSTRAINT simmock_bank_variables_scope_check
    CHECK (scope IN ('global', 'api'));

ALTER TABLE simmock_bank_variables
    ADD CONSTRAINT ck_simmock_bank_variables_scope_refs CHECK (
        (scope = 'global' AND api_id IS NULL)
        OR (scope = 'api' AND api_id IS NOT NULL)
    );

CREATE UNIQUE INDEX uq_simmock_bank_variables_global
    ON simmock_bank_variables (project_id, name)
    WHERE scope = 'global' AND api_id IS NULL;

ALTER TABLE simmock_sync_revisions
    DROP CONSTRAINT IF EXISTS simmock_sync_revisions_entity_kind_check;

ALTER TABLE simmock_sync_revisions
    ADD CONSTRAINT simmock_sync_revisions_entity_kind_check
    CHECK (entity_kind IN ('directory', 'api', 'environment', 'bank', 'asset'));

DROP TABLE IF EXISTS simmock_load_reports CASCADE;
DROP TABLE IF EXISTS simmock_load_plans CASCADE;
DROP TABLE IF EXISTS simmock_scenarios CASCADE;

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
