import { createRoot } from "@remix-run/component";
import { ExpensePage } from "./page";

const expenseScope = new URL("/expense/", location.origin).href;
void navigator.serviceWorker?.getRegistration(expenseScope).then((registration) => {
  if (registration?.scope === expenseScope) return registration.unregister();
}).catch(error => console.warn("Could not unregister the old Expense worker.", error));

// The old worker's HTML can load this bundle before the tab leaves its scope.
const container = document.getElementById("expense") ?? document.body;
container.replaceChildren();
createRoot(container).render(<ExpensePage />);
