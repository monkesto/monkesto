import { test } from "node:test";
import assert from "node:assert/strict";
import { applyJournalEvent } from "../src/journal/view/state.ts";
const event = (journalId, kind, value = {}) => ({ journalId, change: { case: kind, value } });
test("replay retains live journals and removes deleted journals", () => {
  const journals = new Map();
  applyJournalEvent(journals, event("a", "created", { name: "General" }));
  applyJournalEvent(journals, event("b", "created", { name: "Building" }));
  applyJournalEvent(journals, event("a", "deleted"));
  assert.deepEqual([...journals], [["b", "Building"]]);
});
test("repeated events do not duplicate journals", () => {
  const journals = new Map();
  const created = event("a", "created", { name: "General" });
  applyJournalEvent(journals, created);
  applyJournalEvent(journals, created);
  assert.equal(journals.size, 1);
  applyJournalEvent(journals, event("a", "deleted"));
  applyJournalEvent(journals, event("a", "deleted"));
  assert.equal(journals.size, 0);
});
