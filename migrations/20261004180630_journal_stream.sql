CREATE TABLE journal_stream (
    organization_id TEXT,
    journal_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, journal_id)
);

CREATE TABLE account_stream (
    organization_id TEXT,
    account_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, account_id)
);

CREATE TABLE activity_stream (
    organization_id TEXT,
    activity_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, activity_id)
);

CREATE TABLE fund_stream (
    organization_id TEXT,
    fund_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, fund_id)
);

CREATE TABLE transaction_stream (
    organization_id TEXT,
    journal_id TEXT,
    transaction_id TEXT,
    version BIGINT NOT NULL,
    valid bool NOT NULL,
    PRIMARY KEY (organization_id, journal_id, transaction_id)
);