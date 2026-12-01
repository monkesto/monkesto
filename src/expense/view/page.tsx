import { renderToString } from "@remix-run/component/server";
import { createRouter } from "@remix-run/fetch-router";
import routes from "./routes.json";

function ExpensePage() {
  return () => (
    <html lang="en">
      <head>
        <meta charSet="utf-8" />
        <meta name="viewport" content="width=device-width, initial-scale=1" />
        <title>Monkesto Expense</title>
        <link rel="stylesheet" href="/monkesto.css" />
        <script type="module" src="/expense/client.js" />
      </head>
      <body className="bg-white text-gray-900 dark:bg-gray-900 dark:text-gray-100">
        <main className="mx-auto max-w-md space-y-6 px-4 py-8">
          <h1 className="text-3xl font-semibold">Monkesto Expense</h1>

          <section aria-labelledby="latest-mileage-heading" className="space-y-2">
            <h2 id="latest-mileage-heading" className="text-lg font-semibold">
              Latest mileage
            </h2>
            <p id="latest-mileage" aria-live="polite">—</p>
            <p id="feed-status" role="status">Connecting to the mileage feed…</p>
            <a
              id="signin-link"
              href={`/signin?next=${encodeURIComponent(routes.index)}`}
              className="underline"
              hidden
            >
              Sign in to Monkesto
            </a>
          </section>

          <form id="record-mileage" action="/expense/mileage" method="post" className="space-y-3" hidden>
            <label htmlFor="distance-miles" className="block font-medium">Distance (miles)</label>
            <input
              id="distance-miles"
              name="distance_miles"
              type="text"
              inputMode="decimal"
              autoComplete="off"
              className="block w-full rounded-md border border-gray-400 px-3 py-2"
              required
            />
            <button
              type="submit"
              className="rounded-md bg-indigo-600 px-4 py-2 font-medium text-white disabled:opacity-50"
            >
              Record mileage
            </button>
            <p id="record-status" role="status"></p>
          </form>
        </main>
      </body>
    </html>
  );
}

export const expensePath = routes.index;
export const expenseRouter = createRouter();

expenseRouter.get(expensePath, async () => {
  const html = await renderToString(<ExpensePage />);
  return new Response(`<!doctype html>\n${html}`, {
    headers: { "Content-Type": "text/html; charset=utf-8" },
  });
});
