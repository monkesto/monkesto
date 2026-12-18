CREATE TABLE payment_stream (
    journal_id TEXT NOT NULL REFERENCES journal_stream(journal_id),
    payment_id TEXT NOT NULL,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (journal_id, payment_id)
);

CREATE TABLE cancellation_stream (
    journal_id TEXT NOT NULL REFERENCES journal_stream(journal_id),
    cancellation_id TEXT NOT NULL,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (journal_id, cancellation_id)
);