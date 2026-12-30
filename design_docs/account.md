# Account

An account represents a named asset or liability with a value that can be tracked over time. For example, a bank account, credit card, or accounts payable are all examples of accounts.

Transaction entries may be associated with an account, and when they are they affect the accumulated balance of the account. Entries are not directly owned by an account, but are owned by the transaction and are associated to an account.

The accumulated balance of an account is respective to a particular journal. The balance of each account starts at zero, and changes as transaction entries are added that include the account.

## Closing and visibility

Accounts can be closed and reopened. They cannot be deleted, even if they
have never been used. Closing preserves the account and all references to it.

Each view decides when to show closed accounts. For example:

- Omit closed accounts when choosing an account for a new transaction.
- Let users show closed accounts in account management so they can reopen them.
- Show the account on existing transactions and include it in reports whenever
  its balance or activity is relevant to the reporting period.
