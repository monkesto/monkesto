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

const fieldClass = "expense-field";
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
    <main className="expense-page">
      <header className="expense-header">
        <a className="expense-brand expense-back" href="/expense/"><img className="expense-mark" src="/logo.svg" alt="" /><span>Expense organizations</span></a>
        {context && <p className="expense-context">{context.organizationName}</p>}
        <h1>Request a check</h1>
        {(context?.canReview || context?.canManageDepartments) && <nav className="expense-nav" aria-label="Expense">
          {context?.canReview && <a href={`${path}review/`}>Expense queue</a>}
          {context?.canManageDepartments && <a href={`${path}department/`}>Manage departments</a>}
        </nav>}
      </header>
      <div className="expense-columns">
        <div className="space-y-3">
          {contextError && <p role="alert">{contextError}</p>}
          {!context && !contextError && !signedOut && <p role="status">Loading the expense form…</p>}
          {signedOut && <a className="underline" href={signIn}>Sign in to Monkesto</a>}
          {context && context.departments.length === 0 && <p>No departments are accepting requests yet.</p>}
          {context && context.departments.length > 0 && (
            <form className="expense-panel" action={path} method="post" enctype="multipart/form-data" mix={submit}>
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
                  <span className="block expense-meta">PDF, JPEG, or PNG. Up to 10 MiB per file.</span>
                </label>
                <button className="expense-button expense-button--primary" type="submit">
                  {context.departments.some(department => department.id === departmentId && department.canApprove)
                    ? "Submit and approve"
                    : "Submit expense"}
                </button>
              </fieldset>
              <p className="expense-feedback" role="status">{submitStatus}</p>
            </form>
          )}
        </div>
        <section aria-labelledby="my-requests" className="expense-panel space-y-3">
          <h2 id="my-requests">My requests</h2>
          {listStatus && <p role="status">{listStatus}</p>}
          {!listStatus && requests.size === 0 && <p>No requests yet.</p>}
          <ul className="expense-list">
            {[...requests.values()].reverse().map(request => (
              <li key={request.id} className="space-y-1">
                <div className="expense-row-title">
                  <span className="font-medium">{request.payee} · ${request.amount}</span>
                  <span className="expense-status" data-status={request.status.kind}>{statusLabel[request.status.kind]}</span>
                </div>
                <p>{request.description}</p>
                <p className="expense-meta">{request.departmentName} · {request.delivery} · <time dateTime={request.timestamp}>{dateTime.format(new Date(request.timestamp))}</time></p>
                {request.status.kind === "rejected" && <p className="whitespace-pre-wrap">{request.status.reason}</p>}
                {request.status.kind === "pending" && (
                  <button className="expense-text-button" type="button" disabled={withdrawing.has(request.id)} mix={withdraw(request.id)}>
                    {withdrawing.has(request.id) ? "Withdrawing…" : "Withdraw"}
                  </button>
                )}
                {withdrawalErrors.has(request.id) && <p role="status">{withdrawalErrors.get(request.id)}</p>}
              </li>
            ))}
          </ul>
        </section>
      </div>
    </main>
  );
}
