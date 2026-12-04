import { onCleanup, onMount } from "solid-js";
import type { LiveEvent } from "@bindings/LiveEvent";

/** Delay before reconnecting when the server refused the connection. */
const RETRY_MS = 3_000;

type Listener = (event: LiveEvent) => void;

// One connection per tab, shared by all components
const listeners = new Set<Listener>();
let source: EventSource | null = null;
let retryTimer: ReturnType<typeof setTimeout> | undefined;

function emit(event: LiveEvent) {
  for (const listener of [...listeners]) listener(event);
}

function connect() {
  if (source || listeners.size === 0 || document.hidden) return;
  source = new EventSource("/api/live");
  // Changes made before the connection was (re)established were missed
  source.onopen = () => emit({ type: "resync" });
  source.onmessage = (e) => emit(JSON.parse(e.data) as LiveEvent);
  source.onerror = () => {
    // The browser reconnects by itself, except after an HTTP error
    if (source?.readyState === EventSource.CLOSED) {
      disconnect();
      retryTimer = setTimeout(connect, RETRY_MS);
    }
  };
}

function disconnect() {
  clearTimeout(retryTimer);
  source?.close();
  source = null;
}

// Hidden tabs don't need a connection (browsers allow few per site), and phones
// drop it when locked. Coming back reconnects, which reloads what was missed.
document.addEventListener("visibilitychange", () => {
  disconnect();
  connect();
});

/** Call `listener` on every live event while the component is mounted. */
export function useLiveEvents(listener: Listener): void {
  onMount(() => {
    listeners.add(listener);
    connect();
  });
  onCleanup(() => {
    listeners.delete(listener);
    if (listeners.size === 0) disconnect();
  });
}

/**
 * Wrap an async function so that it never runs twice at once. Calls made during
 * a run share a single extra run after it, so the last run always starts after
 * the last call, and an old response can't overwrite a newer one.
 */
export function coalesce(run: () => Promise<void>): () => Promise<void> {
  let current: Promise<void> | null = null;
  let next: Promise<void> | null = null;

  const start = () => {
    current = run()
      .catch((e) => console.error("[live] refresh failed:", e))
      .finally(() => {
        current = null;
      });
    return current;
  };

  return () => {
    if (next) return next;
    if (!current) return start();
    next = current.then(() => {
      next = null;
      return start();
    });
    return next;
  };
}
