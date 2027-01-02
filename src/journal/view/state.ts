import type { JournalEvent, TransactionEntry } from "../../../target/proto/monkesto/journal/journal_pb";

export function applyJournalEvent(journals: Map<string, string>, event: JournalEvent): void {
  if (event.change.case === "created") journals.set(event.journalId, event.change.value.name);
  if (event.change.case === "deleted") journals.delete(event.journalId);
}

export type Account = { name: string; accountType: number };
export function applyAccountEvent(accounts: Map<string, Account>, event: JournalEvent): void {
  switch (event.change.case) {
    case "accountCreated": accounts.set(event.accountId, { name: event.change.value.name, accountType: event.change.value.accountType }); break;
    case "accountRenamed": {
      const account = accounts.get(event.accountId);
      if (!account) throw new Error("Incomplete account history");
      account.name = event.change.value.name; break;
    }
    case "accountDeleted": accounts.delete(event.accountId); break;
  }
}

export type Activity = { name: string; kind: number };
export function applyActivityEvent(activities: Map<string, Activity>, event: JournalEvent): void {
  if (event.change.case === "activityCreated") activities.set(event.activityId, { name: event.change.value.name, kind: event.change.value.kind });
}

export function applyFundEvent(funds: Map<string, string>, event: JournalEvent): void {
  if (event.change.case === "fundCreated") funds.set(event.fundId, event.change.value.name);
}

export type Transaction = { id: string; date: string; period: number; memo: string; entries: TransactionEntry[] };
export function applyTransactionEvent(transactions: Map<string, Transaction>, event: JournalEvent): void {
  switch (event.change.case) {
    case "transactionCreated": transactions.set(event.transactionId, { id: event.transactionId, ...event.change.value, entries: [...event.change.value.entries] }); break;
    case "transactionEntriesModified": {
      const transaction = transactions.get(event.transactionId);
      if (!transaction) throw new Error("Incomplete transaction history");
      transactions.set(event.transactionId, { ...transaction, entries: [...event.change.value.entries] }); break;
    }
  }
}
