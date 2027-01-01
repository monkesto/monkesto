import type { JournalEvent } from "../../../target/proto/monkesto/journal/journal_pb";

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
