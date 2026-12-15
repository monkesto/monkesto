-- Expense history is disposable; new mileage events require organization context.
DO $$
BEGIN
    IF to_regclass('expense.event') IS NOT NULL THEN
        TRUNCATE expense.event;
    END IF;
    IF to_regclass('expense.snapshot') IS NOT NULL THEN
        TRUNCATE expense.snapshot;
    END IF;
    IF to_regclass('expense.event_listener') IS NOT NULL THEN
        DELETE FROM expense.event_listener;
    END IF;
END $$;
