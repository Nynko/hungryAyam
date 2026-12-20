//! Statistics about past orders, cached until something changes them.

use std::collections::HashMap;

use axum::{extract::State, routing::get, Router};
use serde::Serialize;
use sqlx::PgPool;
use ts_rs::TS;
use uuid::Uuid;

use crate::{
    errors::{api_errors::ApiError, json_extractor::ApiJson},
    features::order::domain::order_session::OrderSessionStatus,
    state::AppState,
    types::response::ApiResponse,
};

pub mod cache;
#[cfg(test)]
mod tests;

/// How many entries each ranking lists.
const TOP: usize = 3;

/// Everything shown on the Statistics page. Orders of cancelled sessions don't
/// count; those of sessions still open do.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct Statistics {
    /// Restaurants without orders are left out.
    pub top_orders: Vec<RestaurantTopOrders>,
    pub spending: Spending,
}

/// The most frequent orders of a restaurant, most frequent first.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct RestaurantTopOrders {
    pub restaurant_id: Uuid,
    pub restaurant_name: String,
    pub orders: Vec<TopOrder>,
}

/// A whole order: the same items in the same quantities (notes are ignored).
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct TopOrder {
    pub offer_title: Option<String>,
    pub items: Vec<TopOrderItem>,
    #[ts(type = "number")]
    pub times_ordered: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct TopOrderItem {
    pub name: String,
    pub quantity: u32,
}

/// Amounts are the prices of the orders when they were placed.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct Spending {
    /// All restaurants together.
    pub overall: SpendingTotal,
    /// Restaurants without orders are left out. Biggest total first.
    pub restaurants: Vec<RestaurantSpending>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct RestaurantSpending {
    pub restaurant_id: Uuid,
    pub restaurant_name: String,
    pub spending: SpendingTotal,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct SpendingTotal {
    #[ts(type = "number")]
    pub total_cents: i64,
    #[ts(type = "number")]
    pub order_count: i64,
    /// Biggest spenders first.
    pub top_spenders: Vec<Spender>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export)]
pub struct Spender {
    pub user_id: Uuid,
    pub user_name: String,
    #[ts(type = "number")]
    pub total_cents: i64,
    #[ts(type = "number")]
    pub order_count: i64,
}

pub fn stats_routes() -> Router<AppState> {
    Router::new().route("/api/stats", get(get_statistics))
}

/// `GET /api/stats`
async fn get_statistics(State(state): State<AppState>) -> Result<ApiJson<ApiResponse<Statistics>>, ApiError> {
    let stats = state
        .stats_cache
        .get_or_calculate(|| statistics(&state.db))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(ApiJson(ApiResponse::success(stats.as_ref().clone())))
}

/// Anything the queries below depend on must be covered by a `stats_notify`
/// trigger (see the `stats_*events` migrations), or the cache will become
/// outdated.
async fn statistics(pool: &PgPool) -> sqlx::Result<Statistics> {
    let (top_orders, spending) = tokio::try_join!(top_orders(pool), spending(pool))?;
    Ok(Statistics { top_orders, spending })
}

async fn top_orders(pool: &PgPool) -> sqlx::Result<Vec<RestaurantTopOrders>> {
    // Items are compared by name: one recreated under the same name is the same
    let rows = sqlx::query!(
        r#"
        WITH contents AS (
            SELECT s.restaurant_id, ofr.title AS offer_title, o.created_at,
                   array_agg(i.name ORDER BY i.name) AS item_names
            FROM orders o
            JOIN order_sessions s ON s.id = o.session_id
            JOIN order_items oi ON oi.order_id = o.id
            JOIN items i ON i.id = oi.item_id
            LEFT JOIN offers ofr ON ofr.id = o.offer_id
            WHERE s.status <> $1
            GROUP BY o.id, s.restaurant_id, ofr.title
        ),
        ranked AS (
            SELECT restaurant_id, offer_title, item_names, COUNT(*) AS times_ordered,
                   ROW_NUMBER() OVER (
                       PARTITION BY restaurant_id
                       ORDER BY COUNT(*) DESC, MAX(created_at) DESC, item_names, offer_title
                   ) AS position
            FROM contents
            GROUP BY restaurant_id, offer_title, item_names
        )
        SELECT r.id AS restaurant_id, r.name AS restaurant_name,
               ranked.offer_title AS "offer_title?",
               ranked.item_names AS "item_names!: Vec<String>",
               ranked.times_ordered AS "times_ordered!"
        FROM ranked
        JOIN restaurants r ON r.id = ranked.restaurant_id
        WHERE ranked.position <= $2
        ORDER BY r.name, r.id, ranked.position
        "#,
        OrderSessionStatus::Cancelled.as_i16(),
        TOP as i64,
    )
    .fetch_all(pool)
    .await?;

    let mut restaurants: Vec<RestaurantTopOrders> = Vec::new();
    for row in rows {
        let order = TopOrder {
            offer_title: row.offer_title,
            items: count_items(row.item_names),
            times_ordered: row.times_ordered,
        };
        match restaurants.last_mut() {
            Some(last) if last.restaurant_id == row.restaurant_id => last.orders.push(order),
            _ => restaurants.push(RestaurantTopOrders {
                restaurant_id: row.restaurant_id,
                restaurant_name: row.restaurant_name,
                orders: vec![order],
            }),
        }
    }
    Ok(restaurants)
}

/// Turn sorted names into names with quantities.
fn count_items(sorted_names: Vec<String>) -> Vec<TopOrderItem> {
    let mut items: Vec<TopOrderItem> = Vec::new();
    for name in sorted_names {
        match items.last_mut() {
            Some(last) if last.name == name => last.quantity += 1,
            _ => items.push(TopOrderItem { name, quantity: 1 }),
        }
    }
    items
}

async fn spending(pool: &PgPool) -> sqlx::Result<Spending> {
    // One row per restaurant and user: few enough to total in Rust
    let rows = sqlx::query!(
        r#"
        SELECT r.id AS restaurant_id, r.name AS restaurant_name,
               u.id AS user_id, u.name AS user_name,
               SUM(o.total_price_cents)::bigint AS "total_cents!",
               COUNT(*) AS "order_count!"
        FROM orders o
        JOIN order_sessions s ON s.id = o.session_id
        JOIN restaurants r ON r.id = s.restaurant_id
        JOIN users u ON u.id = o.user_id
        WHERE s.status <> $1
        GROUP BY r.id, u.id
        "#,
        OrderSessionStatus::Cancelled.as_i16(),
    )
    .fetch_all(pool)
    .await?;

    let mut overall = Totals::default();
    let mut restaurants: HashMap<Uuid, (String, Totals)> = HashMap::new();
    for row in rows {
        let spender = Spender {
            user_id: row.user_id,
            user_name: row.user_name,
            total_cents: row.total_cents,
            order_count: row.order_count,
        };
        overall.add(spender.clone());
        restaurants
            .entry(row.restaurant_id)
            .or_insert_with(|| (row.restaurant_name, Totals::default()))
            .1
            .add(spender);
    }

    let mut restaurants: Vec<RestaurantSpending> = restaurants
        .into_iter()
        .map(|(restaurant_id, (restaurant_name, totals))| RestaurantSpending {
            restaurant_id,
            restaurant_name,
            spending: totals.finish(),
        })
        .collect();
    restaurants.sort_by(|a, b| {
        b.spending.total_cents.cmp(&a.spending.total_cents).then_with(|| a.restaurant_name.cmp(&b.restaurant_name))
    });
    Ok(Spending { overall: overall.finish(), restaurants })
}

/// Spending of each user, merged across rows.
#[derive(Default)]
struct Totals(HashMap<Uuid, Spender>);

impl Totals {
    fn add(&mut self, spender: Spender) {
        match self.0.get_mut(&spender.user_id) {
            Some(s) => {
                s.total_cents += spender.total_cents;
                s.order_count += spender.order_count;
            }
            None => {
                self.0.insert(spender.user_id, spender);
            }
        }
    }

    fn finish(self) -> SpendingTotal {
        let mut spenders: Vec<Spender> = self.0.into_values().collect();
        let total_cents = spenders.iter().map(|s| s.total_cents).sum();
        let order_count = spenders.iter().map(|s| s.order_count).sum();
        spenders.sort_by(|a, b| b.total_cents.cmp(&a.total_cents).then_with(|| a.user_name.cmp(&b.user_name)));
        spenders.truncate(TOP);
        SpendingTotal { total_cents, order_count, top_spenders: spenders }
    }
}
