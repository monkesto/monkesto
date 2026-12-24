import { fromJsonString } from "@bufbuild/protobuf";
import type { Handle } from "@remix-run/component";
import { OrganizationEventSchema } from "../../../target/proto/monkesto/organization/organization_pb";
import { applyOrganizationEvent, type Organization } from "./discovery-state";
import { checkExpenseSession, redirectToSignIn } from "./session";

export function ExpenseApp(handle: Handle) {
  const organizations = new Map<string, Organization>();
  let source: EventSource | undefined;
  let loading = true;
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
      status = "Loading your organizations…";
      handle.update();
    });
    feed.addEventListener("reset", connect);
    feed.addEventListener("session-ended", () => {
      feed.close();
      organizations.clear();
      loading = false;
      handle.update();
      redirectToSignIn();
    });
    for (const kind of ["Created", "Deleted", "MemberAdded", "MemberRemoved", "MemberRoleChanged"]) {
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
        status = "Could not open Expense. Reload to try again.";
        void checkExpenseSession(handle.signal);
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
    return <main className="expense-page expense-page--compact">
      <header className="expense-header">
        <h1 className="expense-brand"><img className="expense-mark" src="/logo.svg" alt="" />Monkesto Expense</h1>
        <a href="/organization/" className="expense-nav">Manage organizations</a>
      </header>
      {status && <p role="status">{status}</p>}
      {!loading && choices.length > 0 && <section className="expense-panel space-y-4">
        <h2>Choose an organization</h2>
        <ul className="space-y-3">{choices.map(org => <li key={org.id}>
          <a href={`/expense/${encodeURIComponent(org.id)}/`} className="expense-choice">{org.name}<span aria-hidden="true">→</span></a>
        </li>)}</ul>
      </section>}
      {!loading && !status && choices.length === 0 && <p>Open the check request link shared by your organization.</p>}
    </main>;
  };
}
