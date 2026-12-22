import { fromJsonString } from "@bufbuild/protobuf";
import { on, type Handle } from "@remix-run/component";
import { DepartmentCreatedSchema, type DepartmentCreated } from "../../../target/proto/monkesto/expense/expense_pb";

type RosterEntry = { userId: string; email: string | null; currentMember: boolean };
type ApproverChange = { departmentId: string; userId: string };

export function DepartmentPage(handle: Handle<{ organizationId: string }>) {
  const organizationId = handle.props.organizationId;
  const departments = new Map<string, DepartmentCreated>();
  const assignments = new Map<string, Set<string>>();
  const treasurers = new Set<string>();
  const updating = new Set<string>();
  const assignmentErrors = new Map<string, string>();
  const departmentPath = `/expense/${encodeURIComponent(organizationId)}/department/`;
  const treasuryPath = `${departmentPath}treasury-access`;
  const approverPath = (id: string) => `${departmentPath}${encodeURIComponent(id)}/approver`;
  let roster: Map<string, RosterEntry> | undefined;
  let feed: EventSource | undefined;
  let connection = 0;
  let availability: "connecting" | "open" | "unavailable" = "connecting";
  let feedStatus = "Connecting to the department feed…";
  let createStatus = "";
  let creating = false;

  function clearDepartments() {
    departments.clear();
    assignments.clear();
    treasurers.clear();
    assignmentErrors.clear();
    roster = undefined;
  }

  function showUnavailableFeed() {
    clearDepartments();
    feedStatus = "Department feed unavailable.";
    availability = "unavailable";
    handle.update();
  }

  function connect() {
    const current = ++connection;
    feed?.close();
    clearDepartments();
    availability = "connecting";
    feedStatus = "Loading departments…";
    handle.update();

    const source = new EventSource(`${departmentPath}events`);
    feed = source;
    source.addEventListener("open", () => {
      if (current !== connection) return;
      clearDepartments();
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
    for (const kind of ["DepartmentApproverAssigned", "DepartmentApproverRemoved"]) {
      source.addEventListener(kind, raw => {
        if (current !== connection) return;
        try {
          const { departmentId, userId }: ApproverChange = JSON.parse((raw as MessageEvent<string>).data);
          if (kind === "DepartmentApproverAssigned") {
            const approvers = assignments.get(departmentId) ?? new Set<string>();
            approvers.add(userId);
            assignments.set(departmentId, approvers);
          } else {
            assignments.get(departmentId)?.delete(userId);
          }
          assignmentErrors.delete(approverPath(departmentId));
        } catch { feedStatus = "Could not read an approver update."; }
        handle.update();
      });
    }
    for (const kind of ["TreasuryAccessGranted", "TreasuryAccessRemoved"]) {
      source.addEventListener(kind, raw => {
        if (current !== connection) return;
        try {
          const { userId }: { userId: string } = JSON.parse((raw as MessageEvent<string>).data);
          if (kind === "TreasuryAccessGranted") treasurers.add(userId);
          else treasurers.delete(userId);
          assignmentErrors.delete(treasuryPath);
        } catch { feedStatus = "Could not read a treasury access update."; }
        handle.update();
      });
    }
    source.addEventListener("DepartmentRoster", raw => {
      if (current !== connection) return;
      try {
        const entries: RosterEntry[] = JSON.parse((raw as MessageEvent<string>).data);
        roster = new Map(entries.map(entry => [entry.userId, entry]));
      } catch { feedStatus = "Could not read the organization roster."; }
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
      source.close(); connection++; clearDepartments(); createStatus = "";
      availability = "unavailable"; feedStatus = "Your session ended. Sign in to continue."; handle.update();
    });
    source.addEventListener("error", () => {
      if (current !== connection) return;
      if (source.readyState === EventSource.CLOSED) showUnavailableFeed();
      else {
        clearDepartments();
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

  async function setAssignment(target: string, userId: string, assigned: boolean) {
    if (!userId || updating.has(target)) return false;
    const current = connection;
    updating.add(target);
    assignmentErrors.delete(target);
    handle.update();
    try {
      const response = await fetch(target, {
        method: "POST",
        body: new URLSearchParams({ user_id: userId, assigned: String(assigned) }),
        signal: handle.signal,
      });
      if (current !== connection) return false;
      if (response.ok) return true;
      if (response.status === 401 || response.status === 403) {
        feed?.close();
        showUnavailableFeed();
      } else {
        assignmentErrors.set(target, await response.text() || "Could not update the assignment.");
      }
    } catch {
      if (current === connection) assignmentErrors.set(target, "Could not confirm the assignment change.");
    } finally {
      updating.delete(target);
      if (!handle.signal.aborted) handle.update();
    }
    return false;
  }

  const assignMember = (target: string) => on<HTMLFormElement, "submit">("submit", async event => {
    event.preventDefault();
    const form = event.currentTarget;
    const id = new FormData(form).get("user_id");
    if (typeof id === "string" && await setAssignment(target, id, true)) form.reset();
  });

  const removeMember = (target: string, userId: string) => on<HTMLButtonElement, "click">("click", () => {
    void setAssignment(target, userId, false);
  });

  function assignmentControls(target: string, ids: Set<string>, role: "approver" | "treasurer") {
    const available = [...(roster?.values() ?? [])]
      .filter(member => member.currentMember && member.email && !ids.has(member.userId))
      .sort((a, b) => (a.email ?? "").localeCompare(b.email ?? ""));
    const busy = updating.has(target);
    return <>
      {ids.size > 0 ? (
        <ul aria-label={`Assigned ${role}s`} className="space-y-2">
          {[...ids].map(id => {
            const member = roster?.get(id);
            return <li key={id} className="flex flex-wrap items-baseline justify-between gap-x-3">
              <span>{member?.email ?? id}
                {roster && !member?.currentMember && (
                  <span className="block text-sm text-gray-600 dark:text-gray-300">Active assignment · Not currently an organization member</span>
                )}
              </span>
              <button type="button" className="text-sm underline disabled:opacity-50" disabled={busy} mix={removeMember(target, id)} aria-label={`Remove ${role} ${member?.email ?? id}`}>Remove</button>
            </li>;
          })}
        </ul>
      ) : roster && <p className="text-sm">No {role}s assigned.</p>}
      {available.length > 0 ? (
        <form className="flex flex-wrap items-end gap-3" mix={assignMember(target)}>
          <label className="block grow text-sm">Organization member
            <select name="user_id" className="block w-full rounded-md border border-gray-400 px-3 py-2 dark:bg-gray-900" required disabled={busy}>
              <option value="">Choose a member</option>
              {available.map(member => <option key={member.userId} value={member.userId}>{member.email}</option>)}
            </select>
          </label>
          <button type="submit" className="rounded-md border border-gray-400 px-3 py-2 text-sm disabled:opacity-50" disabled={busy}>{role === "approver" ? "Assign approver" : "Grant treasury access"}</button>
        </form>
      ) : roster && (
        <p className="text-sm text-gray-600 dark:text-gray-300">
          No other current members to assign. <a className="underline" href={`/organization/${encodeURIComponent(organizationId)}`}>Manage organization members</a>
        </p>
      )}
      {assignmentErrors.has(target) && <p role="status">{assignmentErrors.get(target)}</p>}
    </>;
  }

  function approversFor(department: DepartmentCreated) {
    return <li key={department.id} className="space-y-3 py-4">
      <h3 className="font-semibold">{department.name}</h3>
      {assignmentControls(approverPath(department.id), assignments.get(department.id) ?? new Set(), "approver")}
    </li>;
  }

  return () => (
    <main className="mx-auto max-w-2xl space-y-6 px-4 py-8">
      <header className="space-y-2">
        <a href={`/expense/${encodeURIComponent(organizationId)}/`} className="text-sm underline">Back to Expense</a>
        <h1 className="text-3xl font-semibold">Departments</h1>
      </header>

      <form
        action={departmentPath}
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
            {[...departments.values()].map(approversFor)}
          </ul>
        )}
      </section>
      {roster && (
        <section className="space-y-3" aria-labelledby="treasury-access">
          <h2 id="treasury-access" className="text-lg font-semibold">Treasury access</h2>
          <p className="text-sm">Grant treasury access to members who write checks. Admins can grant it to themselves.</p>
          {assignmentControls(treasuryPath, treasurers, "treasurer")}
        </section>
      )}
    </main>
  );
}
