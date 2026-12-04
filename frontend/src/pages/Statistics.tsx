import { createSignal, For, onMount, Show } from "solid-js";
import type { RestaurantTopOrders } from "@bindings/RestaurantTopOrders";
import { coalesce, useLiveEvents } from "@/lib/live";
import { getQuietly } from "@/lib/liveSessions";

const MEDALS = ["🥇", "🥈", "🥉"];

export default function Statistics() {
  const [topOrders, setTopOrders] = createSignal<RestaurantTopOrders[] | null>(null);
  const [failed, setFailed] = createSignal(false);

  // If a refresh fails, the last data stays
  const load = coalesce(async () => {
    try {
      setTopOrders((await getQuietly<RestaurantTopOrders[]>("/api/stats/top-orders")) ?? []);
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

        <h2 class="title is-4">🏆 Top 3 orders</h2>

        <Show
          when={topOrders()}
          fallback={
            <Show when={failed()} fallback={<progress class="progress is-primary is-small" max="100" />}>
              <div class="notification is-danger is-light">Could not load the statistics.</div>
            </Show>
          }
        >
          {(restaurants) => (
            <For
              each={restaurants()}
              fallback={<div class="notification is-light has-text-centered">No orders yet.</div>}
            >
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
                            ordered {order.times_ordered} {order.times_ordered === 1 ? "time" : "times"}
                          </span>
                        </li>
                      )}
                    </For>
                  </ol>
                </div>
              )}
            </For>
          )}
        </Show>
      </div>
    </section>
  );
}
