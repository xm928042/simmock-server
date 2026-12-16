ALTER TABLE simmock_audit_logs
    ADD COLUMN IF NOT EXISTS snapshot_before JSONB NULL,
    ADD COLUMN IF NOT EXISTS snapshot_after JSONB NULL;
