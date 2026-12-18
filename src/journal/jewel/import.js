(() => {
    const root = document.getElementById("jewel-import");
    const baseUrl = root.dataset.url;
    const statusText = document.getElementById("jewel-status");
    const progress = document.getElementById("jewel-progress");
    const counts = document.getElementById("jewel-counts");
    const errorBox = document.getElementById("jewel-error");
    const review = document.getElementById("jewel-review");
    const form = document.getElementById("jewel-confirm");
    const confirmButton = document.getElementById("jewel-confirm-button");
    const retryButton = document.getElementById("jewel-retry");
    let currentPhase = "preparing";
    let renderedReport = false;
    let submitting = false;
    let timer;

    function showError(message) {
        errorBox.textContent = (typeof message === "string" && message.trim())
            || "The import could not continue. Please try again or contact support.";
        errorBox.hidden = false;
    }

    async function request(path, options = {}) {
        const controller = new AbortController();
        const timeout = setTimeout(() => controller.abort(), 15000);
        try {
            const response = await fetch(`${baseUrl}/${path}`, {
                ...options,
                cache: "no-store",
                signal: controller.signal,
                headers: { Accept: "application/json", ...options.headers },
            });
            if (response.redirected) {
                window.location.assign(response.url);
                throw new Error("Sign in again to continue monitoring this import.");
            }
            if (!response.ok) {
                const body = (await response.text()).trim();
                const contentType = response.headers.get("Content-Type") || "";
                let message = "";
                if (contentType.includes("application/json")) {
                    try {
                        const error = JSON.parse(body);
                        if (typeof error.message === "string") message = error.message;
                        else if (typeof error.error === "string") message = error.error;
                    } catch {
                        // Invalid or empty JSON still gets a useful HTTP error below.
                    }
                } else if (!contentType.includes("text/html")) {
                    message = body;
                }
                throw new Error(message.trim()
                    || `The import request failed (HTTP ${response.status}). Please try again or contact support.`);
            }
            return await response.json();
        } catch (error) {
            if (error.name === "AbortError") {
                throw new Error("The import request timed out. Check the import status before retrying.");
            }
            throw error;
        } finally {
            clearTimeout(timeout);
        }
    }

    function renderReport(report) {
        document.getElementById("jewel-summary").textContent =
            `${report.accounts.toLocaleString()} accounts, ${report.parties.toLocaleString()} parties, and ` +
            `${report.transactions.toLocaleString()} transactions, including ` +
            `${report.deposits.toLocaleString()} deposits, ${report.payments.toLocaleString()} payments, ` +
            `${report.returns.toLocaleString()} returns, and ${report.cancellations.toLocaleString()} cancellations.`;

        renderedReport = true;
    }

    function renderStatus(status) {
        if (status.phase === "review" && ["saving", "projecting", "complete"].includes(currentPhase)) return;
        currentPhase = status.phase;
        statusText.textContent = status.message;
        review.hidden = status.phase !== "review";
        confirmButton.disabled = status.phase !== "review" || submitting;
        retryButton.hidden = status.phase !== "failed";
        document.getElementById("jewel-complete").hidden = status.phase !== "complete";
        const stages = ["jewel-stage-prepare", "jewel-stage-save", "jewel-stage-project"];
        const activeStage = { preparing: 0, review: 0, saving: 1, projecting: 2 }[status.phase];
        stages.forEach((id, index) => {
            const stage = document.getElementById(id);
            stage.classList.toggle("font-semibold", index === activeStage);
            if (index === activeStage) stage.setAttribute("aria-current", "step");
            else stage.removeAttribute("aria-current");
        });
        if (status.total > 0) {
            progress.max = status.total;
            progress.value = status.completed;
            const percent = Math.floor(status.completed * 100 / status.total);
            counts.textContent = `${status.completed.toLocaleString()} / ${status.total.toLocaleString()} records — ${percent}%`;
        } else {
            progress.removeAttribute("value");
            counts.textContent = "";
        }
        progress.hidden = ["review", "failed"].includes(status.phase);
        if (status.phase === "review" && status.report && !renderedReport) renderReport(status.report);
        if (status.phase === "failed") showError(status.message);
        else errorBox.hidden = true;
    }

    function schedulePoll() {
        clearTimeout(timer);
        if (!["complete", "failed"].includes(currentPhase)) timer = setTimeout(poll, 1000);
    }

    async function poll() {
        try {
            const status = await request("status");
            if (!submitting) renderStatus(status);
        } catch (error) {
            showError(`Could not refresh progress: ${error.message}. Retrying; do not start another import.`);
            retryButton.hidden = false;
        }
        schedulePoll();
    }

    async function start() {
        clearTimeout(timer);
        retryButton.disabled = true;
        renderedReport = false;
        currentPhase = "preparing";
        statusText.textContent = "Opening the import…";
        errorBox.hidden = true;
        review.hidden = true;
        confirmButton.disabled = true;
        progress.hidden = false;
        try {
            renderStatus(await request("start", { method: "POST" }));
            schedulePoll();
        } catch (error) {
            currentPhase = "failed";
            statusText.textContent = "Could not start the import.";
            progress.hidden = true;
            showError(error.message);
            retryButton.hidden = false;
        } finally {
            retryButton.disabled = false;
        }
    }

    form.addEventListener("submit", async (event) => {
        event.preventDefault();
        if (submitting || !form.reportValidity()) return;
        submitting = true;
        confirmButton.disabled = true;
        try {
            const status = await request("confirm", { method: "POST" });
            submitting = false;
            renderStatus(status);
        } catch (error) {
            showError(`Could not confirm the import: ${error.message}. Checking the import status before retrying.`);
            submitting = false;
            confirmButton.disabled = true;
        }
        schedulePoll();
    });
    retryButton.addEventListener("click", start);
    start();
})();
