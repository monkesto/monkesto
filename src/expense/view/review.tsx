import { on, type Handle } from "@remix-run/component";

export type RequestStatus =
  | { kind: "pending" | "withdrawn" | "approved" }
  | { kind: "rejected"; reason: string };

export const statusLabel = {
  pending: "Awaiting approval",
  approved: "Approved",
  rejected: "Rejected",
  withdrawn: "Withdrawn",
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
};

const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const actionClass = "rounded-md border border-gray-400 px-3 py-2 text-sm disabled:opacity-50";

export function ReviewPage(handle: Handle<{ organizationId: string }>) {
  const expensePath = `/expense/${encodeURIComponent(handle.props.organizationId)}/`;
  const path = `${expensePath}review/`;
  const messages = new Map<string, string>();
  const busy = new Set<string>();
  let rows: ReviewRow[] = [];
  let status = "Loading department requests…";
  let signIn = false;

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
      signIn = true;
      clear("Your session ended.");
    });
    feed.addEventListener("ReviewQueue", raw => {
      try {
        rows = JSON.parse((raw as MessageEvent<string>).data);
        for (const row of rows) {
          if (row.status.kind !== "pending") messages.delete(row.id);
        }
        status = "";
        handle.update();
      } catch {
        clear("Could not read the review queue.");
      }
    });
    feed.addEventListener("error", () => {
      signIn = feed.readyState === EventSource.CLOSED;
      clear(signIn ? "Could not open the review queue." : "Reconnecting to the review queue…");
    });
  });

  async function decide(id: string, decision: "approve" | "reject", reason?: string) {
    if (busy.has(id) || rows.find(row => row.id === id)?.status.kind !== "pending") return;
    busy.add(id);
    messages.delete(id);
    handle.update();
    try {
      const body = new URLSearchParams({ decision });
      if (reason !== undefined) body.set("reason", reason);
      const response = await fetch(`${path}${encodeURIComponent(id)}/decision`, {
        method: "POST", body, signal: handle.signal,
      });
      if (response.ok) return;
      if (rows.find(row => row.id === id)?.status.kind === "pending") {
        messages.set(id, await response.text() || "Could not record the decision.");
      }
    } catch {
      if (rows.find(row => row.id === id)?.status.kind === "pending") {
        messages.set(id, "Could not confirm the decision. Check the status before trying again.");
      }
    } finally {
      busy.delete(id);
      if (!handle.signal.aborted) handle.update();
    }
  }

  const approve = (id: string) => on<HTMLButtonElement, "click">("click", () => {
    void decide(id, "approve");
  });

  const reject = (id: string) => on<HTMLFormElement, "submit">("submit", event => {
    event.preventDefault();
    const reason = new FormData(event.currentTarget).get("reason");
    if (typeof reason === "string") void decide(id, "reject", reason);
  });

  return () => <main className="mx-auto max-w-2xl space-y-6 px-4 py-8">
    <header className="space-y-2">
      <a href={expensePath} className="text-sm underline">Back to Expense</a>
      <h1 className="text-3xl font-semibold">Review expenses</h1>
    </header>
    {status && <p role="status">{status}</p>}
    {signIn && <a className="underline" href={`/signin?next=${encodeURIComponent(path)}`}>Sign in to Monkesto</a>}
    {!status && rows.length === 0 && <p>No requests in your departments yet.</p>}
    <ul className="divide-y divide-gray-200 dark:divide-gray-700">
      {rows.map(row => <li key={row.id} className="py-3">
        <details>
          <summary className="cursor-pointer">
            <span className="font-medium">{row.payee} · ${row.amount}</span>
            <span className="ml-3">{statusLabel[row.status.kind]}</span>
            <span className="block text-sm">{row.departmentName} · <time dateTime={row.timestamp}>{dateTime.format(new Date(row.timestamp))}</time></span>
          </summary>
          <div className="space-y-3 py-3">
            <p className="whitespace-pre-wrap">{row.description}</p>
            <p>{row.delivery}</p>
            {row.mailingAddress && <p className="whitespace-pre-wrap">{row.mailingRecipient}{"\n"}{row.mailingAddress}</p>}
            {row.receipts.length > 0 && <ul className="space-y-1">
              {row.receipts.map((file, index) => <li key={file}>
                <a className="underline" target="_blank" rel="noopener noreferrer" href={`${path}${encodeURIComponent(row.id)}/receipt/${encodeURIComponent(file)}`}>Receipt {index + 1}</a>
              </li>)}
            </ul>}
            {row.status.kind === "rejected" && <p className="whitespace-pre-wrap">{row.status.reason}</p>}
            {row.status.kind === "pending" && <>
              <button type="button" className={actionClass} disabled={busy.has(row.id)} mix={approve(row.id)}>Approve</button>
              <form className="space-y-2" mix={reject(row.id)}>
                <label className="block">Rejection reason
                  <textarea name="reason" className="block w-full rounded-md border border-gray-400 px-3 py-2 dark:bg-gray-900" rows={2} required maxLength={4096} disabled={busy.has(row.id)} />
                </label>
                <button type="submit" className={actionClass} disabled={busy.has(row.id)}>Reject</button>
              </form>
              {messages.has(row.id) && <p role="status">{messages.get(row.id)}</p>}
            </>}
          </div>
        </details>
      </li>)}
    </ul>
  </main>;
}
