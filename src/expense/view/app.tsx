import { fromJsonString } from "@bufbuild/protobuf";
import { on, type Handle } from "@remix-run/component";
import { OrganizationEventSchema } from "../../../target/proto/monkesto/organization/organization_pb";
import { ExpensePage } from "./page";
import { applyOrganizationEvent, type Organization } from "./discovery-state";

type Context = { access: string; hasOrganizations: boolean; onlyOrganizationId: string | null; selectedAvailable: boolean | null };

export function ExpenseApp(handle: Handle) {
  const organizations = new Map<string, Organization>();
  let selected = location.pathname.split("/")[2] || "";
  let onlyOrganizationId: string | null = null;
  let source: EventSource | undefined;
  let generation = 0;
  let lastId = 0n;
  let loading = true;
  let signedOut = false;
  let status = "Loading your organizations…";
  let notice = "";

  function picker(message = "") {
    selected = ""; notice = message;
    history.replaceState(null, "", "/expense/");
  }
  function selectOnlyOrganization() {
    if (selected || !onlyOrganizationId) return;
    selected = onlyOrganizationId;
    history.replaceState(null, "", `/expense/${encodeURIComponent(selected)}/`);
  }
  function clear() { organizations.clear(); lastId = 0n; loading = true; onlyOrganizationId = null; }

  async function connect() {
    const current = ++generation;
    source?.close(); clear(); status = "Loading your organizations…"; handle.update();
    try {
      const query = selected ? `?selected=${encodeURIComponent(selected)}` : "";
      const response = await fetch(`/expense/organizations/access${query}`, { cache: "no-store", signal: handle.signal });
      if (current !== generation || handle.signal.aborted) return;
      if (response.status === 401) { signedOut = true; loading = false; status = "Sign in to use Expense."; handle.update(); return; }
      if (!response.ok) throw new Error("Discovery unavailable");
      const context = await response.json() as Context;
      if (current !== generation || handle.signal.aborted) return;
      signedOut = false;
      if (selected && context.selectedAvailable === false) picker("You no longer have access to that organization's expenses.");
      onlyOrganizationId = context.onlyOrganizationId;
      selectOnlyOrganization();
      loading = context.hasOrganizations;
      status = context.hasOrganizations ? "Loading your organizations…" : "";
      const feed = new EventSource(`/expense/organizations/events?access=${encodeURIComponent(context.access)}`);
      source = feed;
      feed.addEventListener("reset", () => { if (current === generation) { feed.close(); void connect(); } });
      feed.addEventListener("session-ended", () => {
        if (current !== generation) return;
        feed.close(); generation++; clear(); loading = false; signedOut = true;
        picker(); status = "Your session ended. Sign in to continue."; handle.update();
      });
      feed.addEventListener("open", () => { if (current === generation && !loading) { status = ""; handle.update(); } });
      for (const kind of ["Created", "Deleted", "MemberAdded", "MemberRemoved"]) feed.addEventListener(kind, raw => {
        if (current !== generation) return;
        try {
          const message = raw as MessageEvent<string>;
          const id = BigInt(message.lastEventId);
          if (id <= lastId) return;
          const event = fromJsonString(OrganizationEventSchema, message.data);
          applyOrganizationEvent(organizations, event);
          if (event.change.case === "memberAdded") { loading = false; status = ""; }
          lastId = id; handle.update();
        } catch {
          feed.close(); clear(); loading = false; status = "Could not read organizations. Reload to try again."; handle.update();
        }
      });
      feed.addEventListener("error", () => {
        if (current !== generation) return;
        if (feed.readyState === EventSource.CLOSED) { clear(); loading = false; status = "Connection closed. Sign in or reload to try again."; }
        else status = "Connection interrupted. Reconnecting…";
        handle.update();
      });
      handle.update();
    } catch {
      if (current === generation && !handle.signal.aborted) { clear(); loading = false; status = "Could not load organizations. Reload to try again."; handle.update(); }
    }
  }

  function accessLost() { picker("You no longer have access to that organization's expenses."); void connect(); }
  const choose = (id: string) => on<HTMLAnchorElement, "click">("click", event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey || event.button !== 0) return;
    event.preventDefault(); selected = id; notice = "";
    history.pushState(null, "", selected ? `/expense/${encodeURIComponent(selected)}/` : "/expense/");
    handle.update();
  });
  handle.queueTask(() => {
    const navigate = () => {
      selected = location.pathname.split("/")[2] || ""; notice = "";
      if (loading) { void connect(); return; }
      if (selected && !organizations.get(selected)?.role) picker("You no longer have access to that organization's expenses.");
      selectOnlyOrganization();
      handle.update();
    };
    void connect(); window.addEventListener("popstate", navigate);
    handle.signal.addEventListener("abort", () => { generation++; source?.close(); window.removeEventListener("popstate", navigate); }, { once: true });
  });

  return () => {
    const choices = [...organizations.values()].filter(org => org.role).sort((a, b) => a.name.localeCompare(b.name));
    const current = organizations.get(selected);
    return <main className="mx-auto max-w-2xl space-y-6 px-4 py-8">
      <header className="flex flex-wrap items-center justify-between gap-4"><h1 className="text-3xl font-semibold">Monkesto Expense</h1>
        {current?.role
          ? onlyOrganizationId === current.id
            ? <span className="text-sm text-gray-500">{current.name}</span>
            : <a href="/expense/" mix={choose("")} title="Change organization" className="text-sm text-gray-500 underline">{current.name}</a>
          : <a href="/organization/" className="text-sm text-indigo-600">Manage organizations</a>}
      </header>
      {status && <p role="status">{status}</p>}
      {notice && <p role="status">{notice}</p>}
      {signedOut && <a href="/signin?next=%2Fexpense%2F" className="underline">Sign in to Monkesto</a>}
      {!signedOut && !selected && choices.length > 0 && <section className="space-y-4"><h2 className="text-xl font-semibold">Choose an organization</h2><ul className="space-y-3">{choices.map(org => <li key={org.id}><a href={`/expense/${encodeURIComponent(org.id)}/`} mix={choose(org.id)} className="block rounded-md border border-gray-300 px-4 py-3 hover:border-indigo-500 dark:border-gray-600">{org.name}</a></li>)}</ul></section>}
      {!signedOut && !loading && !status && choices.length === 0 && <p>You don’t belong to an organization with Expense access yet. Ask an organization admin for an invitation.</p>}
      {!signedOut && current?.role && <ExpensePage key={current.id} organizationId={current.id} onAccessLost={accessLost} />}
    </main>;
  };
}
