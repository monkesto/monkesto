CREATE TABLE deposit_stream (
    organization_id TEXT,
    journal_id TEXT,
    deposit_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, journal_id, deposit_id)
);

CREATE TABLE return_stream (
    organization_id TEXT,
    journal_id TEXT,
    return_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, journal_id, return_id)
);