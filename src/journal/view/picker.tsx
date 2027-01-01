import { fromJsonString } from "@bufbuild/protobuf";
import type { Handle } from "@remix-run/component";
import { OrganizationEventSchema } from "../../../target/proto/monkesto/organization/organization_pb";
import { applyOrganizationEvent, type Organization } from "./discovery-state";
function redirectToSignIn() { location.replace(`/signin?next=${encodeURIComponent(location.pathname)}`); }
async function checkSession(signal: AbortSignal) {
  try { const response = await fetch("/journal-next/session", { signal, cache: "no-store" }); if (!signal.aborted && response.status === 401) redirectToSignIn(); } catch {}
}

export function OrganizationPicker(handle: Handle) {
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

    const feed = new EventSource("/journal-next/organizations/events");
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
        status = "Could not open Journal. Reload to try again.";
        void checkSession(handle.signal);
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
    const choices = [...organizations.values()].filter(org => org.member).sort((a, b) => a.name.localeCompare(b.name));
    return <main className="expense-page expense-page--compact">
      <header className="expense-header">
        <h1 className="expense-brand"><img className="expense-mark" src="/logo.svg" alt="" />Monkesto Journal</h1>
        <a href="/organization/" className="expense-nav">Manage organizations</a>
      </header>
      {status && <p role="status">{status}</p>}
      {!loading && choices.length > 0 && <section className="expense-panel space-y-4">
        <h2>Choose an organization</h2>
        <ul className="space-y-3">{choices.map(org => <li key={org.id}>
          <a href={`/journal-next/${encodeURIComponent(org.id)}/journal/`} className="expense-choice">{org.name}<span aria-hidden="true">→</span></a>
        </li>)}</ul>
      </section>}
      {!loading && !status && choices.length === 0 && <p>You do not belong to an organization with Journal access yet.</p>}
    </main>;
  };
}
