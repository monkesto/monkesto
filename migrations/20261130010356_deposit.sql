CREATE TABLE deposit_stream (
    journal_id TEXT NOT NULL REFERENCES journal_stream(journal_id),
    deposit_id TEXT NOT NULL,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (journal_id, deposit_id)
);

CREATE TABLE return_stream (
    journal_id TEXT NOT NULL REFERENCES journal_stream(journal_id),
    return_id TEXT NOT NULL,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (journal_id, return_id)
);