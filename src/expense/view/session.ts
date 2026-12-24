export function redirectToSignIn(): void {
  const next = location.pathname + location.search;
  location.replace(`/signin?next=${encodeURIComponent(next)}`);
}

// EventSource does not expose the HTTP status when a feed fails to open.
export async function checkExpenseSession(signal: AbortSignal): Promise<void> {
  try {
    const response = await fetch("/expense/session", { signal, cache: "no-store" });
    if (!signal.aborted && response.status === 401) redirectToSignIn();
  } catch {
    // The feed's error message already covers connection failures.
  }
}
