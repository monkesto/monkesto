CREATE SCHEMA file;

CREATE TABLE file.stream (
    file_id text PRIMARY KEY,
    organization_id text NOT NULL,
    UNIQUE (organization_id, file_id)
);

CREATE TABLE file.event (
    event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    organization_id text NOT NULL,
    file_id text NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    payload jsonb NOT NULL,
    FOREIGN KEY (organization_id, file_id)
        REFERENCES file.stream (organization_id, file_id)
);

CREATE INDEX file_event_stream ON file.event (organization_id, file_id, event_id);
