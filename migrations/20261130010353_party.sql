CREATE TABLE party_stream (
    organization_id TEXT,
    party_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, party_id)
);