import { fromJsonString } from "@bufbuild/protobuf";
import { MileageRecordedSchema } from "../../../target/proto/monkesto/expense/expense_pb";

const latestMileage = document.querySelector("#latest-mileage")!;
const feedStatus = document.querySelector("#feed-status")!;
const signinLink = document.querySelector<HTMLAnchorElement>("#signin-link")!;
const form = document.querySelector<HTMLFormElement>("#record-mileage")!;
const distance = document.querySelector<HTMLInputElement>("#distance-miles")!;
const submit = form.querySelector<HTMLButtonElement>("button")!;
const recordStatus = document.querySelector("#record-status")!;

const feed = new EventSource("/expense/events");

function showUnavailableFeed() {
  latestMileage.textContent = "—";
  feedStatus.textContent = "Mileage feed unavailable.";
  signinLink.hidden = false;
  form.hidden = true;
}

feed.addEventListener("open", () => {
  if (latestMileage.textContent === "—") {
    latestMileage.textContent = "Waiting for a mileage entry…";
  }
  feedStatus.textContent = "";
  form.hidden = false;
});

feed.addEventListener("MileageRecorded", (event) => {
  try {
    const mileage = fromJsonString(MileageRecordedSchema, (event as MessageEvent<string>).data, {
      ignoreUnknownFields: true,
    });
    latestMileage.textContent = `${mileage.distanceMiles} miles`;
    feedStatus.textContent = "";
  } catch {
    feedStatus.textContent = "Could not read a mileage update.";
  }
});

feed.addEventListener("error", () => {
  if (feed.readyState === EventSource.CLOSED) {
    showUnavailableFeed();
  } else {
    feedStatus.textContent = "Reconnecting to the mileage feed…";
  }
});

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (submit.disabled) return;

  submit.disabled = true;
  distance.readOnly = true;
  recordStatus.textContent = "Recording mileage…";

  try {
    const response = await fetch(form.action, {
      method: form.method,
      body: new URLSearchParams({ distance_miles: distance.value.trim() }),
    });

    if (response.ok) {
      form.reset();
      recordStatus.textContent = "Mileage recorded.";
    } else if (response.status === 400) {
      recordStatus.textContent = "Enter a positive decimal distance.";
    } else if (response.status === 401) {
      feed.close();
      showUnavailableFeed();
    } else {
      recordStatus.textContent = "Could not record mileage.";
    }
  } catch {
    recordStatus.textContent = "Could not confirm that mileage was recorded.";
  } finally {
    distance.readOnly = false;
    submit.disabled = false;
  }
});
