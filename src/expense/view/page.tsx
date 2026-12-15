import { fromJsonString } from "@bufbuild/protobuf";
import { timestampDate } from "@bufbuild/protobuf/wkt";
import { on, type Handle } from "@remix-run/component";
import { MileageRecordedSchema, type MileageRecorded } from "../../../target/proto/monkesto/expense/expense_pb";

const recordedAt = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function ExpensePage(handle: Handle) {
  const organizationId = location.pathname.split("/")[2] || "";
  const mileageHistory = new Map<string, MileageRecorded>();
  let feed: EventSource | undefined;
  let connection = 0;
  let availability: "connecting" | "open" | "unavailable" = "connecting";
  let feedStatus = "Connecting to the mileage feed…";
  let recordStatus = "";
  let recording = false;

  function showUnavailableFeed() {
    mileageHistory.clear();
    feedStatus = "Mileage feed unavailable.";
    availability = "unavailable";
    handle.update();
  }

  async function connect() {
    const current = ++connection;
    feed?.close(); mileageHistory.clear(); recordStatus = "";
    availability = "connecting"; feedStatus = "Loading mileage…"; handle.update();
    if (!organizationId) {
      availability = "unavailable"; feedStatus = "Open Expense for an organization to record mileage."; handle.update(); return;
    }
    try {
      const response = await fetch(`/expense/${encodeURIComponent(organizationId)}/access`, { cache: "no-store", signal: handle.signal });
      if (current !== connection || handle.signal.aborted) return;
      if (!response.ok) {
        showUnavailableFeed();
        feedStatus = response.status === 403 ? "You no longer have access to this organization's expenses." : "Could not open the mileage feed. Sign in or reload to try again.";
        handle.update(); return;
      }
      const context = await response.json() as { access: string };
      if (current !== connection || handle.signal.aborted) return;
      const source = new EventSource(`/expense/${encodeURIComponent(organizationId)}/events?access=${encodeURIComponent(context.access)}`);
      feed = source;
      source.addEventListener("open", () => {
        if (current !== connection) return;
        availability = "open"; feedStatus = ""; handle.update();
      });
      source.addEventListener("MileageRecorded", raw => {
        if (current !== connection) return;
        try {
          const mileage = fromJsonString(MileageRecordedSchema, (raw as MessageEvent<string>).data, { ignoreUnknownFields: true });
          mileageHistory.set(mileage.id, mileage); feedStatus = "";
        } catch { feedStatus = "Could not read a mileage update."; }
        handle.update();
      });
      source.addEventListener("reset", () => {
        if (current !== connection) return;
        source.close(); void connect();
      });
      source.addEventListener("session-ended", () => {
        if (current !== connection) return;
        source.close(); connection++; mileageHistory.clear(); recordStatus = "";
        availability = "unavailable"; feedStatus = "Your session ended. Sign in to continue."; handle.update();
      });
      source.addEventListener("error", () => {
        if (current !== connection) return;
        if (source.readyState === EventSource.CLOSED) showUnavailableFeed();
        else { feedStatus = "Reconnecting to the mileage feed…"; handle.update(); }
      });
    } catch {
      if (current === connection && !handle.signal.aborted) showUnavailableFeed();
    }
  }

  handle.queueTask(() => {
    if (handle.signal.aborted) return;
    void connect();
    handle.signal.addEventListener("abort", () => { connection++; feed?.close(); }, { once: true });
  });

  const recordMileage = on<HTMLFormElement, "submit">("submit", async (event) => {
    event.preventDefault();
    if (recording) return;

    const form = event.currentTarget;
    const distance = new FormData(form).get("distance_miles");
    if (typeof distance !== "string") return;

    recording = true;
    recordStatus = "Recording mileage…";
    handle.update();

    try {
      const response = await fetch(form.action, {
        method: form.method,
        body: new URLSearchParams({ distance_miles: distance.trim() }),
        signal: handle.signal,
      });

      if (response.ok) {
        form.reset();
        recordStatus = "Mileage recorded.";
      } else if (response.status === 400) {
        recordStatus = "Enter a positive decimal distance.";
      } else if (response.status === 401) {
        feed?.close();
        showUnavailableFeed();
      } else {
        recordStatus = "Could not record mileage.";
      }
    } catch {
      recordStatus = "Could not confirm that mileage was recorded.";
    } finally {
      recording = false;
      if (!handle.signal.aborted) handle.update();
    }
  });

  return () => (
    <main className="mx-auto max-w-md space-y-6 px-4 py-8">
      <h1 className="text-3xl font-semibold">Monkesto Expense</h1>
      <a href="/organization/" className="text-sm text-indigo-600">Manage organizations</a>

      <form
        action={`/expense/${encodeURIComponent(organizationId)}/mileage`}
        method="post"
        className="space-y-3"
        hidden={availability !== "open"}
        mix={recordMileage}
      >
        <label htmlFor="distance-miles" className="block font-medium">Distance (miles)</label>
        <input
          id="distance-miles"
          name="distance_miles"
          type="text"
          inputMode="decimal"
          autoComplete="off"
          className="block w-full rounded-md border border-gray-400 px-3 py-2"
          readOnly={recording}
          required
        />
        <button
          type="submit"
          className="rounded-md bg-indigo-600 px-4 py-2 font-medium text-white disabled:opacity-50"
          disabled={recording}
        >
          Record mileage
        </button>
        <p role="status">{recordStatus}</p>
      </form>

      <section aria-labelledby="mileage-history-heading" className="space-y-2">
        <h2 id="mileage-history-heading" className="text-lg font-semibold">Mileage history</h2>
        <p role="status">{feedStatus}</p>
        {availability === "unavailable" && organizationId && (
          <a href="/signin?next=%2Fexpense%2F" className="underline">Sign in to Monkesto</a>
        )}
        {availability === "open" && mileageHistory.size === 0 && <p>No mileage recorded yet.</p>}
        {mileageHistory.size > 0 && (
          <ul className="divide-y divide-gray-200 dark:divide-gray-700">
            {Array.from(mileageHistory.values()).reverse().map((mileage) => {
              const timestamp = mileage.timestamp && timestampDate(mileage.timestamp);
              return (
                <li key={mileage.id} className="flex flex-wrap items-baseline justify-between gap-x-4 py-2">
                  <span className="font-medium">{mileage.distanceMiles} mi</span>
                  {timestamp && (
                    <time dateTime={timestamp.toISOString()} className="text-sm text-gray-600 dark:text-gray-300">
                      {recordedAt.format(timestamp)}
                    </time>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </main>
  );
}
