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
