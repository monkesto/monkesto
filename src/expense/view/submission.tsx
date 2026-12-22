import { on, type Handle } from "@remix-run/component";
import { statusLabel, type RequestStatus } from "./review";

type FormContext = {
  organizationName: string;
  departments: { id: string; name: string; canApprove: boolean }[];
  canManageDepartments: boolean;
  canReview: boolean;
};

type RequestSummary = {
  id: string;
  timestamp: string;
  departmentName: string;
  amount: string;
  payee: string;
  description: string;
  delivery: string;
};

const fieldClass = "block w-full rounded-md border border-gray-400 px-3 py-2 dark:bg-gray-900";
const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function SubmissionPage(handle: Handle<{ organizationId: string }>) {
  const path = `/expense/${encodeURIComponent(handle.props.organizationId)}/`;
  const signIn = `/signin?next=${encodeURIComponent(path)}`;
  const requests = new Map<string, RequestSummary & { status: RequestStatus }>();
  const withdrawing = new Set<string>();
  const withdrawalErrors = new Map<string, string>();
  let context: FormContext | undefined;
  let source: EventSource | undefined;
  let contextError = "";
  let listStatus = "Loading your requests…";
  let submitStatus = "";
  let delivery = "pickup";
  let departmentId = "";
  let submitting = false;
  let signedOut = false;

  function sessionEnded() {
    source?.close();
    context = undefined;
    requests.clear();
    signedOut = true;
    listStatus = "Sign in to view your requests.";
    handle.update();
  }

  handle.queueTask(async () => {
    if (handle.signal.aborted) return;
    handle.signal.addEventListener("abort", () => source?.close(), { once: true });
    try {
      const response = await fetch(`${path}form`, { signal: handle.signal });
      if (response.status === 401) { sessionEnded(); return; }
      if (!response.ok) throw new Error("Form unavailable");
      const formContext: FormContext = await response.json();
      if (handle.signal.aborted) return;
      context = formContext;
      handle.update();
    } catch {
      if (handle.signal.aborted) return;
      contextError = "Could not load the expense form. Reload to try again.";
      handle.update();
      return;
    }

    const feed = new EventSource(`${path}events`);
    source = feed;
    function replaying() {
      requests.clear();
      listStatus = "Loading your requests…";
      handle.update();
    }
    feed.addEventListener("open", replaying);
    feed.addEventListener("reset", replaying);
    feed.addEventListener("session-ended", sessionEnded);
    feed.addEventListener("ExpenseSubmitted", raw => {
      try {
        const request: RequestSummary = JSON.parse((raw as MessageEvent<string>).data);
        requests.set(request.id, { ...request, status: { kind: "pending" } });
      } catch {
        listStatus = "Could not read a request update.";
      }
      handle.update();
    });
    const transitions = {
      ExpenseWithdrawn: "withdrawn",
      ExpenseApproved: "approved",
      ExpenseRejected: "rejected",
      ExpenseApprovalRevoked: "pending",
      ExpenseFulfilled: "fulfilled",
      ExpenseFulfillmentUndone: "approved",
    } as const;
    for (const event of Object.keys(transitions) as (keyof typeof transitions)[]) {
      feed.addEventListener(event, raw => {
        try {
          const { id, reason } = JSON.parse((raw as MessageEvent<string>).data) as { id: string; reason?: string };
          const request = requests.get(id);
          if (!request) throw new Error("Missing expense");
          const kind = transitions[event];
          request.status = kind === "rejected" ? { kind, reason: reason ?? "" } : { kind };
          withdrawalErrors.delete(id);
        } catch {
          listStatus = "Could not read a request update.";
        }
        handle.update();
      });
    }
    feed.addEventListener("replayed", () => {
      listStatus = "";
      handle.update();
    });
    feed.addEventListener("error", () => {
      requests.clear();
      listStatus = feed.readyState === EventSource.CLOSED
        ? "Could not load your requests. Sign in or reload to try again."
        : "Reconnecting to your requests…";
      handle.update();
    });
  });

  const changeDepartment = on<HTMLSelectElement, "change">("change", event => {
    departmentId = event.currentTarget.value;
    handle.update();
  });

  const changeDelivery = on<HTMLSelectElement, "change">("change", event => {
    delivery = event.currentTarget.value;
    handle.update();
  });

  const submit = on<HTMLFormElement, "submit">("submit", async event => {
    event.preventDefault();
    if (submitting) return;
    const form = event.currentTarget;
    const body = new FormData(form);
    submitting = true;
    submitStatus = "Submitting…";
    handle.update();
    try {
      const response = await fetch(path, { method: "POST", body, signal: handle.signal });
      if (response.status === 401) { sessionEnded(); return; }
      if (response.ok) {
        form.reset();
        delivery = "pickup";
        departmentId = "";
        submitStatus = "Expense submitted.";
      } else {
        submitStatus = await response.text() || "Could not submit the expense.";
      }
    } catch {
      submitStatus = "Could not confirm submission. Check My Requests before trying again.";
    } finally {
      submitting = false;
      if (!handle.signal.aborted) handle.update();
    }
  });

  const withdraw = (id: string) => on<HTMLButtonElement, "click">("click", async () => {
    if (withdrawing.has(id) || requests.get(id)?.status.kind !== "pending") return;
    if (!window.confirm("Withdraw this expense request?")) return;
    withdrawing.add(id);
    withdrawalErrors.delete(id);
    handle.update();
    try {
      const response = await fetch(`${path}${encodeURIComponent(id)}/withdraw`, { method: "POST", signal: handle.signal });
      if (response.status === 401) {
        sessionEnded();
      } else if (!response.ok && requests.get(id)?.status.kind === "pending") {
        withdrawalErrors.set(id, response.status === 409
          ? "This request changed. Check its status before trying again."
          : "Could not withdraw this request.");
      }
    } catch {
      if (requests.get(id)?.status.kind === "pending") {
        withdrawalErrors.set(id, "Could not confirm withdrawal. Check its status before trying again.");
      }
    } finally {
      withdrawing.delete(id);
      if (!handle.signal.aborted) handle.update();
    }
  });

  return () => (
    <main className="mx-auto max-w-2xl space-y-8 px-4 py-8">
      <header className="space-y-2">
        <a className="text-sm underline" href="/expense/">Expense organizations</a>
        {context && <p>{context.organizationName}</p>}
        <h1 className="text-3xl font-semibold">Request a check</h1>
        {context?.canReview && <a className="mr-4 text-sm underline" href={`${path}review/`}>Expense queue</a>}
        {context?.canManageDepartments && <a className="text-sm underline" href={`${path}department/`}>Manage departments</a>}
      </header>
      {contextError && <p role="alert">{contextError}</p>}
      {!context && !contextError && !signedOut && <p role="status">Loading the expense form…</p>}
      {signedOut && <a className="underline" href={signIn}>Sign in to Monkesto</a>}
      {context && context.departments.length === 0 && <p>No departments are accepting requests yet.</p>}
      {context && context.departments.length > 0 && (
        <form action={path} method="post" enctype="multipart/form-data" mix={submit}>
          <fieldset disabled={submitting} className="space-y-4">
            <label className="block space-y-1">Payee
              <input className={fieldClass} name="payee" required />
            </label>
            <div className="grid gap-4 sm:grid-cols-2">
              <label className="block space-y-1">Department
                <select className={fieldClass} name="department_id" mix={changeDepartment} required>
                  <option value="">Choose a department</option>
                  {context.departments.map(department => <option key={department.id} value={department.id}>{department.name}</option>)}
                </select>
              </label>
              <label className="block space-y-1">Amount (USD)
                <input className={fieldClass} name="amount" type="number" min="0.01" step="0.01" inputMode="decimal" required />
              </label>
            </div>
            <label className="block space-y-1">Expense description
              <textarea className={fieldClass} name="description" rows={3} required />
            </label>
            <label className="block space-y-1">Delivery
              <select className={fieldClass} name="delivery" mix={changeDelivery}>
                <option value="pickup">Pickup</option>
                <option value="mail">Mail</option>
              </select>
            </label>
            {delivery === "mail" && (
              <label className="block space-y-1">Mailing address
                <textarea className={fieldClass} name="address" rows={3} required />
              </label>
            )}
            <label className="block space-y-1">Receipts (optional)
              <input className={fieldClass} name="receipts" type="file" accept="application/pdf,image/jpeg,image/png" multiple />
              <span className="block text-sm">PDF, JPEG, or PNG. Up to 10 MiB per file.</span>
            </label>
            <button className="rounded-md bg-indigo-600 px-4 py-2 font-medium text-white disabled:opacity-50" type="submit">
              {context.departments.some(department => department.id === departmentId && department.canApprove)
                ? "Submit and approve"
                : "Submit expense"}
            </button>
          </fieldset>
          <p role="status">{submitStatus}</p>
        </form>
      )}
      <section aria-labelledby="my-requests" className="space-y-3">
        <h2 id="my-requests" className="text-2xl font-semibold">My Requests</h2>
        {listStatus && <p role="status">{listStatus}</p>}
        {!listStatus && requests.size === 0 && <p>No requests yet.</p>}
        <ul className="divide-y divide-gray-200 dark:divide-gray-700">
          {[...requests.values()].reverse().map(request => (
            <li key={request.id} className="space-y-1 py-3">
              <div className="flex flex-wrap justify-between gap-x-3">
                <span className="font-medium">{request.payee} · ${request.amount}</span>
                <span>{statusLabel[request.status.kind]}</span>
              </div>
              <p>{request.description}</p>
              <p className="text-sm">{request.departmentName} · {request.delivery} · <time dateTime={request.timestamp}>{dateTime.format(new Date(request.timestamp))}</time></p>
              {request.status.kind === "rejected" && <p className="whitespace-pre-wrap">{request.status.reason}</p>}
              {request.status.kind === "pending" && (
                <button className="text-sm underline disabled:opacity-50" type="button" disabled={withdrawing.has(request.id)} mix={withdraw(request.id)}>
                  {withdrawing.has(request.id) ? "Withdrawing…" : "Withdraw"}
                </button>
              )}
              {withdrawalErrors.has(request.id) && <p role="status">{withdrawalErrors.get(request.id)}</p>}
            </li>
          ))}
        </ul>
      </section>
    </main>
  );
}
