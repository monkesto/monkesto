CREATE TABLE IF NOT EXISTS expense.review_email (
    event_id bigint PRIMARY KEY,
    organization_id text NOT NULL,
    expense_id text NOT NULL,
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    delivered_to text[] NOT NULL DEFAULT '{}'
);

CREATE INDEX IF NOT EXISTS review_email_due
    ON expense.review_email (next_attempt_at, event_id);

CREATE OR REPLACE FUNCTION expense.queue_review_email() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO expense.review_email (event_id, organization_id, expense_id)
    VALUES (NEW.event_id, NEW.organization_id, NEW.expense_id);
    RETURN NEW;
END;
$$;

CREATE OR REPLACE TRIGGER queue_review_email
AFTER INSERT ON expense.event
FOR EACH ROW
WHEN (NEW.event_type IN ('ExpenseSubmitted', 'ExpenseApprovalRevoked'))
EXECUTE FUNCTION expense.queue_review_email();

CREATE TABLE IF NOT EXISTS expense.requester_email (
    event_id bigint PRIMARY KEY,
    organization_id text NOT NULL,
    expense_id text NOT NULL,
    next_attempt_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS requester_email_due
    ON expense.requester_email (next_attempt_at, event_id);

CREATE OR REPLACE FUNCTION expense.queue_requester_email() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO expense.requester_email (event_id, organization_id, expense_id)
    VALUES (NEW.event_id, NEW.organization_id, NEW.expense_id);
    RETURN NEW;
END;
$$;

CREATE OR REPLACE TRIGGER queue_requester_email
AFTER INSERT ON expense.event
FOR EACH ROW
WHEN (NEW.event_type IN ('ExpenseApproved', 'ExpenseRejected', 'ExpenseFulfilled'))
EXECUTE FUNCTION expense.queue_requester_email();
