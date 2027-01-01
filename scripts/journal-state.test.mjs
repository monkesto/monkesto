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

import { applyAccountEvent } from "../src/journal/view/state.ts";
const accountEvent = (accountId, kind, value = {}) => ({ accountId, change: { case: kind, value } });
test("interleaved account history preserves types and journal state", () => {
  const journals = new Map();
  const accounts = new Map();
  for (const change of [
    event("j", "created", { name: "Books" }),
    accountEvent("a", "accountCreated", { name: "Bank", accountType: 1 }),
    accountEvent("b", "accountCreated", { name: "Payable", accountType: 2 }),
    accountEvent("a", "accountRenamed", { name: "Checking" }),
    accountEvent("b", "accountDeleted"),
  ]) { applyJournalEvent(journals, change); applyAccountEvent(accounts, change); }
  assert.deepEqual([...journals], [["j", "Books"]]);
  assert.deepEqual([...accounts], [["a", { name: "Checking", accountType: 1 }]]);
});
test("incomplete account history is rejected", () => {
  assert.throws(() => applyAccountEvent(new Map(), accountEvent("a", "accountRenamed", { name: "Bank" })), /Incomplete/);
});
