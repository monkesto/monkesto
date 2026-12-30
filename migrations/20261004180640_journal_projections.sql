CREATE table journal_event_listener (
    id TEXT NOT NULL,
    last_processed_event_id BIGINT
);

INSERT INTO journal_event_listener (id, last_processed_event_id) VALUES ('Journal Projection', -1);

CREATE TABLE journals (
    organization_id TEXT,
    id TEXT,
    owner_id TEXT NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (organization_id, id)
);

CREATE TABLE accounts (
    organization_id TEXT,
    id TEXT,
    name TEXT NOT NULL,
    account_type int2 NOT NULL,
    balance BIGINT NOT NULL,
    PRIMARY KEY (organization_id, id)
);

CREATE TABLE activities (
    organization_id TEXT,
    id TEXT,
    name TEXT NOT NULL,
    activity_kind int2 NOT NULL,
    balance BIGINT NOT NULL,
    PRIMARY KEY (organization_id, id)
);


CREATE TABLE funds (
    organization_id TEXT,
    id TEXT,
    name TEXT NOT NULL,
    balance BIGINT NOT NULL,
    PRIMARY KEY (organization_id, id)
);


CREATE TABLE transactions (
    organization_id TEXT,
    journal_id TEXT,
    id TEXT,
    financial_period int2 NOT NULL,
    memo TEXT,
    entries BYTEA NOT NULL,
    PRIMARY KEY (organization_id, journal_id, id)
);

CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE EXTENSION IF NOT EXISTS btree_gin;
CREATE INDEX idx_tx_memo_trgm ON transactions USING GIN (organization_id, journal_id, memo gin_trgm_ops);