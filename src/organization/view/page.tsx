import { fromJsonString } from "@bufbuild/protobuf";
import { on, type Handle } from "@remix-run/component";
import { OrganizationEventSchema, type OrganizationEvent } from "../../../target/proto/monkesto/organization/organization_pb";

type Session = { userId: string; email: string; globalAdmin: boolean; access: string };
type Invitation = { id: string; recipient: string; roles: string[]; mine: boolean };
type Member = { id: string; email: string; roles: string[] };
type JoinCode = { id: string; issuedAt: string; path: string };
type Organization = { id: string; name: string; members: Map<string, Member>; owners: Set<string>; invitations: Map<string, Invitation>; joinCodes: Map<string, JoinCode> };
const roleOptions = [
  { value: "member", label: "Member" },
  { value: "admin", label: "Admin" },
  { value: "both", label: "Member and Admin" },
  { value: "none", label: "No roles" },
];

const eventNames = ["Created", "Deleted", "UserInvitedById", "UserInvitedByEmail", "InvitationAccepted", "InvitationRevoked", "MemberAdded", "MemberRemoved", "MemberRoleChanged", "RoleAssigned", "RoleUnassigned", "OwnerAdded", "OwnerRemoved", "JoinCodePublished", "JoinCodeUnpublished"];
const inputClass = "w-full rounded-md border border-gray-300 bg-transparent px-3 py-2 dark:border-gray-600";
const buttonClass = "rounded-md bg-indigo-600 px-4 py-2 text-white disabled:opacity-50";

export function OrganizationsPage(handle: Handle) {
  const organizations = new Map<string, Organization>();
  let session: Session | undefined;
  let feed: EventSource | undefined;
  let ready = false;
  let signedOut = false;
  let status = "Connecting to your organizations…";
  let notice = "";
  let busy = false;
  let selected = location.pathname.split("/")[2] || "";
  let lastId = 0n;
  let connection = 0;

  function clear() { organizations.clear(); lastId = 0n; ready = false; }
  function apply(event: OrganizationEvent) {
    const id = event.organizationId;
    if (event.change.case === "created") organizations.set(id, { id, name: event.change.value.name, members: new Map(), owners: new Set(), invitations: new Map(), joinCodes: new Map() });
    else if (event.change.case === "deleted") organizations.delete(id);
    else {
      const org = organizations.get(id);
      if (!org) throw new Error("Organization history is incomplete");
      const change = event.change;
      switch (change.case) {
        case "memberAdded": org.members.set(change.value.memberId, { id: change.value.memberId, email: change.value.email, roles: change.value.legacyRoles }); break;
        case "memberRoleChanged": {
          const member = org.members.get(change.value.memberId);
          if (member) member.roles = change.value.role ? [change.value.role] : [];
          break;
        }
        case "ownerAdded": org.owners.add(change.value.ownerId); break;
        case "ownerRemoved": org.owners.delete(change.value.ownerId); break;
        case "roleAssigned": {
          const member = org.members.get(change.value.memberId);
          if (member && !member.roles.includes(change.value.role)) member.roles.push(change.value.role);
          break;
        }
        case "roleUnassigned": {
          const member = org.members.get(change.value.memberId);
          const role = change.value.role;
          if (member) member.roles = member.roles.filter(assigned => assigned !== role);
          break;
        }
        case "memberRemoved": org.members.delete(change.value.memberId); break;
        case "userInvitedById": org.invitations.set(change.value.inviteId, { id: change.value.inviteId, recipient: change.value.inviteeId, roles: change.value.roles, mine: change.value.inviteeId === session?.userId }); break;
        case "userInvitedByEmail": org.invitations.set(change.value.inviteId, { id: change.value.inviteId, recipient: change.value.inviteeEmail, roles: change.value.roles, mine: change.value.inviteeEmail === session?.email }); break;
        case "joinCodePublished": {
          const seconds = event.timestamp?.seconds;
          const issuedAt = seconds === undefined ? "" : new Date(Number(seconds) * 1000).toLocaleString();
          org.joinCodes.set(change.value.joinCodeId, { id: change.value.joinCodeId, issuedAt, path: change.value.path });
          break;
        }
        case "joinCodeUnpublished": org.joinCodes.delete(change.value.joinCodeId); break;
        case "invitationAccepted": case "invitationRevoked": org.invitations.delete(change.value.inviteId); break;
      }
    }
  }

  async function connect() {
    const generation = ++connection;
    feed?.close();
    clear();
    status = "Loading your organizations…";
    handle.update();
    try {
      const response = await fetch("/organization/session", { signal: handle.signal, cache: "no-store" });
      if (generation !== connection || handle.signal.aborted) return;
      if (response.status === 401) { signedOut = true; session = undefined; status = "Sign in to manage your organizations."; handle.update(); return; }
      if (!response.ok) throw new Error("Session unavailable");
      session = await response.json() as Session;
      if (generation !== connection || handle.signal.aborted) return;
      signedOut = false;
      const source = new EventSource(`/organization/events?access=${encodeURIComponent(session.access)}`);
      feed = source;
      source.addEventListener("session-ended", () => {
        if (generation !== connection) return;
        source.close(); connection++; clear(); session = undefined;
        signedOut = true; notice = ""; busy = false;
        status = "Your session ended. Sign in to continue."; handle.update();
      });
      source.addEventListener("reset", () => {
        if (generation !== connection) return;
        source.close();
        void connect();
      });
      source.addEventListener("open", () => { if (generation === connection) { ready = true; status = ""; handle.update(); } });
      for (const name of eventNames) source.addEventListener(name, raw => {
        if (generation !== connection) return;
        try {
          const message = raw as MessageEvent<string>;
          const id = BigInt(message.lastEventId);
          if (id <= lastId) return;
          apply(fromJsonString(OrganizationEventSchema, message.data));
          lastId = id;
          handle.update();
        } catch {
          source.close(); clear(); status = "Could not read organization updates. Reload to try again."; handle.update();
        }
      });
      source.addEventListener("error", () => {
        if (generation !== connection) return;
        if (source.readyState === EventSource.CLOSED) {
          clear(); session = undefined; status = "Connection closed. Reload to sign in or reconnect.";
        } else status = "Connection interrupted. Reconnecting…";
        handle.update();
      });
    } catch {
      if (generation === connection && !handle.signal.aborted) { clear(); status = "Could not load organizations. Reload to try again."; handle.update(); }
    }
  }

  handle.queueTask(() => {
    void connect();
    const navigate = () => { selected = location.pathname.split("/")[2] || ""; handle.update(); };
    window.addEventListener("popstate", navigate);
    handle.signal.addEventListener("abort", () => { connection++; feed?.close(); window.removeEventListener("popstate", navigate); }, { once: true });
  });

  const choose = (id: string) => on<HTMLAnchorElement, "click">("click", event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey || event.button !== 0) return;
    event.preventDefault(); selected = id; history.pushState(null, "", id ? `/organization/${id}` : "/organization/"); notice = ""; handle.update();
  });

  const submit = on<HTMLFormElement, "submit">("submit", async event => {
    event.preventDefault();
    if (busy || !ready) return;
    const form = event.currentTarget;
    const data = new URLSearchParams();
    for (const [key, value] of new FormData(form)) if (typeof value === "string") data.append(key, value.trim());
    busy = true; notice = "Saving…"; handle.update();
    try {
      const response = await fetch(form.action, { method: "POST", body: data, signal: handle.signal, headers: { "X-Monkesto-Request": "1" } });
      if (response.ok) {
        notice = form.dataset.success || "Saved.";
        if (form.dataset.reset === "true") form.reset();
      } else if (response.status === 401 || response.status === 403) {
        notice = "You don’t have permission to do that. Sign in again if your session expired.";
        void connect();
      } else {
        notice = (await response.text()).trim() || "Could not save. Please try again.";
      }
    } catch { notice = "Could not confirm the result. Check the list before trying again."; }
    finally { busy = false; if (!handle.signal.aborted) handle.update(); }
  });

  return () => {
    const org = organizations.get(selected);
    const myMembership = org?.members.get(session?.userId || "");
    const isOwner = org?.owners.has(session?.userId || "") ?? false;
    const canAddOwners = isOwner || session?.globalAdmin === true;
    const eligibleOwners = org ? [...org.members.values()].filter(member =>
      !org.owners.has(member.id)
    ) : [];
    const isAdmin = myMembership?.roles.includes("admin") ?? false;
    const hasMemberRole = myMembership?.roles.includes("member") ?? false;
    const myRoles = isAdmin ? (hasMemberRole ? "both" : "admin") : (hasMemberRole ? "member" : "none");
    const canManage = isAdmin || session?.globalAdmin === true;
    const ordered = [...organizations.values()].sort((a, b) => a.name.localeCompare(b.name));
    return (
      <main className="mx-auto max-w-5xl space-y-8 px-4 py-8">
        <header className="flex flex-wrap items-center justify-between gap-4 border-b border-gray-200 pb-6 dark:border-gray-700">
          <div><a href="/organization/" mix={choose("")} className="text-sm text-indigo-600">Monkesto</a><h1 className="mt-1 text-3xl font-semibold">Organizations</h1></div>
          <nav className="flex gap-4 text-sm">{session && <><span>{session.email}</span><form action="/signout" method="post"><button type="submit">Sign out</button></form></>}{signedOut && <a href="/signin?next=/organization/">Sign in</a>}</nav>
        </header>
        {status && <p role="status">{status}</p>}
        {notice && <p role="status" aria-live="polite" className="rounded-md bg-gray-100 p-3 dark:bg-gray-800">{notice}</p>}
        {signedOut && <a className={buttonClass} href="/signin?next=/organization/">Sign in</a>}
        {ready && session && (
          <div className="grid gap-8 md:grid-cols-[16rem_1fr]">
            <aside className="space-y-4">
              <h2 className="text-lg font-semibold">{session.globalAdmin ? "All organizations" : "Your organizations"}</h2>
              {ordered.length === 0 && <p className="text-sm text-gray-500">You don’t belong to an organization yet. An organization admin can invite you.</p>}
              <ul className="space-y-2">{ordered.map(item => <li key={item.id}><a href={`/organization/${item.id}`} mix={choose(item.id)} aria-current={selected === item.id ? "page" : undefined} className={`block rounded-md border p-3 ${selected === item.id ? "border-indigo-500" : "border-gray-200 dark:border-gray-700"}`}>{item.name}</a></li>)}</ul>
              <a href="/organization/" mix={choose("")} className="text-sm text-indigo-600">Overview</a>
            </aside>
            <div className="space-y-8">
              {!selected && <section className="space-y-4"><h2 className="text-xl font-semibold">Welcome</h2><p>Select an organization to see your membership and invitations.</p>
                {ordered.some(item => [...item.invitations.values()].some(invite => invite.mine)) && <p>You have pending invitations. Select an organization to accept.</p>}
              </section>}
              {!selected && session.globalAdmin && <section className="space-y-4 rounded-lg border border-gray-200 p-5 dark:border-gray-700">
                <h2 className="text-xl font-semibold">Create an organization</h2><p className="text-sm text-gray-500">Invite its first admin by email. They can create an account when accepting.</p>
                <form action="/createorg" method="post" mix={submit} data-success="Organization created and admin invitation sent." data-reset="true" className="space-y-4">
                  <label className="block space-y-1"><span>Name</span><input className={inputClass} name="name" required maxLength={64} /></label>
                  <label className="block space-y-1"><span>Initial admin email</span><input className={inputClass} name="admin_email" type="email" required /></label>
                  <button className={buttonClass} disabled={busy}>Create and invite admin</button>
                </form>
              </section>}
              {selected && !org && <p>This organization is unavailable or you no longer have access to it.</p>}
              {org && <>
                <section className="space-y-2"><h2 className="text-2xl font-semibold">{org.name}</h2>{myMembership && <a className={buttonClass} href={`/journal/${org.id}`}>Journals</a>}{myMembership && <p>{myMembership.roles.length ? `Your roles: ${myMembership.roles.join(", ")}` : "You’re a member with no assigned roles."}</p>}</section>
                {[...org.invitations.values()].filter(invite => invite.mine).map(invite => <section key={invite.id} className="space-y-3 rounded-lg border border-indigo-300 p-5"><h3 className="text-lg font-semibold">Your invitation</h3><p>{invite.roles.length ? `Offered roles: ${invite.roles.join(", ")}` : "This invitation includes membership."}</p><form action="/organization/invitations/accept" method="post" mix={submit} data-success="Invitation accepted."><input type="hidden" name="organization_id" value={org.id} /><input type="hidden" name="invite_id" value={invite.id} /><button className={buttonClass} disabled={busy}>Accept invitation</button></form></section>)}
                {(myMembership || isOwner || session.globalAdmin) && <section className="space-y-3"><h3 className="text-lg font-semibold">{canManage || isOwner ? "Members" : "Your membership"}</h3><ul className="divide-y divide-gray-200 dark:divide-gray-700">{[...org.members.values()].map(member => <li key={member.id} className="flex justify-between gap-4 py-3"><span>{member.email || member.id}{member.id === session?.userId ? " (you)" : ""}</span><span className="capitalize">{member.roles.join(", ") || "No roles"}</span></li>)}</ul>{org.members.size === 0 && <p>No members yet.</p>}</section>}
                {(canManage || isOwner) && <section className="space-y-3">
                  <h3 className="text-lg font-semibold">Owners</h3>
                  {org.owners.size === 0 && <p>No owners yet.</p>}
                  {org.owners.size > 0 && <ul className="space-y-2">
                    {[...org.owners].map(ownerId => <li key={ownerId} className="flex flex-wrap items-center justify-between gap-2">
                      <span>{org.members.get(ownerId)?.email || ownerId}{ownerId === session?.userId ? " (you)" : ""}</span>
                      {isOwner && org.owners.size > 1 && <form action={`/organization/${org.id}/owners`} method="post" mix={submit} data-success="Owner removed.">
                        <input type="hidden" name="owner_id" value={ownerId} />
                        <input type="hidden" name="action" value="remove" />
                        <button type="submit" className="text-sm text-red-600 disabled:opacity-50" disabled={busy}>Remove owner</button>
                      </form>}
                    </li>)}
                  </ul>}
                  {canAddOwners && eligibleOwners.length > 0 && <form action={`/organization/${org.id}/owners`} method="post" mix={submit} data-success="Owner added." data-reset="true" className="space-y-2">
                    <input type="hidden" name="action" value="add" />
                    <label className="block space-y-1">
                      <span>Organization member</span>
                      <select name="owner_id" className={inputClass} required>
                        <option value="">Choose a member</option>
                        {eligibleOwners.map(member => <option key={member.id} value={member.id}>{member.email || member.id}</option>)}
                      </select>
                    </label>
                    <button type="submit" className={buttonClass} disabled={busy}>Add owner</button>
                  </form>}
                  {canAddOwners && eligibleOwners.length === 0 && <p>No other active members are available.</p>}
                </section>}
                {isOwner && myMembership && <section className="space-y-3">
                  <h3 className="text-lg font-semibold">Your organization roles</h3>
                  <form key={myRoles} action={`/organization/${org.id}/own-role`} method="post" mix={submit} data-success="Your roles were updated." className="space-y-2">
                    <label className="block space-y-1">
                      <span>Roles</span>
                      <select name="roles" className={inputClass}>
                        {roleOptions.map(({ value, label }) => <option key={value} value={value} selected={myRoles === value}>{label}</option>)}
                      </select>
                    </label>
                    <button type="submit" className={buttonClass} disabled={busy}>Save my roles</button>
                  </form>
                </section>}
                {canManage && <section className="space-y-4"><h3 className="text-lg font-semibold">Invite someone</h3><form action="/inviteorgmember" method="post" mix={submit} data-success="Invitation sent." data-reset="true" className="space-y-4"><input type="hidden" name="organization_id" value={org.id} /><label className="block space-y-1"><span>Email</span><input className={inputClass} name="invitee_email" type="email" required /></label><label className="block space-y-1"><span>Roles</span><select className={inputClass} name="role">{roleOptions.map(({ value, label }) => <option key={value} value={value}>{label}</option>)}</select></label><button className={buttonClass} disabled={busy}>Send invitation</button></form></section>}
                {canManage && <section className="space-y-3">
                  <h3 className="text-lg font-semibold">Join links</h3>
                  <form action="/organization/join-codes/issue" method="post" mix={submit} data-success="Join link created.">
                    <input type="hidden" name="organization_id" value={org.id} />
                    <button className={buttonClass} disabled={busy}>Create join link</button>
                  </form>
                  {org.joinCodes.size === 0 && <p>No active join links.</p>}
                  <ul className="space-y-2">{[...org.joinCodes.values()].map(code => <li key={code.id} className="space-y-2 rounded-md border border-gray-200 p-3 dark:border-gray-700">
                    <div className="flex items-center justify-between gap-3">
                      <span>Created {code.issuedAt}</span>
                      <form action="/organization/join-codes/revoke" method="post" mix={submit} data-success="Join link revoked.">
                        <input type="hidden" name="organization_id" value={org.id} />
                        <input type="hidden" name="join_code_id" value={code.id} />
                        <button className="text-sm text-red-600 disabled:opacity-50" disabled={busy}>Revoke</button>
                      </form>
                    </div>
                    {code.path
                      ? <label className="block space-y-1">
                          <span className="text-sm">Join URL</span>
                          <input className={inputClass} readOnly value={new URL(code.path, location.origin).href} />
                        </label>
                      : <p role="status" className="text-sm">Join URL unavailable.</p>}
                  </li>)}</ul>
                </section>}
                {(canManage || session.globalAdmin) && <section className="space-y-3"><h3 className="text-lg font-semibold">Pending invitations</h3>{org.invitations.size === 0 && <p>No pending invitations.</p>}<ul className="space-y-3">{[...org.invitations.values()].map(invite => <li key={invite.id} className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-gray-200 p-3 dark:border-gray-700"><div><p>{invite.recipient}</p><p className="text-sm text-gray-500 capitalize">{invite.roles.join(", ") || "No roles"}</p></div>{canManage && <form action="/organization/invitations/revoke" method="post" mix={submit} data-success="Invitation revoked."><input type="hidden" name="organization_id" value={org.id} /><input type="hidden" name="invite_id" value={invite.id} /><button disabled={busy} className="text-sm text-red-600 disabled:opacity-50">Revoke</button></form>}</li>)}</ul></section>}
              </>}
            </div>
          </div>
        )}
      </main>
    );
  };
}
