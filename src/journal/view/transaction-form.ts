export type DraftEntry = { id: number; journal: string; kind: "account" | "activity"; target: string; fund: string; side: "1" | "2"; amount: string };

export function parseAmount(raw: string): bigint | undefined {
  const match = /^(\d+)(?:\.(\d{1,2}))?$/.exec(raw.trim());
  if (!match) return;
  const cents = BigInt(match[1]) * 100n + BigInt((match[2] ?? "").padEnd(2, "0"));
  return cents > 0n && cents <= 9223372036854775807n ? cents : undefined;
}

export function formatAmount(cents: bigint): string {
  const negative = cents < 0n;
  const amount = negative ? -cents : cents;
  return `${negative ? "-" : ""}$${amount / 100n}.${String(amount % 100n).padStart(2, "0")}`;
}

export function journalTotals(entries: DraftEntry[]) {
  const totals = new Map<string, { debit: bigint; credit: bigint }>();
  let valid = entries.length > 0;
  for (const entry of entries) {
    const amount = parseAmount(entry.amount);
    if (!entry.journal || amount === undefined) { valid = false; continue; }
    const total = totals.get(entry.journal) ?? { debit: 0n, credit: 0n };
    if (entry.side === "1") total.debit += amount; else total.credit += amount;
    totals.set(entry.journal, total);
  }
  return { totals, balanced: valid && [...totals.values()].every(total => total.debit === total.credit) };
}
