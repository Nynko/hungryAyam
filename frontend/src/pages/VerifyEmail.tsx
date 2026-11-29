import { A, useSearchParams } from "@solidjs/router";
import { Match, Switch, createSignal, onMount } from "solid-js";
import type { ApiResponse } from "@bindings/ApiResponse";
import type { User } from "@bindings/User";
import type { VerifyEmailRequest } from "@bindings/VerifyEmailRequest";
import { checkAuth } from "@/stores/authStore";

/** Landing page for the link in the account confirmation email. */
export default function VerifyEmail() {
  const [params] = useSearchParams();
  const [state, setState] = createSignal<"loading" | "success" | "error">("loading");
  const [error, setError] = createSignal<string | null>(null);

  onMount(async () => {
    const token = typeof params.token === "string" ? params.token : null;
    if (!token) {
      setError("This confirmation link is incomplete.");
      setState("error");
      return;
    }

    try {
      const body: VerifyEmailRequest = { token };
      const res = await fetch("/api/auth/verify-email", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      const json: ApiResponse<User> = await res.json().catch(() => ({ success: false }) as ApiResponse<User>);
      if (res.ok && json.success) {
        setState("success");
        // Refresh the logged-in user, if any, so the verified status shows up
        await checkAuth();
      } else {
        setError(
          res.status === 404
            ? "This confirmation link is invalid, has expired or was already used."
            : (json.error ?? "Could not confirm your email."),
        );
        setState("error");
      }
    } catch {
      setError("Could not reach the server. Please try again.");
      setState("error");
    }
  });

  return (
    <section class="section">
      <div class="container">
        <div class="has-text-centered mt-6">
          <Switch>
            <Match when={state() === "loading"}>
              <p class="title">🐔</p>
              <p class="subtitle">Confirming your email…</p>
            </Match>
            <Match when={state() === "success"}>
              <p class="title">✅ Email confirmed</p>
              <p class="mb-5">Your account is now verified.</p>
              <A href="/" class="button is-primary is-medium">
                Go to HungryAyam
              </A>
            </Match>
            <Match when={state() === "error"}>
              <p class="title">❌ Confirmation failed</p>
              <p class="mb-5">{error()}</p>
              <A href="/login" class="button is-primary is-medium">
                Go to login
              </A>
            </Match>
          </Switch>
        </div>
      </div>
    </section>
  );
}
