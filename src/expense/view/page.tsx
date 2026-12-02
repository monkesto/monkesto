import { fromJsonString } from "@bufbuild/protobuf";
import { on, type Handle } from "@remix-run/component";
import { MileageRecordedSchema } from "../../../target/proto/monkesto/expense/expense_pb";

export function ExpensePage(handle: Handle) {
  let feed: EventSource;
  let availability: "connecting" | "open" | "unavailable" = "connecting";
  let latestMileage: string | undefined;
  let feedStatus = "Connecting to the mileage feed…";
  let recordStatus = "";
  let recording = false;

  function showUnavailableFeed() {
    latestMileage = undefined;
    feedStatus = "Mileage feed unavailable.";
    availability = "unavailable";
    handle.update();
  }

  handle.queueTask(() => {
    if (handle.signal.aborted) return;

    feed = new EventSource("/expense/events");
    handle.signal.addEventListener("abort", () => feed.close(), { once: true });

    feed.addEventListener("open", () => {
      availability = "open";
      feedStatus = "";
      handle.update();
    });

    feed.addEventListener("MileageRecorded", (event) => {
      try {
        const mileage = fromJsonString(MileageRecordedSchema, (event as MessageEvent<string>).data, {
          ignoreUnknownFields: true,
        });
        latestMileage = `${mileage.distanceMiles} miles`;
        feedStatus = "";
      } catch {
        feedStatus = "Could not read a mileage update.";
      }
      handle.update();
    });

    feed.addEventListener("error", () => {
      if (feed.readyState === EventSource.CLOSED) {
        showUnavailableFeed();
      } else {
        feedStatus = "Reconnecting to the mileage feed…";
        handle.update();
      }
    });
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
        feed.close();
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

      <section aria-labelledby="latest-mileage-heading" className="space-y-2">
        <h2 id="latest-mileage-heading" className="text-lg font-semibold">
          Latest mileage
        </h2>
        <p id="latest-mileage" aria-live="polite">
          {latestMileage ?? (availability === "open" ? "Waiting for a mileage entry…" : "—")}
        </p>
        <p role="status">{feedStatus}</p>
        {availability === "unavailable" && (
          <a href="/signin?next=%2Fexpense%2F" className="underline">Sign in to Monkesto</a>
        )}
      </section>

      <form
        action="/expense/mileage"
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
    </main>
  );
}
