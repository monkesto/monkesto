CREATE TABLE party_stream (
    journal_id TEXT NOT NULL REFERENCES journal_stream(journal_id),
    party_id TEXT NOT NULL,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (journal_id, party_id)
);