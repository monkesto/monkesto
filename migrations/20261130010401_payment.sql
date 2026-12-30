CREATE TABLE payment_stream (
    organization_id TEXT,
    journal_id TEXT,
    payment_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, journal_id, payment_id)
);

CREATE TABLE cancellation_stream (
    organization_id TEXT,
    journal_id TEXT,
    cancellation_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, journal_id, cancellation_id)
);