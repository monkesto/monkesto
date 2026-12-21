import { fromJsonString } from "@bufbuild/protobuf";
import { on, type Handle } from "@remix-run/component";
import { DepartmentCreatedSchema, type DepartmentCreated } from "../../../target/proto/monkesto/expense/expense_pb";

export function DepartmentPage(handle: Handle<{ organizationId: string }>) {
  const organizationId = handle.props.organizationId;
  const departments = new Map<string, DepartmentCreated>();
  let feed: EventSource | undefined;
  let connection = 0;
  let availability: "connecting" | "open" | "unavailable" = "connecting";
  let feedStatus = "Connecting to the department feed…";
  let createStatus = "";
  let creating = false;

  function showUnavailableFeed() {
    departments.clear();
    feedStatus = "Department feed unavailable.";
    availability = "unavailable";
    handle.update();
  }

  function connect() {
    const current = ++connection;
    feed?.close();
    departments.clear();
    availability = "connecting";
    feedStatus = "Loading departments…";
    handle.update();

    const source = new EventSource(`/expense/${encodeURIComponent(organizationId)}/department/events`);
    feed = source;
    source.addEventListener("open", () => {
      if (current !== connection) return;
      departments.clear();
      availability = "open"; feedStatus = ""; handle.update();
    });
    source.addEventListener("DepartmentCreated", raw => {
      if (current !== connection) return;
      try {
        const department = fromJsonString(DepartmentCreatedSchema, (raw as MessageEvent<string>).data, { ignoreUnknownFields: true });
        departments.set(department.id, department); feedStatus = "";
      } catch { feedStatus = "Could not read a department update."; }
      handle.update();
    });
    source.addEventListener("reset", () => {
      if (current !== connection) return;
      connect();
    });
    source.addEventListener("access-ended", () => {
      if (current !== connection) return;
      source.close(); connection++;
      showUnavailableFeed();
      feedStatus = "Only organization admins can manage departments.";
      handle.update();
    });
    source.addEventListener("session-ended", () => {
      if (current !== connection) return;
      source.close(); connection++; departments.clear(); createStatus = "";
      availability = "unavailable"; feedStatus = "Your session ended. Sign in to continue."; handle.update();
    });
    source.addEventListener("error", () => {
      if (current !== connection) return;
      if (source.readyState === EventSource.CLOSED) showUnavailableFeed();
      else {
        departments.clear();
        availability = "connecting";
        feedStatus = "Reconnecting to the department feed…";
        handle.update();
      }
    });
  }

  handle.queueTask(() => {
    if (handle.signal.aborted) return;
    connect();
    handle.signal.addEventListener("abort", () => { connection++; feed?.close(); }, { once: true });
  });

  const createDepartment = on<HTMLFormElement, "submit">("submit", async (event) => {
    event.preventDefault();
    if (creating) return;

    const form = event.currentTarget;
    const name = new FormData(form).get("name");
    if (typeof name !== "string") return;

    creating = true;
    createStatus = "Adding department…";
    handle.update();

    try {
      const response = await fetch(form.action, {
        method: form.method,
        body: new URLSearchParams({ name: name.trim() }),
        signal: handle.signal,
      });

      if (response.ok) {
        form.reset();
        createStatus = "Department added.";
      } else if (response.status === 400) {
        createStatus = "Enter a department name.";
      } else if (response.status === 401 || response.status === 403) {
        feed?.close();
        showUnavailableFeed();
      } else {
        createStatus = "Could not add the department.";
      }
    } catch {
      createStatus = "Could not confirm that the department was added.";
    } finally {
      creating = false;
      if (!handle.signal.aborted) handle.update();
    }
  });

  return () => (
    <main className="mx-auto max-w-2xl space-y-6 px-4 py-8">
      <header className="space-y-2">
        <a href={`/expense/${encodeURIComponent(organizationId)}/`} className="text-sm underline">Back to Expense</a>
        <h1 className="text-3xl font-semibold">Departments</h1>
      </header>

      <form
        action={`/expense/${encodeURIComponent(organizationId)}/department/`}
        method="post"
        className="space-y-3"
        hidden={availability !== "open"}
        mix={createDepartment}
      >
        <label htmlFor="department-name" className="block font-medium">Department name</label>
        <input
          id="department-name"
          name="name"
          type="text"
          autoComplete="off"
          className="block w-full rounded-md border border-gray-400 px-3 py-2"
          readOnly={creating}
          required
        />
        <button
          type="submit"
          className="rounded-md bg-indigo-600 px-4 py-2 font-medium text-white disabled:opacity-50"
          disabled={creating}
        >
          Add department
        </button>
        <p role="status">{createStatus}</p>
      </form>

      <section aria-labelledby="department-list-heading" className="space-y-2">
        <h2 id="department-list-heading" className="text-lg font-semibold">Department list</h2>
        <p role="status">{feedStatus}</p>
        {availability === "unavailable" && organizationId && (
          <a href="/signin?next=%2Fexpense%2F" className="underline">Sign in to Monkesto</a>
        )}
        {availability === "open" && departments.size === 0 && <p>No departments yet.</p>}
        {departments.size > 0 && (
          <ul className="divide-y divide-gray-200 dark:divide-gray-700">
            {[...departments.values()].map(department => (
              <li key={department.id} className="py-2">{department.name}</li>
            ))}
          </ul>
        )}
      </section>
    </main>
  );
}
