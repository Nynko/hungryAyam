//! Statistics about past orders, cached until something changes them.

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

/// How many orders are listed per restaurant.
const TOP: i64 = 3;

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

pub fn stats_routes() -> Router<AppState> {
    Router::new().route("/api/stats/top-orders", get(get_top_orders))
}

/// `GET /api/stats/top-orders` — restaurants without orders are left out.
async fn get_top_orders(
    State(state): State<AppState>,
) -> Result<ApiJson<ApiResponse<Vec<RestaurantTopOrders>>>, ApiError> {
    let top = state
        .stats_cache
        .get_or_calculate(|| top_orders(&state.db))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(ApiJson(ApiResponse::success(top.as_ref().clone())))
}

/// Anything this query depends on must be covered by a `stats_notify` trigger
/// (see the `stats_events` migration), or the cache will become outdated.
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
        TOP,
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
