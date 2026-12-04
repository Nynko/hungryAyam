import { createSignal } from "solid-js";
import { createStore, reconcile, unwrap } from "solid-js/store";
import type { ApiResponse } from "@bindings/ApiResponse";
import type { OrderSession } from "@bindings/OrderSession";
import { coalesce, useLiveEvents } from "@/lib/live";

/**
 * GET without touching the global loading/error state, as this runs in the
 * background. Returns null if not found; throws on any other failure.
 */
export async function getQuietly<T>(url: string): Promise<T | null> {
  const res = await fetch(url);
  if (res.status === 404) return null;
  const json: ApiResponse<T> = await res.json();
  if (!res.ok || !json.success) throw new Error(json.error ?? `${url} (${res.status})`);
  return json.data ?? null;
}

/**
 * A list of sessions (with their orders) kept up to date with the server.
 *
 * Nothing is loaded until the first `refresh()`. Data is updated in place, so
 * only what changed is re-rendered and inputs being edited are kept. If a
 * refresh fails, the last data stays.
 */
export function createLiveSessions(options: {
  /** Load the whole list. */
  loadAll: () => Promise<OrderSession[]>;
  /** Whether a session that changed belongs to the list. */
  includes: (session: OrderSession) => boolean;
  compare: (a: OrderSession, b: OrderSession) => number;
}) {
  const [state, setState] = createStore<{ sessions: OrderSession[] }>({ sessions: [] });
  const [status, setStatus] = createSignal<"idle" | "loading" | "ready" | "failed">("idle");

  const apply = (sessions: OrderSession[]) =>
    setState("sessions", reconcile([...sessions].sort(options.compare), { key: "id" }));

  let pendingAll = false;
  let pendingIds = new Set<string>();

  const run = coalesce(async () => {
    const all = pendingAll || status() !== "ready";
    const ids = [...pendingIds];
    pendingAll = false;
    pendingIds = new Set();

    if (all) {
      try {
        apply(await options.loadAll());
        setStatus("ready");
      } catch (e) {
        if (status() !== "ready") setStatus("failed");
        throw e;
      }
      return;
    }

    const changed = await Promise.all(
      ids.map((id) => getQuietly<OrderSession>(`/api/order-sessions/${id}`)),
    );
    apply([
      ...unwrap(state.sessions).filter((s) => !ids.includes(s.id)),
      ...changed.filter((s): s is OrderSession => s !== null && options.includes(s)),
    ]);
  });

  /** Reload one session, or the whole list. */
  const refresh = (id?: string): Promise<void> => {
    if (id) pendingIds.add(id);
    else pendingAll = true;
    if (status() === "idle" || status() === "failed") setStatus("loading");
    return run();
  };

  useLiveEvents((event) => {
    if (status() === "idle") return;
    if (event.type === "session") refresh(event.session_id);
    else if (event.type === "resync") refresh();
  });

  return { sessions: () => state.sessions, status, refresh };
}
