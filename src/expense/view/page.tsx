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
      </head>
      <body>
        <main>
          <h1>Monkesto Expense</h1>
          <p>Sample mileage entry</p>
          <dl>
            <dt>Distance</dt>
            <dd>12.5 miles</dd>
          </dl>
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
