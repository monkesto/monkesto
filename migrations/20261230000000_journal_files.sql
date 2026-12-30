CREATE TABLE file_stream (
    organization_id TEXT,
    journal_id TEXT,
    file_id TEXT,
    version BIGINT NOT NULL,
    valid BOOL NOT NULL,
    PRIMARY KEY (organization_id, journal_id, file_id)
);

CREATE TABLE files (
    organization_id TEXT,
    journal_id TEXT,
    id TEXT,
    hash BYTEA NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (organization_id, journal_id, id)
);
