CREATE TABLE jewel_imports (
    organization_id TEXT NOT NULL,
    file_id TEXT NOT NULL,
    first_event_id BIGINT NOT NULL DEFAULT 0,
    last_event_id BIGINT NOT NULL DEFAULT 0,
    total_events BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (organization_id, file_id)
);
