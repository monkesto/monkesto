import { on, type Handle } from "@remix-run/component";
import { checkExpenseSession, redirectToSignIn } from "./session";

export type RequestStatus =
  | { kind: "pending" | "withdrawn" | "approved" | "fulfilled" }
  | { kind: "rejected"; reason: string };

export const statusLabel = {
  pending: "Awaiting approval",
  approved: "Approved",
  rejected: "Rejected",
  withdrawn: "Withdrawn",
  fulfilled: "Fulfilled",
};

type ReviewRow = {
  id: string;
  timestamp: string;
  departmentName: string;
  amount: string;
  payee: string;
  description: string;
  delivery: string;
  mailingRecipient: string | null;
  mailingAddress: string | null;
  receipts: string[];
  status: RequestStatus;
  version: string;
  canApprove: boolean;
  canMarkCheckWritten: boolean;
  canUndoFulfillment: boolean;
};

const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
type Decision = "approve" | "reject" | "revoke_approval" | "mark_check_written" | "undo_fulfillment";

const actionClass = "expense-button";

export function ReviewPage(handle: Handle<{ organizationId: string }>) {
  const expensePath = `/expense/${encodeURIComponent(handle.props.organizationId)}/`;
  const path = `${expensePath}review/`;
  const messages = new Map<string, string>();
  const busy = new Set<string>();
  let rows: ReviewRow[] = [];
  let status = "Loading department requests…";

  handle.queueTask(() => {
    if (handle.signal.aborted) return;
    const feed = new EventSource(`${path}events`);
    handle.signal.addEventListener("abort", () => feed.close(), { once: true });
    const clear = (message: string) => {
      rows = [];
      messages.clear();
      status = message;
      handle.update();
    };
    feed.addEventListener("open", () => clear("Loading department requests…"));
    feed.addEventListener("reset", () => clear("Loading department requests…"));
    feed.addEventListener("access-ended", () => {
      feed.close();
      clear("You no longer have access to this review queue.");
    });
    feed.addEventListener("session-ended", () => {
      feed.close();
      clear("Your session ended.");
      redirectToSignIn();
    });
    feed.addEventListener("ReviewQueue", raw => {
      try {
        const nextRows: ReviewRow[] = JSON.parse((raw as MessageEvent<string>).data);
        const versions = new Map(rows.map(row => [row.id, row.version]));
        for (const row of nextRows) {
          if (versions.get(row.id) !== row.version) messages.delete(row.id);
        }
        rows = nextRows;
        status = "";
        handle.update();
      } catch {
        clear("Could not read the review queue.");
      }
    });
    feed.addEventListener("error", () => {
      if (feed.readyState === EventSource.CLOSED) {
        clear("Could not open the review queue.");
        void checkExpenseSession(handle.signal);
      } else {
        clear("Reconnecting to the review queue…");
      }
    });
  });

  async function decide(row: ReviewRow, decision: Decision, reason?: string) {
    const { id, version } = row;
    if (busy.has(id) || rows.find(current => current.id === id)?.version !== version) return;
    busy.add(id);
    messages.delete(id);
    handle.update();
    try {
      const body = new URLSearchParams({ decision, version });
      if (reason !== undefined) body.set("reason", reason);
      const response = await fetch(`${path}${encodeURIComponent(id)}/decision`, {
        method: "POST", body, signal: handle.signal,
      });
      if (response.status === 401) {
        redirectToSignIn();
        return;
      }
      if (response.ok) return;
      const message = await response.text();
      if (rows.find(current => current.id === id)?.version === version) {
        messages.set(id, message || "Could not update the expense.");
      }
    } catch {
      if (rows.find(current => current.id === id)?.version === version) {
        messages.set(id, "Could not confirm the change. Check the status before trying again.");
      }
    } finally {
      busy.delete(id);
      if (!handle.signal.aborted) handle.update();
    }
  }

  const act = (row: ReviewRow, decision: Exclude<Decision, "reject">) => on<HTMLButtonElement, "click">("click", () => {
    if (decision === "mark_check_written" && !window.confirm("Confirm that the check has been written.")) return;
    if (decision === "undo_fulfillment" && !window.confirm("Undo the check-written confirmation and return this expense to Approved?")) return;
    void decide(row, decision);
  });

  const reject = (row: ReviewRow) => on<HTMLFormElement, "submit">("submit", event => {
    event.preventDefault();
    const reason = new FormData(event.currentTarget).get("reason");
    if (typeof reason === "string") void decide(row, "reject", reason);
  });

  function section(title: string, requests: ReviewRow[]) {
    if (requests.length === 0) return null;
    return <section className="expense-panel space-y-3">
      <h2>{title}</h2>
      <ul className="expense-list">
        {requests.map(renderRow)}
      </ul>
    </section>;
  }

  function renderRow(row: ReviewRow) {
    return <li key={row.id}>
      <details>
        <summary className="expense-summary">
          <span className="expense-row-title">
            <span className="font-medium">{row.payee} · ${row.amount}</span>
            <span className="expense-status" data-status={row.status.kind}>{statusLabel[row.status.kind]}</span>
          </span>
          <span className="expense-meta">{row.departmentName} · <time dateTime={row.timestamp}>{dateTime.format(new Date(row.timestamp))}</time></span>
        </summary>
        <div className="space-y-3 pt-4">
          <p className="whitespace-pre-wrap">{row.description}</p>
          <p>{row.delivery}</p>
          {row.mailingAddress && <p className="whitespace-pre-wrap">{row.mailingRecipient}{"\n"}{row.mailingAddress}</p>}
          {row.receipts.length > 0 && <ul className="space-y-1">
            {row.receipts.map((file, index) => <li key={file}>
              <a className="underline" target="_blank" rel="noopener noreferrer" href={`${path}${encodeURIComponent(row.id)}/receipt/${encodeURIComponent(file)}`}>Receipt {index + 1}</a>
            </li>)}
          </ul>}
          {row.status.kind === "rejected" && <p className="whitespace-pre-wrap">{row.status.reason}</p>}
          {row.canMarkCheckWritten && (
            <button type="button" className="expense-button expense-button--primary" disabled={busy.has(row.id)} mix={act(row, "mark_check_written")}>
              {row.status.kind === "pending" ? "Approve and mark check written" : "Mark check written"}
            </button>
          )}
          {row.canUndoFulfillment && (
            <button type="button" className={actionClass} disabled={busy.has(row.id)} mix={act(row, "undo_fulfillment")}>Undo check written</button>
          )}
          {row.canApprove && row.status.kind === "approved" && (
            <button type="button" className={actionClass} disabled={busy.has(row.id)} mix={act(row, "revoke_approval")}>Revoke approval</button>
          )}
          {row.canApprove && row.status.kind === "pending" && <>
            {!row.canMarkCheckWritten && (
              <button type="button" className="expense-button expense-button--primary" disabled={busy.has(row.id)} mix={act(row, "approve")}>Approve</button>
            )}
            <form className="space-y-2" mix={reject(row)}>
              <label className="block">Rejection reason
                <textarea name="reason" className="expense-field" rows={2} required maxLength={4096} disabled={busy.has(row.id)} />
              </label>
              <button type="submit" className={actionClass} disabled={busy.has(row.id)}>Reject</button>
            </form>
          </>}
          {messages.has(row.id) && <p role="status">{messages.get(row.id)}</p>}
        </div>
      </details>
    </li>;
  }

  return () => <main className="expense-page expense-page--compact">
    <header className="expense-header">
      <a href={expensePath} className="expense-brand expense-back"><img className="expense-mark" src="/logo.svg" alt="" /><span>Back to Expense</span></a>
      <h1>Expense queue</h1>
    </header>
    {status && <p role="status">{status}</p>}
    {!status && rows.length === 0 && <p>No expense requests to show yet.</p>}
    {section("Ready to pay", rows.filter(row => row.status.kind === "approved"))}
    {section("Awaiting approval", rows.filter(row => row.status.kind === "pending"))}
    {section("History", rows.filter(row => row.status.kind !== "approved" && row.status.kind !== "pending"))}
  </main>;
}
