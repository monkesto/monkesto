-- Authorized one-time Journal reset for the breaking transaction event correction.
-- Stop old application replicas before deploying this migration. SQLx runs it
-- transactionally and records it, so subsequent startups do not reset data.
-- Authentication, organization, Expense, and shared file-service schemas are untouched.
TRUNCATE TABLE
    public.journal_events, public.journal_stream, public.account_stream,
    public.activity_stream, public.fund_stream, public.transaction_stream,
    public.party_stream, public.deposit_stream, public.return_stream,
    public.payment_stream, public.cancellation_stream, public.file_stream,
    public.journals, public.accounts, public.activities, public.funds,
    public.transactions, public.files, public.jewel_imports,
    public.journal_projection_checkpoint, public.journal_event_listener
RESTART IDENTITY;
INSERT INTO public.journal_event_listener (id, last_processed_event_id)
VALUES ('Journal Projection', -1);

ALTER TABLE transaction_stream DROP CONSTRAINT transaction_stream_pkey;
ALTER TABLE transaction_stream DROP COLUMN journal_id;
ALTER TABLE transaction_stream ADD PRIMARY KEY (organization_id, transaction_id);
ALTER TABLE transactions DROP CONSTRAINT transactions_pkey;
DROP INDEX idx_tx_memo_trgm;
ALTER TABLE transactions DROP COLUMN journal_id;
ALTER TABLE transactions ADD PRIMARY KEY (organization_id, id);
CREATE INDEX idx_tx_memo_trgm ON transactions USING GIN (organization_id, memo gin_trgm_ops);
CREATE UNIQUE INDEX uq_transaction_event_version ON journal_events (organization_id, stream_id, version) WHERE stream_type = 5;
CREATE TABLE transaction_entries (
    organization_id TEXT NOT NULL,
    transaction_id TEXT NOT NULL,
    entry_id BIGINT NOT NULL,
    journal_id TEXT NOT NULL,
    amount BIGINT NOT NULL,
    entry_side SMALLINT NOT NULL CHECK (entry_side IN (1, 2)),
    account_id TEXT,
    activity_id TEXT,
    fund_id TEXT,
    PRIMARY KEY (organization_id, transaction_id, entry_id),
    FOREIGN KEY (organization_id, transaction_id) REFERENCES transactions (organization_id, id),
    CHECK ((account_id IS NOT NULL AND activity_id IS NULL AND fund_id IS NULL) OR
           (account_id IS NULL AND activity_id IS NOT NULL AND fund_id IS NOT NULL))
);
CREATE INDEX idx_transaction_entries_journal ON transaction_entries (organization_id, journal_id, transaction_id);
CREATE VIEW journal_account_balances AS
SELECT organization_id, journal_id, account_id,
       SUM(CASE WHEN entry_side = 1 THEN amount ELSE -amount END) AS balance
FROM transaction_entries WHERE account_id IS NOT NULL GROUP BY organization_id, journal_id, account_id;
CREATE VIEW journal_activity_balances AS
SELECT organization_id, journal_id, activity_id, fund_id,
       SUM(CASE WHEN entry_side = 1 THEN amount ELSE -amount END) AS balance
FROM transaction_entries WHERE activity_id IS NOT NULL GROUP BY organization_id, journal_id, activity_id, fund_id;
