import { on, type Handle } from "@remix-run/component";
import type { Account, Activity, Transaction } from "./state";
import { formatAmount, journalTotals, type DraftEntry } from "./transaction-form";

type Props = {
  base: string; canCreate: boolean;
  journals: ReadonlyMap<string, string>; accounts: ReadonlyMap<string, Account>;
  activities: ReadonlyMap<string, Activity>; funds: ReadonlyMap<string, string>;
  transactions: ReadonlyMap<string, Transaction>;
};
const months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const input = "w-full rounded border border-gray-300 bg-transparent px-3 py-2 dark:border-gray-600";

export function TransactionsPage(handle: Handle<Props>) {
  const today = new Date();
  let date = `${today.getFullYear()}-${String(today.getMonth() + 1).padStart(2, "0")}-${String(today.getDate()).padStart(2, "0")}`;
  let period = today.getMonth() + 1;
  let periodEdited = false;
  let nextId = 1;
  let busy = false;
  let error = "";
  let notice = "";
  function row(journal = handle.props.journals.keys().next().value ?? "", side: "1" | "2" = "1"): DraftEntry {
    const general = [...handle.props.funds].find(([, name]) => /general/i.test(name))?.[0] ?? "";
    return { id: nextId++, journal, kind: "account", target: "", fund: general, side, amount: "" };
  }
  let rows = [row(), row(undefined, "2")];
  function change(id: number, patch: Partial<DraftEntry>) {
    rows = rows.map(row => row.id === id ? { ...row, ...patch } : row);
    error = ""; notice = ""; handle.update();
  }
  function ready() {
    const props = handle.props;
    return props.canCreate && !busy && journalTotals(rows).balanced && rows.every(row =>
      props.journals.has(row.journal) && (row.kind === "account" ? props.accounts.has(row.target) : props.activities.has(row.target) && props.funds.has(row.fund)));
  }
  const submit = on<HTMLFormElement, "submit">("submit", async event => {
    event.preventDefault();
    if (!ready()) return;
    const props = handle.props;
    const form = event.currentTarget;
    const memo = String(new FormData(form).get("memo") ?? "").trim();
    busy = true; error = ""; notice = ""; handle.update();
    try {
      const response = await fetch(`${props.base}transaction/`, {
        method: "POST", signal: handle.signal, headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ date, period, memo, entries: rows.map(row => ({
          journal_id: row.journal, amount: row.amount, side: Number(row.side),
          ...(row.kind === "account" ? { account_id: row.target } : { activity_id: row.target, fund_id: row.fund })
        })) })
      });
      if (response.status === 401) { location.replace(`/signin?next=${encodeURIComponent(location.pathname)}`); return; }
      if (!response.ok) {
        const message = await response.text();
        throw new Error(response.status >= 500 ? "Could not confirm saving. Check the transaction list before trying again." : message || "Could not save the transaction.");
      }
      rows = [row(), row(undefined, "2")];
      const memoInput = form.elements.namedItem("memo");
      if (memoInput instanceof HTMLInputElement) memoInput.value = "";
      notice = "Transaction saved.";
    } catch (cause) {
      if (!handle.signal.aborted) error = cause instanceof Error ? cause.message : "Could not confirm saving. Check the list before trying again.";
    } finally {
      busy = false; if (!handle.signal.aborted) handle.update();
    }
  });
  return () => {
    const props = handle.props;
    const { totals, balanced } = journalTotals(rows);
    const transactions = [...props.transactions.values()].sort((a,b) => b.date.localeCompare(a.date) || a.id.localeCompare(b.id));
    return <div className="space-y-8">
      <section aria-label="Transactions" className="space-y-3">
        {transactions.length === 0 ? <p>No transactions yet.</p> : transactions.map(transaction => <details key={transaction.id} className="rounded border border-gray-200 p-4 dark:border-gray-700">
          <summary className="cursor-pointer font-medium">{transaction.date} · {transaction.memo || "Transaction"} <span className="text-sm font-normal text-gray-500">({transaction.entries.length} entries · {months[transaction.period - 1]})</span></summary>
          <div className="mt-3 overflow-x-auto"><table className="w-full text-left text-sm">
            <thead><tr><th className="p-2">Journal</th><th className="p-2">Account or activity</th><th className="p-2 text-right">Debit</th><th className="p-2 text-right">Credit</th></tr></thead>
            <tbody>{transaction.entries.map(entry => <tr key={entry.id} className="border-t border-gray-200 dark:border-gray-700">
              <td className="p-2">{props.journals.get(entry.journalId) ?? "Unavailable journal"}</td>
              <td className="p-2">{entry.accountId ? props.accounts.get(entry.accountId)?.name ?? "Unavailable account" : <>{props.activities.get(entry.activityId)?.name ?? "Unavailable activity"} · {props.funds.get(entry.fundId) ?? "Unavailable fund"}</>}</td>
              <td className="p-2 text-right tabular-nums">{entry.side === 1 ? formatAmount(entry.amount) : ""}</td>
              <td className="p-2 text-right tabular-nums">{entry.side === 2 ? formatAmount(entry.amount) : ""}</td>
            </tr>)}</tbody>
          </table></div>
        </details>)}
      </section>
      {props.canCreate && <form mix={submit} className="space-y-5">
        <h2 className="text-xl font-semibold">Create transaction</h2>
        <fieldset disabled={busy} className="space-y-5">
          <div className="grid gap-3 sm:grid-cols-2">
            <label>Date<input name="date" type="date" required value={date} className={input} mix={on<HTMLInputElement, "input">("input", event => {
              date = event.currentTarget.value;
              if (!periodEdited && date) period = Number(date.slice(5,7));
              handle.update();
            })} /></label>
            <label>Period<select name="period" value={String(period)} className={input} mix={on<HTMLSelectElement, "change">("change", event => { period = Number(event.currentTarget.value); periodEdited = true; handle.update(); })}>
              {months.map((month, index) => <option key={month} value={String(index + 1)}>{month}</option>)}
            </select></label>
          </div>
          <label className="block">Memo (optional)<input name="memo" maxLength={100} className={input} /></label>
          {rows.map((entry, index) => <fieldset key={entry.id} className="space-y-3 rounded border border-gray-200 p-4 dark:border-gray-700">
            <legend className="px-1 font-medium">Entry {index + 1}</legend>
            <div className="grid gap-3 sm:grid-cols-2">
              <label>Journal<select required value={entry.journal} className={input} mix={on<HTMLSelectElement, "change">("change", event => change(entry.id, { journal: event.currentTarget.value }))}>
                <option value="">Choose a journal</option>{[...props.journals].map(([id, name]) => <option key={id} value={id}>{name}</option>)}
              </select></label>
              <label>Entry type<select value={entry.kind} className={input} mix={on<HTMLSelectElement, "change">("change", event => change(entry.id, { kind: event.currentTarget.value as "account" | "activity", target: "" }))}>
                <option value="account">Account</option><option value="activity">Activity and fund</option>
              </select></label>
              {entry.kind === "account" ? <label>Account<select required value={entry.target} className={input} mix={on<HTMLSelectElement, "change">("change", event => change(entry.id, { target: event.currentTarget.value }))}>
                <option value="">Choose an account</option>{[...props.accounts].map(([id, account]) => <option key={id} value={id}>{account.name}</option>)}
              </select></label> : <>
                <label>Activity<select required value={entry.target} className={input} mix={on<HTMLSelectElement, "change">("change", event => change(entry.id, { target: event.currentTarget.value }))}>
                  <option value="">Choose an activity</option>{[...props.activities].map(([id, activity]) => <option key={id} value={id}>{activity.name} ({activity.kind === 0 ? "Income" : "Expense"})</option>)}
                </select></label>
                <label>Fund<select required value={entry.fund} className={input} mix={on<HTMLSelectElement, "change">("change", event => change(entry.id, { fund: event.currentTarget.value }))}>
                  <option value="">Choose a fund</option>{[...props.funds].map(([id, name]) => <option key={id} value={id}>{name}</option>)}
                </select></label>
              </>}
              <label>Side<select value={entry.side} className={input} mix={on<HTMLSelectElement, "change">("change", event => change(entry.id, { side: event.currentTarget.value as "1" | "2" }))}>
                <option value="1">Debit</option><option value="2">Credit</option>
              </select></label>
              <label>Amount ($)<input required inputMode="decimal" type="text" value={entry.amount} className={input} placeholder="0.00" mix={on<HTMLInputElement, "input">("input", event => change(entry.id, { amount: event.currentTarget.value }))} /></label>
            </div>
            <button type="button" disabled={rows.length <= 2} className="text-sm underline disabled:opacity-50" mix={on("click", () => { rows = rows.filter(row => row.id !== entry.id); handle.update(); })}>Remove entry</button>
          </fieldset>)}
          <button type="button" className="rounded border px-3 py-2" mix={on("click", () => { rows = [...rows, row(rows.at(-1)?.journal)]; handle.update(); })}>Add entry</button>
        </fieldset>
        <div role="status" className="space-y-2 text-sm">
          {[...totals].map(([journal, total]) => <p key={journal}><strong>{props.journals.get(journal) ?? "Journal"}</strong>: Debit {formatAmount(total.debit)} · Credit {formatAmount(total.credit)} · {total.debit === total.credit ? "Balanced" : `Difference ${formatAmount(total.debit - total.credit)}`}</p>)}
          <p>{balanced ? "Every journal balances." : "Enter positive amounts in whole cents. Each journal must balance before saving."}</p>
        </div>
        <button type="submit" disabled={!ready()} className="rounded bg-indigo-600 px-4 py-2 text-white disabled:opacity-50">{busy ? "Saving…" : "Save transaction"}</button>
        {error && <p role="alert">{error}</p>}{notice && <p role="status">{notice}</p>}
      </form>}
    </div>;
  };
}
