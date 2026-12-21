import { fromJsonString } from "@bufbuild/protobuf";
import type { Handle } from "@remix-run/component";
import { OrganizationEventSchema } from "../../../target/proto/monkesto/organization/organization_pb";
import { applyOrganizationEvent, type Organization } from "./discovery-state";

export function ExpenseApp(handle: Handle) {
  const organizations = new Map<string, Organization>();
  let source: EventSource | undefined;
  let loading = true;
  let signedOut = false;
  let status = "Loading your organizations…";

  function connect() {
    source?.close();
    organizations.clear();
    loading = true;
    status = "Loading your organizations…";
    handle.update();

    const feed = new EventSource("/expense/organizations/events");
    source = feed;
    feed.addEventListener("open", () => {
      organizations.clear();
      loading = true;
      signedOut = false;
      status = "Loading your organizations…";
      handle.update();
    });
    feed.addEventListener("reset", connect);
    feed.addEventListener("session-ended", () => {
      feed.close();
      organizations.clear();
      loading = false;
      signedOut = true;
      status = "Your session ended. Sign in to continue.";
      handle.update();
    });
    for (const kind of ["Created", "Deleted", "MemberAdded", "MemberRemoved"]) {
      feed.addEventListener(kind, raw => {
        try {
          const event = fromJsonString(OrganizationEventSchema, (raw as MessageEvent<string>).data);
          applyOrganizationEvent(organizations, event);
        } catch {
          feed.close();
          organizations.clear();
          loading = false;
          status = "Could not read organizations. Reload to try again.";
          handle.update();
        }
      });
    }
    feed.addEventListener("replayed", () => {
      loading = false;
      status = "";
      handle.update();
    });
    feed.addEventListener("error", () => {
      organizations.clear();
      if (feed.readyState === EventSource.CLOSED) {
        loading = false;
        signedOut = true;
        status = "Could not open Expense. Sign in or reload to try again.";
      } else {
        loading = true;
        status = "Connection interrupted. Reconnecting…";
      }
      handle.update();
    });
  }

  handle.queueTask(() => {
    if (handle.signal.aborted) return;
    connect();
    handle.signal.addEventListener("abort", () => source?.close(), { once: true });
  });

  return () => {
    const choices = [...organizations.values()].filter(org => org.role).sort((a, b) => a.name.localeCompare(b.name));
    return <main className="mx-auto max-w-2xl space-y-6 px-4 py-8">
      <header className="flex flex-wrap items-center justify-between gap-4">
        <h1 className="text-3xl font-semibold">Monkesto Expense</h1>
        <a href="/organization/" className="text-sm text-indigo-600">Manage organizations</a>
      </header>
      {status && <p role="status">{status}</p>}
      {signedOut && <a href="/signin?next=%2Fexpense%2F" className="underline">Sign in to Monkesto</a>}
      {!loading && choices.length > 0 && <section className="space-y-4">
        <h2 className="text-xl font-semibold">Choose an organization</h2>
        <ul className="space-y-3">{choices.map(org => <li key={org.id}>
          <a href={`/expense/${encodeURIComponent(org.id)}/`} className="block rounded-md border border-gray-300 px-4 py-3 hover:border-indigo-500 dark:border-gray-600">{org.name}</a>
        </li>)}</ul>
      </section>}
      {!loading && !status && choices.length === 0 && <p>Open the check request link shared by your organization.</p>}
    </main>;
  };
}
