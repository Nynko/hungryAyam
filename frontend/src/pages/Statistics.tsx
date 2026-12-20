import { createSignal, For, onMount, Show } from "solid-js";
import type { SpendingTotal } from "@bindings/SpendingTotal";
import type { Statistics as Stats } from "@bindings/Statistics";
import { coalesce, useLiveEvents } from "@/lib/live";
import { getQuietly } from "@/lib/liveSessions";
import { formatPrice } from "@/stores/orderStore";

const MEDALS = ["🥇", "🥈", "🥉"];

const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

/** Total spent, and the biggest spenders. */
function SpendingCard(props: { title: string; spending: SpendingTotal }) {
  return (
    <div class="box">
      <div class="is-flex is-justify-content-space-between is-align-items-baseline is-flex-wrap-wrap mb-3">
        <h3 class="title is-5 mb-0">{props.title}</h3>
        <span class="has-text-grey">
          <strong>€{formatPrice(props.spending.total_cents)}</strong> · {plural(props.spending.order_count, "order")}
        </span>
      </div>
      <ol style={{ "list-style": "none" }}>
        <For each={props.spending.top_spenders}>
          {(spender, i) => (
            <li class="is-flex is-align-items-center mb-2">
              <span class="is-size-5 mr-3">{MEDALS[i()]}</span>
              <span class="is-flex-grow-1">👤 {spender.user_name}</span>
              <span class="has-text-grey is-size-7 mr-3">{plural(spender.order_count, "order")}</span>
              <span class="tag is-primary is-light">€{formatPrice(spender.total_cents)}</span>
            </li>
          )}
        </For>
      </ol>
    </div>
  );
}

export default function Statistics() {
  const [stats, setStats] = createSignal<Stats | null>(null);
  const [failed, setFailed] = createSignal(false);

  // If a refresh fails, the last data stays
  const load = coalesce(async () => {
    try {
      setStats(await getQuietly<Stats>("/api/stats"));
      setFailed(false);
    } catch (e) {
      setFailed(true);
      throw e;
    }
  });

  onMount(load);
  useLiveEvents((event) => {
    if (event.type === "stats" || event.type === "resync") load();
  });

  return (
    <section class="section">
      <div class="container">
        <div class="mb-5">
          <h1 class="title">📊 Statistics</h1>
          <p class="subtitle">Order history and fun stats.</p>
        </div>

        <Show
          when={stats()}
          fallback={
            <Show when={failed()} fallback={<progress class="progress is-primary is-small" max="100" />}>
              <div class="notification is-danger is-light">Could not load the statistics.</div>
            </Show>
          }
        >
          {(stats) => (
            <Show
              when={stats().spending.overall.order_count > 0}
              fallback={<div class="notification is-light has-text-centered">No orders yet.</div>}
            >
              <h2 class="title is-4">🏆 Top 3 orders</h2>
              <div class="mb-6">
                <For each={stats().top_orders}>
                  {(restaurant) => (
                    <div class="box">
                      <h3 class="title is-5">🍽️ {restaurant.restaurant_name}</h3>
                      <ol style={{ "list-style": "none" }}>
                        <For each={restaurant.orders}>
                          {(order, i) => (
                            <li class="is-flex is-align-items-center mb-3">
                              <span class="is-size-4 mr-3">{MEDALS[i()]}</span>
                              <div class="is-flex-grow-1">
                                <Show when={order.offer_title}>
                                  <p class="has-text-weight-semibold">{order.offer_title}</p>
                                </Show>
                                <p>{order.items.map((item) => `${item.quantity} ${item.name}`).join(" – ")}</p>
                              </div>
                              <span class="tag is-primary is-light ml-3">
                                ordered {plural(order.times_ordered, "time")}
                              </span>
                            </li>
                          )}
                        </For>
                      </ol>
                    </div>
                  )}
                </For>
              </div>

              <h2 class="title is-4">💰 Spending</h2>
              <SpendingCard title="🌍 All restaurants" spending={stats().spending.overall} />
              <div class="columns is-multiline">
                <For each={stats().spending.restaurants}>
                  {(restaurant) => (
                    <div class="column is-half">
                      <SpendingCard title={`🍽️ ${restaurant.restaurant_name}`} spending={restaurant.spending} />
                    </div>
                  )}
                </For>
              </div>
            </Show>
          )}
        </Show>
      </div>
    </section>
  );
}
