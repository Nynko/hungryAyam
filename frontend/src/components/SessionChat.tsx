import { For, Show, createSignal, onMount } from "solid-js";
import type { ApiResponse } from "@bindings/ApiResponse";
import type { SessionChat as SessionChatData } from "@bindings/SessionChat";
import type { SessionMessage } from "@bindings/SessionMessage";
import type { SendMessageRequest } from "@bindings/SendMessageRequest";
import { isAdmin } from "@/stores/authStore";
import { coalesce, useLiveEvents } from "@/lib/live";

function fmtTime(iso: string): string {
  return new Date(iso).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

/**
 * Chat between the group and the restaurant for one session: the order SMS
 * (right) and the restaurant's replies (left). Admins can reply: the message
 * is sent by SMS through OVH.
 */
export default function SessionChat(props: {
  sessionId: string;
  restaurantName: string;
  restaurantPhone: string | null;
}) {
  const [messages, setMessages] = createSignal<SessionMessage[]>([]);
  const [loaded, setLoaded] = createSignal(false);
  const [replyEnabled, setReplyEnabled] = createSignal(false);
  const [draft, setDraft] = createSignal("");
  const [sending, setSending] = createSignal(false);
  const [sendError, setSendError] = createSignal<string | null>(null);

  const canReply = () => isAdmin() && replyEnabled();

  const apply = (data: SessionChatData) => {
    setMessages(data.messages);
    setReplyEnabled(data.reply_enabled);
  };

  const load = coalesce(async () => {
    try {
      const res = await fetch(`/api/order-sessions/${props.sessionId}/messages`);
      const json: ApiResponse<SessionChatData> = await res.json();
      if (res.ok && json.success && json.data) apply(json.data);
    } catch {
      // keep the last messages on network errors
    } finally {
      setLoaded(true);
    }
  });

  const send = async () => {
    const body = draft().trim();
    if (!body) return;
    setSending(true);
    setSendError(null);
    try {
      const request: SendMessageRequest = { body };
      const res = await fetch(`/api/order-sessions/${props.sessionId}/messages`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(request),
      });
      const json: ApiResponse<SessionChatData> = await res.json();
      if (res.ok && json.success && json.data) {
        apply(json.data);
        setDraft("");
      } else {
        setSendError(json.error ?? "Message not sent.");
      }
    } catch {
      setSendError("Message not sent: could not reach the server.");
    } finally {
      setSending(false);
    }
  };

  onMount(load);
  useLiveEvents((event) => {
    if (event.type === "resync" || (event.type === "messages" && event.session_id === props.sessionId)) load();
  });

  return (
    <div class="box p-3 mb-3" style={{ "background-color": "var(--bulma-scheme-main-bis, #f5f5f5)" }}>
      <p class="is-size-7 has-text-weight-semibold mb-2">💬 Messages with {props.restaurantName}</p>

      <Show when={loaded() && messages().length === 0}>
        <p class="is-size-7 has-text-grey is-italic mb-2">
          No messages yet. The order SMS and the restaurant's replies will appear here.
        </p>
      </Show>

      <div style={{ display: "flex", "flex-direction": "column", gap: "0.4rem" }}>
        <For each={messages()}>
          {(m) => {
            const outgoing = m.direction === "outgoing";
            return (
              <div style={{ display: "flex", "justify-content": outgoing ? "flex-end" : "flex-start" }}>
                <div
                  style={{
                    "max-width": "80%",
                    padding: "0.45rem 0.7rem",
                    "border-radius": outgoing ? "1rem 1rem 0.25rem 1rem" : "1rem 1rem 1rem 0.25rem",
                    "background-color": outgoing ? "#3e8ed0" : "#e9e9eb",
                    color: outgoing ? "#fff" : "#1d1d1f",
                    "white-space": "pre-wrap",
                    "word-break": "break-word",
                  }}
                >
                  <div class="is-size-7">{m.body}</div>
                  <div
                    style={{ "font-size": "0.65rem", opacity: 0.75, "text-align": "right", "margin-top": "0.15rem" }}
                  >
                    <Show when={m.sent_by_name}>{m.sent_by_name} · </Show>
                    {fmtTime(m.created_at)}
                    <Show when={outgoing && m.via === "ovh" && !m.sent_by_name}> · sent by fallback</Show>
                  </div>
                </div>
              </div>
            );
          }}
        </For>
      </div>

      <Show
        when={canReply()}
        fallback={
          <p class="is-size-7 has-text-grey mt-2">
            Replying from the app isn't available yet.
            <Show when={props.restaurantPhone} fallback=" To answer, call the restaurant.">
              {" "}To answer, <a href={`tel:${props.restaurantPhone}`}>call the restaurant 📞</a>.
            </Show>
          </p>
        }
      >
        <div class="field has-addons mt-3 mb-1">
          <div class="control is-expanded">
            <input
              class="input is-small"
              type="text"
              maxLength={600}
              placeholder={`Message to ${props.restaurantName} (sent by SMS)`}
              value={draft()}
              onInput={(e) => setDraft(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !sending()) send();
              }}
              disabled={sending()}
            />
          </div>
          <div class="control">
            <button
              class="button is-small is-info"
              classList={{ "is-loading": sending() }}
              disabled={sending() || !draft().trim()}
              onClick={send}
            >
              Send
            </button>
          </div>
        </div>
        <Show when={sendError()}>
          <p class="help is-danger">{sendError()}</p>
        </Show>
        <p class="help has-text-grey">
          Sent from the HungryAyam SMS number (OVH). The restaurant's answer appears here within about a minute.
        </p>
      </Show>
    </div>
  );
}
