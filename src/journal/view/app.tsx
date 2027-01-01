import { fromJsonString } from "@bufbuild/protobuf";
import { on } from "@remix-run/component";
import type { Handle } from "@remix-run/component";
import { JournalEventSchema } from "../../../target/proto/monkesto/journal/journal_pb";
import { OrganizationLayout } from "./layout";
import { applyJournalEvent } from "./state";

export function JournalApp(handle: Handle<{ organizationId: string }>) {
  const props = handle.props;
  const path = `/journal-next/${encodeURIComponent(props.organizationId)}/journal/`;
  const journals = new Map<string, string>();
  let organizationName: string | undefined;
  let source: EventSource | undefined;
  let loading = true;
  let canCreate = false;
  let submitting = false;
  let status = "Loading journals…";
  let error = "";
  function clear(message: string) {
    organizationName = undefined; journals.clear(); canCreate = false; loading = true; status = message; handle.update();
  }
  function signin() {
    location.replace(`/signin?next=${encodeURIComponent(location.pathname)}`);
  }
  function connect() {
    source?.close();
    clear("Loading journals…");
    const feed = new EventSource(`${path}events`);
    source = feed;
    feed.addEventListener("open", () => clear("Loading journals…"));
    feed.addEventListener("reset", connect);
    feed.addEventListener("access-ended", () => {
      feed.close(); clear("You no longer have access to these journals."); loading = false; handle.update();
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
    for (const kind of ["JournalCreated", "JournalDeleted"]) feed.addEventListener(kind, raw => {
      try {
        const event = fromJsonString(JournalEventSchema, (raw as MessageEvent<string>).data);
        if (event.organizationId !== props.organizationId) throw new Error("Wrong organization");
        applyJournalEvent(journals, event); handle.update();
      } catch {
        feed.close(); clear("Could not read journals. Reload to try again."); loading = false; handle.update();
      }
    });
    feed.addEventListener("replayed", () => { loading = false; status = ""; handle.update(); });
    feed.addEventListener("error", () => {
      clear("Connection interrupted. Reconnecting…");
      if (feed.readyState === EventSource.CLOSED) {
        status = "Could not open journals. Reload to try again."; handle.update();
        void fetch(`${path}events`, { signal: handle.signal, headers: { Accept: "text/event-stream" } }).then(response => {
          void response.body?.cancel();
          if (response.status === 401) signin();
          if (response.status === 403) { status = "You do not have access to these journals."; handle.update(); }
        }).catch(() => {});
      }
    });
  }
  const submit = on<HTMLFormElement, "submit">("submit", async event => {
    event.preventDefault();
    if (submitting || !canCreate) return;
    const form = event.currentTarget as HTMLFormElement;
    const name = String(new FormData(form).get("name") ?? "").trim();
    if (!name) { error = "Enter a journal name."; handle.update(); return; }
    submitting = true; error = ""; handle.update();
    try {
      const response = await fetch(path, { method: "POST", signal: handle.signal, headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name }) });
      if (response.status === 401) { signin(); return; }
      if (!response.ok) throw new Error(response.status === 403 ? "You do not have permission to create journals." : "Could not create the journal.");
      form.reset();
    } catch (cause) {
      if (!handle.signal.aborted) error = cause instanceof Error ? cause.message : "Could not create the journal.";
    } finally { submitting = false; handle.update(); }
  });
  handle.queueTask(() => {
    if (handle.signal.aborted) return;
    connect(); handle.signal.addEventListener("abort", () => source?.close(), { once: true });
  });
  return () => <OrganizationLayout organizationId={props.organizationId} organizationName={organizationName} section="journals">
    <h1 className="text-2xl font-semibold">Journals</h1>
    {status && <p role="status">{status}</p>}
    {!loading && !status && (journals.size === 0 ? <p>No journals yet.</p> : <ul className="space-y-2">{[...journals].sort((a, b) => a[1].localeCompare(b[1])).map(([id, name]) => <li key={id}>{name}</li>)}</ul>)}
    {canCreate && !loading && <form mix={submit} className="space-y-3">
      <label htmlFor="journal-name" className="block">Journal name</label>
      <input id="journal-name" name="name" required maxLength={64} disabled={submitting} className="rounded border p-2" />
      <button type="submit" disabled={submitting} className="rounded bg-indigo-600 px-4 py-2 text-white disabled:opacity-50">{submitting ? "Creating…" : "Create journal"}</button>
    </form>}
    {error && <p role="alert">{error}</p>}
  </OrganizationLayout>;
}
