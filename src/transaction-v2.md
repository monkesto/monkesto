# Transaction V2

## Transaction

```rust
struct Transaction {
    id: TransactionId,
    date: Date,
    period: Period,
    entries: Vec<Entry>,
}
```

## Entry

```rust
struct Entry {
    id: EntryId,
    journal: JournalId,
    amount: Amount,
    side: EntrySide,
    kind: EntryKind,
}

enum EntryKind {
    Account {
        account: AccountId,
    },
    Activity {
        activity: ActivityId,
        fund: Fund,
    },
}

enum EntrySide {
    Debit,
    Credit,
}

enum AccountKind {
    Asset,
    Liability,
}

struct Activity {
    id: ActivityId,
    name: Name,
    kind: ActivityKind,
}

enum ActivityKind {
    Income,
    Expense,
}
```

## Notes

The date and period do not need to match. They generally should, but they may
diverge when necessary.

A transaction may be edited while its period is open. Once its period is
closed, the transaction can no longer be changed.

Periods can be reopened, in the reverse order they were closed. A closed
period can be reopened only if every period closed after it has been reopened
first.

The term "account" is often overloaded in accounting. It may refer to where value
is held or owed, such as a bank account or credit card. It may also refer to
revenue or expense activity. Another use is equity reserved for a particular
nonprofit purpose. These do not
form one interchangeable set. They may be separate dimensions of the same entry,
so they should not be modeled as mutually exclusive accounts.

Names in the transaction model should make sense to lay people doing accounting
and reading reports for a small local church.

A fund is a designated purpose, similar to how an equity account may be used in
nonprofit accounting. Revenue, expenses, and donations are activities. A fund
is referenced through an activity entry, and every activity entry is associated
with a fund.

Accounts represent the asset and liability side. An account entry does not need
an additional dimension, and a transaction may transfer value between accounts
without involving a fund or activity.

Every activity entry has a fund. The general fund is the default when no named,
designated fund applies. It is a fund value rather than the absence of one.

Each activity is classified as Income or Expense when it is created. Every
entry that references the activity uses that classification. The entry's
debit or credit side determines whether the amount increases or reduces it.
For example, a purchase debits Supplies and a supplier refund credits Supplies.
Both use the same expense activity, so the refund reduces reported spending.

Within each transaction, debits and credits must balance independently for
each [journal](journal.md) and currency.

References to journals, accounts, and activities do not include `id` in the
field name. Their types identify them as IDs.

An amount includes its currency and is signed. Debit or credit is the entry's
side rather than part of the amount. Side is the usual way to express direction;
negative amounts are uncommon but permitted when there is occasion for them.
User interfaces may commonly disallow negative amounts.

Each entry has a stable ID so it can be referenced, for example by
reconciliations.

Entries will need references to supporting documents, such as check scans, for
provenance. The document record is separate from transactions, deposits, and
payments, and is not yet designed.

[Deposits](deposit.md), [payments](payment.md), [returns](return.md), and
[cancellations](cancellation.md) produce transactions when they are
[submitted](submission.md). A transaction does not refer to what produced it;
the producer records which transaction and entries it produced.

## Internal and external transactions

A transaction is **internal** to a set of funds if it leaves their combined
balance unchanged. It is **external** if it increases or decreases that
balance. The report determines this classification from the funds in scope.

For each transaction, consider only activity entries for funds in scope.
If there are none, omit the transaction. For each currency, subtract total
debits from total credits across those entries. If the result is zero, exclude
those entries from income and expense totals. Otherwise, include each entry
according to its activity's kind.

For example, a $500 allocation from General to Youth is external to either
fund alone and internal to both together. This holds even if the funds are
in separate journals and the money moves between bank accounts.
