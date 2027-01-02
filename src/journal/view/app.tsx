import { fromJsonString } from "@bufbuild/protobuf";
import { on } from "@remix-run/component";
import type { Handle } from "@remix-run/component";
import { JournalEventSchema } from "../../../target/proto/monkesto/journal/journal_pb";
import { TransactionsPage } from "./transactions";
import { OrganizationLayout } from "./layout";
import { applyJournalEvent, applyAccountEvent, type Account, applyActivityEvent, type Activity, applyFundEvent, applyTransactionEvent, type Transaction } from "./state";

export function JournalApp(handle: Handle<{ organizationId: string; initialSection: "journal" | "account" | "activity" | "fund" | "transaction" }>) {
  const props = handle.props;
  const base = `/journal-next/${encodeURIComponent(props.organizationId)}/`;
  let section = props.initialSection;
  const transactions = new Map<string, Transaction>();
  const funds = new Map<string, string>();
  const activities = new Map<string, Activity>();
  const accounts = new Map<string, Account>();
  function navigate(next: "journal" | "account" | "activity" | "fund" | "transaction") {
    section = next; error = ""; history.pushState(null, "", `${base}${next}/`); handle.update();
  }
  const journals = new Map<string, string>();
  let organizationName: string | undefined;
  let source: EventSource | undefined;
  let loading = true;
  let canCreate = false;
  let submitting = false;
  let status = "Loading organization…";
  let error = "";
  function clear(message: string) {
    organizationName = undefined; journals.clear(); accounts.clear(); activities.clear(); funds.clear(); transactions.clear(); canCreate = false; loading = true; status = message; handle.update();
  }
  function signin() {
    location.replace(`/signin?next=${encodeURIComponent(location.pathname)}`);
  }
  function connect() {
    source?.close();
    clear("Loading organization…");
    const feed = new EventSource(`${base}events`);
    source = feed;
    feed.addEventListener("open", () => clear("Loading organization…"));
    feed.addEventListener("reset", connect);
    feed.addEventListener("access-ended", () => {
      feed.close(); clear("You no longer have access to this organization."); loading = false; handle.update();
    });
    feed.addEventListener("session-ended", () => { feed.close(); clear("Sign in to continue."); signin(); });
    feed.addEventListener("organization", raw => {
      try {
        const context = JSON.parse((raw as MessageEvent<string>).data);
        if (context.id !== props.organizationId || typeof context.name !== "string") throw new Error("Invalid organization");
        organizationName = context.name; handle.update();
      } catch {
        feed.close(); clear("Could not read organization. Reload to try again."); loading = false; handle.update();
      }
    });
    feed.addEventListener("capabilities", raw => {
      canCreate = JSON.parse((raw as MessageEvent<string>).data).canCreate === true; handle.update();
    });
    for (const kind of ["JournalCreated", "JournalDeleted", "AccountCreated", "AccountRenamed", "AccountDeleted", "ActivityCreated", "FundCreated", "TransactionCreated", "TransactionEntriesModified"]) feed.addEventListener(kind, raw => {
      try {
        const event = fromJsonString(JournalEventSchema, (raw as MessageEvent<string>).data);
        if (event.organizationId !== props.organizationId) throw new Error("Wrong organization");
        applyJournalEvent(journals, event); applyAccountEvent(accounts, event); applyActivityEvent(activities, event); applyFundEvent(funds, event); applyTransactionEvent(transactions, event); handle.update();
      } catch {
        feed.close(); clear("Could not read organization. Reload to try again."); loading = false; handle.update();
      }
    });
    feed.addEventListener("replayed", () => { loading = false; status = ""; handle.update(); });
    feed.addEventListener("error", () => {
      clear("Connection interrupted. Reconnecting…");
      if (feed.readyState === EventSource.CLOSED) {
        status = "Could not open organization. Reload to try again."; handle.update();
        void fetch(`${base}events`, { signal: handle.signal, headers: { Accept: "text/event-stream" } }).then(response => {
          void response.body?.cancel();
          if (response.status === 401) signin();
          if (response.status === 403) { status = "You do not have access to this organization."; handle.update(); }
        }).catch(() => {});
      }
    });
  }
  const submit = on<HTMLFormElement, "submit">("submit", async event => {
    event.preventDefault();
    if (submitting || !canCreate) return;
    const submittedSection = section;
    const form = event.currentTarget as HTMLFormElement;
    const name = String(new FormData(form).get("name") ?? "").trim();
    if (!name) { error = "Enter a name."; handle.update(); return; }
    submitting = true; error = ""; handle.update();
    try {
      const response = await fetch(`${base}${submittedSection}/`, { method: "POST", signal: handle.signal, headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name, ...(submittedSection === "activity" ? { kind: Number(new FormData(form).get("kind")) } : {}), ...(submittedSection === "account" ? { account_type: Number(new FormData(form).get("account_type")) } : {}) }) });
      if (response.status === 401) { signin(); return; }
      if (!response.ok) throw new Error(response.status === 403 ? "You do not have permission to create records." : "Could not confirm creation. Check the list before trying again.");
      if (section === submittedSection) form.reset();
    } catch (cause) {
      if (!handle.signal.aborted) error = cause instanceof Error ? cause.message : "Could not confirm creation. Check the list before trying again.";
    } finally { submitting = false; handle.update(); }
  });
  handle.queueTask(() => {
    if (handle.signal.aborted) return;
    const popstate = () => { section = location.pathname.endsWith("/transaction/") ? "transaction" : location.pathname.endsWith("/fund/") ? "fund" : location.pathname.endsWith("/activity/") ? "activity" : location.pathname.endsWith("/account/") ? "account" : "journal"; error = ""; handle.update(); };
    window.addEventListener("popstate", popstate);
    handle.signal.addEventListener("abort", () => window.removeEventListener("popstate", popstate), { once: true });
    connect(); handle.signal.addEventListener("abort", () => source?.close(), { once: true });
  });
  return () => <OrganizationLayout organizationId={props.organizationId} organizationName={organizationName} section={section} navigate={navigate}>
    <h1 className="text-2xl font-semibold">{section === "journal" ? "Journals" : section === "account" ? "Accounts" : section === "activity" ? "Activities" : section === "fund" ? "Funds" : "Transactions"}</h1>
    {status && <p role="status">{status}</p>}
    {section === "transaction" && !loading && !status && <TransactionsPage base={base} journals={journals} accounts={accounts} activities={activities} funds={funds} transactions={transactions} canCreate={canCreate} />}
    {section === "fund" && !loading && !status && (funds.size === 0 ? <p>No funds yet.</p> : <ul className="space-y-2">{[...funds].sort((a,b) => a[1].localeCompare(b[1])).map(([id, name]) => <li key={id}>{name}</li>)}</ul>)}
    {section === "activity" && !loading && !status && (activities.size === 0 ? <p>No activities yet.</p> : <ul className="space-y-2">{[...activities].sort((a,b) => a[1].name.localeCompare(b[1].name)).map(([id, activity]) => <li key={id}>{activity.name} <span className="text-sm text-gray-500">{activity.kind === 0 ? "Income" : "Expense"}</span></li>)}</ul>)}
    {section === "account" && !loading && !status && (accounts.size === 0 ? <p>No accounts yet.</p> : <ul className="space-y-2">{[...accounts].sort((a,b) => a[1].name.localeCompare(b[1].name)).map(([id, account]) => <li key={id}>{account.name} <span className="text-sm text-gray-500">{account.accountType === 1 ? "Asset" : "Liability"}</span></li>)}</ul>)}
    {section === "journal" && !loading && !status && (journals.size === 0 ? <p>No journals yet.</p> : <ul className="space-y-2">{[...journals].sort((a, b) => a[1].localeCompare(b[1])).map(([id, name]) => <li key={id}>{name}</li>)}</ul>)}
    {section !== "transaction" && canCreate && !loading && <form key={section} mix={submit} className="space-y-3">
      <label htmlFor="journal-name" className="block">{section === "journal" ? "Journal name" : section === "account" ? "Account name" : section === "activity" ? "Activity name" : "Fund name"}</label>
      <input id="journal-name" name="name" required maxLength={64} disabled={submitting} className="rounded border p-2" />
      {section === "account" && <label className="block">Type <select name="account_type" disabled={submitting} className="rounded border p-2"><option value="1">Asset</option><option value="2">Liability</option></select></label>}
      {section === "activity" && <label className="block">Kind <select name="kind" disabled={submitting} className="rounded border p-2"><option value="0">Income</option><option value="1">Expense</option></select></label>}
      <button type="submit" disabled={submitting} className="rounded bg-indigo-600 px-4 py-2 text-white disabled:opacity-50">{submitting ? "Creating…" : (section === "journal" ? "Create journal" : section === "account" ? "Create account" : section === "activity" ? "Create activity" : "Create fund")}</button>
    </form>}
    {error && <p role="alert">{error}</p>}
  </OrganizationLayout>;
}
