import { test } from "node:test";
import assert from "node:assert/strict";
import { parseAmount, formatAmount, journalTotals } from "../src/journal/view/transaction-form.ts";
import { applyTransactionEvent } from "../src/journal/view/state.ts";
const row = (journal, side, amount) => ({ journal, side, amount });

test("decimal parsing is exact beyond JavaScript's safe integer range", () => {
  assert.equal(parseAmount("0.01"), 1n);
  assert.equal(parseAmount("10.1"), 1010n);
  assert.equal(parseAmount("92233720368547758.07"), 9223372036854775807n);
  assert.equal(formatAmount(9223372036854775807n), "$92233720368547758.07");
  for (const value of ["", "0", "-1", "1e3", "1.001", "1.", "92233720368547758.08"]) assert.equal(parseAmount(value), undefined);
});
test("a balanced organization total cannot hide unbalanced journals", () => {
  const result = journalTotals([row("a", "1", "100"), row("b", "2", "100")]);
  assert.equal(result.balanced, false);
  assert.equal(result.totals.get("a").debit, 10000n);
  assert.equal(result.totals.get("b").credit, 10000n);
});
test("each journal must balance with every amount supplied", () => {
  const rows = [row("a", "1", "100"), row("a", "2", "100"), row("b", "1", "25.05"), row("b", "2", "25.05")];
  assert.equal(journalTotals(rows).balanced, true);
  assert.equal(journalTotals([...rows, row("b", "1", "")]).balanced, false);
  assert.equal(journalTotals([]).balanced, false);
});
test("entry replacement preserves the transaction date, period, and memo", () => {
  const transactions = new Map();
  const created = { transactionId: "t", change: { case: "transactionCreated", value: { date: "2027-01-02", period: 1, memo: "Donation", entries: [{ id: "1", journalId: "a", amount: 100n }] } } };
  applyTransactionEvent(transactions, created);
  applyTransactionEvent(transactions, created);
  assert.equal(transactions.size, 1);
  applyTransactionEvent(transactions, { transactionId: "t", change: { case: "transactionEntriesModified", value: { entries: [{ id: "1", journalId: "b", amount: 200n }] } } });
  assert.deepEqual(transactions.get("t"), { id: "t", date: "2027-01-02", period: 1, memo: "Donation", entries: [{ id: "1", journalId: "b", amount: 200n }] });
  assert.throws(() => applyTransactionEvent(new Map(), { transactionId: "missing", change: { case: "transactionEntriesModified", value: { entries: [] } } }), /Incomplete/);
});
