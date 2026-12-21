import { createRoot } from "@remix-run/component";
import { ExpenseApp } from "./app";
import { DepartmentPage } from "./page";
import { SubmissionPage } from "./submission";
import { ReviewPage } from "./review";

const expenseScope = new URL("/expense/", location.origin).href;
void navigator.serviceWorker?.getRegistration(expenseScope).then((registration) => {
  if (registration?.scope === expenseScope) return registration.unregister();
}).catch(error => console.warn("Could not unregister the old Expense worker.", error));

// The old worker's HTML can load this bundle before the tab leaves its scope.
const container = document.getElementById("expense") ?? document.body;
container.replaceChildren();
const root = createRoot(container);
const departmentRoute = /^\/expense\/([^/]+)\/department\/$/.exec(location.pathname);
const reviewRoute = /^\/expense\/([^/]+)\/review\/$/.exec(location.pathname);
if (reviewRoute) {
  root.render(<ReviewPage organizationId={decodeURIComponent(reviewRoute[1])} />);
} else if (departmentRoute) {
  root.render(<DepartmentPage organizationId={decodeURIComponent(departmentRoute[1])} />);
} else {
  const expenseRoute = /^\/expense\/([^/]+)\/$/.exec(location.pathname);
  root.render(expenseRoute
    ? <SubmissionPage organizationId={decodeURIComponent(expenseRoute[1])} />
    : <ExpenseApp />);
}
