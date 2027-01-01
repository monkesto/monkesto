DROP FUNCTION IF EXISTS apply_journal_projection_batch(TEXT, JSONB);

CREATE FUNCTION apply_journal_projection_batch(p_organization_id TEXT, p_events JSONB)
RETURNS BIGINT
LANGUAGE plpgsql AS $$
DECLARE
    e RECORD;
    entry RECORD;
    balance_delta BIGINT;
    last_event_id BIGINT;
BEGIN
    FOR e IN
        SELECT *
        FROM jsonb_to_recordset(p_events) AS event (
            event_id BIGINT,
            kind TEXT,
            journal_id TEXT,
            id TEXT,
            name TEXT,
            account_type SMALLINT,
            financial_period SMALLINT,
            memo TEXT,
            hash TEXT,
            amount BIGINT,
            account_id TEXT,
            activity_kind SMALLINT,
            entries TEXT,
            balance_entries JSONB
        )
        ORDER BY event_id
    LOOP
        last_event_id := e.event_id;
        CASE e.kind
            WHEN 'JournalCreated' THEN
                INSERT INTO journals (organization_id, id, name)
                VALUES (p_organization_id, e.journal_id, e.name)
                ON CONFLICT DO NOTHING;
            WHEN 'JournalDeleted' THEN
                DELETE FROM journals WHERE organization_id = p_organization_id AND id = e.journal_id;
            WHEN 'AccountCreated' THEN
                INSERT INTO accounts (organization_id, id, name, balance, account_type)
                VALUES (p_organization_id, e.id, e.name, 0, e.account_type)
                ON CONFLICT DO NOTHING;
            WHEN 'AccountRenamed' THEN
                UPDATE accounts SET name = e.name WHERE organization_id = p_organization_id AND id = e.id;
            WHEN 'AccountDeleted' THEN
                DELETE FROM accounts WHERE organization_id = p_organization_id AND id = e.id;
            WHEN 'TransactionCreated', 'TransactionEntriesModified' THEN
                IF e.kind = 'TransactionCreated' THEN
                    INSERT INTO transactions (organization_id, id, financial_period, memo, entries)
                    VALUES (p_organization_id, e.id, e.financial_period, e.memo, decode(e.entries, 'hex'))
                    ON CONFLICT DO NOTHING;
                    CONTINUE WHEN NOT FOUND;
                ELSE
                    -- Reverse the previous entries before replacing them, in this same batch transaction.
                    FOR entry IN SELECT * FROM transaction_entries
                        WHERE organization_id = p_organization_id AND transaction_id = e.id
                    LOOP
                        balance_delta := CASE WHEN entry.entry_side = 1 THEN entry.amount ELSE -entry.amount END;
                        IF entry.account_id IS NOT NULL THEN
                            UPDATE accounts SET balance = balance - balance_delta
                            WHERE organization_id = p_organization_id AND id = entry.account_id;
                        ELSE
                            UPDATE funds SET balance = balance - balance_delta
                            WHERE organization_id = p_organization_id AND id = entry.fund_id;
                            UPDATE activities SET balance = balance - balance_delta
                            WHERE organization_id = p_organization_id AND id = entry.activity_id;
                        END IF;
                    END LOOP;
                    DELETE FROM transaction_entries WHERE organization_id = p_organization_id AND transaction_id = e.id;
                    UPDATE transactions SET entries = decode(e.entries, 'hex')
                    WHERE organization_id = p_organization_id AND id = e.id;
                    IF NOT FOUND THEN RAISE EXCEPTION 'missing transaction %', e.id; END IF;
                END IF;

                FOR entry IN
                    SELECT * FROM jsonb_to_recordset(e.balance_entries) AS fields (
                        entry_id BIGINT, journal_id TEXT, amount BIGINT, entry_side SMALLINT,
                        account_id TEXT, fund_id TEXT, activity_id TEXT
                    )
                LOOP
                    INSERT INTO transaction_entries (organization_id, transaction_id, entry_id, journal_id, amount, entry_side, account_id, fund_id, activity_id)
                    VALUES (p_organization_id, e.id, entry.entry_id, entry.journal_id, entry.amount, entry.entry_side, entry.account_id, entry.fund_id, entry.activity_id);
                    balance_delta := CASE WHEN entry.entry_side = 1 THEN entry.amount ELSE -entry.amount END;
                    IF entry.account_id IS NOT NULL THEN
                        UPDATE accounts SET balance = balance + balance_delta
                        WHERE organization_id = p_organization_id AND id = entry.account_id;
                    ELSE
                        UPDATE funds SET balance = balance + balance_delta
                        WHERE organization_id = p_organization_id AND id = entry.fund_id;
                        IF NOT FOUND THEN RAISE EXCEPTION 'missing fund %', entry.fund_id; END IF;
                        UPDATE activities SET balance = balance + balance_delta
                        WHERE organization_id = p_organization_id AND id = entry.activity_id;
                    END IF;
                    IF NOT FOUND THEN RAISE EXCEPTION 'missing balance target'; END IF;
                END LOOP;
            WHEN 'FileUploaded' THEN
                INSERT INTO files (organization_id, id, journal_id, hash, name)
                VALUES (p_organization_id, e.id, e.journal_id, decode(e.hash, 'hex'), e.name)
                ON CONFLICT DO NOTHING;
            WHEN 'FileDeleted' THEN
                DELETE FROM files WHERE organization_id = p_organization_id AND journal_id = e.journal_id AND id = e.id;
            WHEN 'FundCreated' THEN
                INSERT INTO funds (organization_id, id, name, balance)
                VALUES (p_organization_id, e.id, e.name, 0)
                ON CONFLICT DO NOTHING;
            WHEN 'ActivityCreated' THEN
                INSERT INTO activities (organization_id, id, name, balance, activity_kind)
                VALUES (p_organization_id, e.id, e.name, 0, e.activity_kind)
                ON CONFLICT DO NOTHING;
            WHEN 'Unused' THEN
                NULL;
        END CASE;
    END LOOP;

    RETURN last_event_id;
END;
$$;
