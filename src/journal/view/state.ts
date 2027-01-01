import type { JournalEvent } from "../../../target/proto/monkesto/journal/journal_pb";

export function applyJournalEvent(journals: Map<string, string>, event: JournalEvent): void {
  if (event.change.case === "created") journals.set(event.journalId, event.change.value.name);
  if (event.change.case === "deleted") journals.delete(event.journalId);
}
