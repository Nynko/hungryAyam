use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use super::{cache::StatsCache, top_orders, RestaurantTopOrders};
use crate::{features::live::LiveEvents, state::AppState};

struct Db {
    pool: PgPool,
    user: Uuid,
}

impl Db {
    async fn new(pool: PgPool) -> Self {
        let user = sqlx::query_scalar("INSERT INTO users (name, auth_method) VALUES ('t', 'Guest') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
        Self { pool, user }
    }

    /// Run an INSERT where $1 is the user, $2 the parent and $3 the name.
    async fn insert(&self, sql: &str, parent: Uuid, name: &str) -> Uuid {
        sqlx::query_scalar(sql).bind(self.user).bind(parent).bind(name).fetch_one(&self.pool).await.unwrap()
    }

    async fn restaurant(&self, name: &str) -> Uuid {
        let sql = "INSERT INTO restaurants (name, created_by, updated_by) SELECT $3, $1, $1 WHERE $2::uuid IS NOT NULL RETURNING id";
        self.insert(sql, self.user, name).await
    }

    async fn item(&self, restaurant: Uuid, name: &str) -> Uuid {
        let sql = "INSERT INTO items (restaurant_id, name, base_price_cents, created_by, updated_by) VALUES ($2, $3, 100, $1, $1) RETURNING id";
        self.insert(sql, restaurant, name).await
    }

    async fn offer(&self, restaurant: Uuid, title: &str) -> Uuid {
        let sql = "INSERT INTO offers (restaurant_id, title, base_price_cents, created_by) VALUES ($2, $3, 100, $1) RETURNING id";
        self.insert(sql, restaurant, title).await
    }

    async fn session(&self, restaurant: Uuid) -> Uuid {
        let sql = "INSERT INTO order_sessions (restaurant_id, status, created_by, updated_by) VALUES ($2, 0, $1, $1) RETURNING id";
        sqlx::query_scalar(sql).bind(self.user).bind(restaurant).fetch_one(&self.pool).await.unwrap()
    }

    async fn order(&self, session: Uuid, offer: Option<Uuid>, items: &[Uuid]) -> Uuid {
        let mut tx = self.pool.begin().await.unwrap();
        let order: Uuid = sqlx::query_scalar(
            "INSERT INTO orders (user_id, session_id, offer_id, total_price_cents) VALUES ($1, $2, $3, 100) RETURNING id",
        )
        .bind(self.user)
        .bind(session)
        .bind(offer)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        for (i, item) in items.iter().enumerate() {
            sqlx::query("INSERT INTO order_items (order_id, item_id, notes) VALUES ($1, $2, $3)")
                .bind(order)
                .bind(item)
                .bind(format!("note {i}"))
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        order
    }

    async fn run(&self, sql: &str, id: Uuid) {
        sqlx::query(sql).bind(id).execute(&self.pool).await.unwrap();
    }
}

/// E.g. `["Ayam: 2x 1 Nasi + 1 Teh", "Ayam: 1x [Menu] 1 Nasi"]`
fn describe(top: &[RestaurantTopOrders]) -> Vec<String> {
    top.iter()
        .flat_map(|r| {
            r.orders.iter().map(|o| {
                let offer = o.offer_title.as_ref().map(|t| format!("[{t}] ")).unwrap_or_default();
                let items: Vec<_> = o.items.iter().map(|i| format!("{} {}", i.quantity, i.name)).collect();
                format!("{}: {}x {offer}{}", r.restaurant_name, o.times_ordered, items.join(" + "))
            })
        })
        .collect()
}

fn state(pool: &PgPool) -> AppState {
    crate::state::build_state(
        Arc::new(AtomicBool::new(true)),
        pool.clone(),
        Arc::new(tokio::sync::Notify::new()),
        std::path::PathBuf::from("/tmp/test_uploads"),
        None,
        "http://localhost:5173".to_string(),
        None,
        None,
    )
}

#[sqlx::test]
async fn ranks_whole_orders_per_restaurant(pool: PgPool) {
    let db = Db::new(pool.clone()).await;
    assert!(top_orders(&pool).await.unwrap().is_empty());

    let ayam = db.restaurant("Ayam").await;
    let (nasi, teh) = (db.item(ayam, "Nasi").await, db.item(ayam, "Teh").await);
    let menu = db.offer(ayam, "Menu").await;
    let s = db.session(ayam).await;
    // Placed once, and the oldest: fourth
    db.order(s, None, &[teh]).await;
    // The order of the items doesn't matter (nor do notes)
    db.order(s, None, &[nasi, teh]).await;
    db.order(s, None, &[teh, nasi]).await;
    // Quantities and offers do
    db.order(s, None, &[nasi, teh, nasi]).await;
    db.order(s, Some(menu), &[nasi, teh]).await;
    // Cancelled sessions don't count
    let cancelled = db.session(ayam).await;
    for _ in 0..5 {
        db.order(cancelled, None, &[teh]).await;
    }
    db.run("UPDATE order_sessions SET status = 2 WHERE id = $1", cancelled).await;

    let bakso = db.restaurant("Bakso").await;
    let soup = db.item(bakso, "Soup").await;
    let s = db.session(bakso).await;
    db.order(s, None, &[soup]).await;

    let expected = ["Ayam: 2x 1 Nasi + 1 Teh", "Ayam: 1x [Menu] 1 Nasi + 1 Teh", "Ayam: 1x 2 Nasi + 1 Teh", "Bakso: 1x 1 Soup"];
    assert_eq!(describe(&top_orders(&pool).await.unwrap()), expected);

    // Same through the API
    let res = crate::app::build_app(state(&pool))
        .oneshot(Request::get("/api/stats/top-orders").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert!(res.status().is_success());
    let json: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(json["data"][0]["orders"][0]["times_ordered"], 2);
    assert_eq!(json["data"][1]["orders"][0]["items"][0]["name"], "Soup");
}

async fn read(db: &Db, cache: &StatsCache) -> Vec<String> {
    describe(&cache.get_or_calculate(|| top_orders(&db.pool)).await.unwrap())
}

/// Let pending notifications arrive, then make sure the result is cached.
async fn settle(db: &Db, cache: &StatsCache) {
    tokio::time::sleep(Duration::from_millis(200)).await;
    read(db, cache).await;
    let cached = cache.get_or_calculate(|| async { Err("not cached") }).await;
    assert!(cached.is_ok(), "the result should be cached");
}

async fn expect(db: &Db, cache: &StatsCache, change: &str, expected: &[&str]) {
    let mut actual = vec![];
    for _ in 0..100 {
        actual = read(db, cache).await;
        if actual == expected {
            return settle(db, cache).await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("outdated after: {change}\n  actual: {actual:?}\nexpected: {expected:?}");
}

#[sqlx::test]
async fn every_relevant_change_drops_the_cache(pool: PgPool) {
    let db = Db::new(pool.clone()).await;
    let cache = StatsCache::default();
    let listener = LiveEvents::new(cache.clone()).spawn_listener(pool.clone());

    let rid = db.restaurant("Ayam").await;
    let other = db.restaurant("Bakso").await;
    let nasi = db.item(rid, "Nasi").await;
    let menu = db.offer(rid, "Menu").await;
    let (s1, s2, s3) = (db.session(rid).await, db.session(rid).await, db.session(other).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    settle(&db, &cache).await;

    let order = db.order(s1, None, &[nasi]).await;
    expect(&db, &cache, "order placed", &["Ayam: 1x 1 Nasi"]).await;
    let second = db.order(s2, None, &[nasi]).await;
    expect(&db, &cache, "second order", &["Ayam: 2x 1 Nasi"]).await;
    db.run("DELETE FROM orders WHERE id = $1", second).await;
    expect(&db, &cache, "order deleted", &["Ayam: 1x 1 Nasi"]).await;
    sqlx::query("UPDATE orders SET session_id = $1 WHERE id = $2").bind(s3).bind(order).execute(&pool).await.unwrap();
    expect(&db, &cache, "order moved", &["Bakso: 1x 1 Nasi"]).await;
    db.run("UPDATE orders SET offer_id = $1", menu).await;
    expect(&db, &cache, "offer set", &["Bakso: 1x [Menu] 1 Nasi"]).await;
    db.run("UPDATE offers SET title = 'Combo' WHERE id = $1", menu).await;
    expect(&db, &cache, "offer renamed", &["Bakso: 1x [Combo] 1 Nasi"]).await;
    db.run("UPDATE items SET name = 'Mie' WHERE id = $1", nasi).await;
    expect(&db, &cache, "item renamed", &["Bakso: 1x [Combo] 1 Mie"]).await;
    db.run("UPDATE restaurants SET name = 'Soto' WHERE id = $1", other).await;
    expect(&db, &cache, "restaurant renamed", &["Soto: 1x [Combo] 1 Mie"]).await;
    db.run("UPDATE order_sessions SET status = 2 WHERE id = $1", s3).await;
    expect(&db, &cache, "session cancelled", &[]).await;
    db.run("UPDATE order_sessions SET status = 0 WHERE id = $1", s3).await;
    expect(&db, &cache, "session restored", &["Soto: 1x [Combo] 1 Mie"]).await;
    db.run("DELETE FROM order_sessions WHERE id = $1", s3).await;
    expect(&db, &cache, "session deleted", &[]).await;

    // Payments, other statuses and other edits keep the cache
    db.order(s1, None, &[nasi]).await;
    expect(&db, &cache, "order placed again", &["Ayam: 1x 1 Mie"]).await;
    sqlx::query("UPDATE order_items SET paid_at = NOW()").execute(&pool).await.unwrap();
    db.run("UPDATE order_sessions SET status = 1 WHERE id = $1", s1).await;
    db.run("UPDATE items SET name = name, base_price_cents = 200 WHERE id = $1", nasi).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(cache.get_or_calculate(|| async { Err("not cached") }).await.is_ok());

    // A lost database connection may hide changes: the cache is dropped
    sqlx::query("ALTER TABLE items DISABLE TRIGGER USER").execute(&pool).await.unwrap();
    db.run("UPDATE items SET name = 'Nasi' WHERE id = $1", nasi).await;
    assert_eq!(read(&db, &cache).await, ["Ayam: 1x 1 Mie"]);
    sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND query ILIKE 'LISTEN%'")
        .execute(&pool)
        .await
        .unwrap();
    expect(&db, &cache, "connection lost", &["Ayam: 1x 1 Nasi"]).await;

    listener.abort();
}

#[tokio::test]
async fn cache_only_keeps_results_known_to_be_current() {
    let cache = StatsCache::default();
    let runs = AtomicUsize::new(0);
    let calculate = || async {
        runs.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        Ok::<_, ()>(vec![])
    };

    // Not listening to changes: never kept
    cache.get_or_calculate(calculate).await.unwrap();
    cache.get_or_calculate(calculate).await.unwrap();
    assert_eq!(runs.swap(0, Ordering::SeqCst), 2);

    // Changed during the calculation: not kept
    cache.set_enabled(true);
    cache
        .get_or_calculate(|| async {
            cache.invalidate();
            Ok::<_, ()>(vec![])
        })
        .await
        .unwrap();

    // Simultaneous requests share one calculation, which is then kept
    let (a, b, c) =
        tokio::join!(cache.get_or_calculate(calculate), cache.get_or_calculate(calculate), cache.get_or_calculate(calculate));
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    cache.get_or_calculate(calculate).await.unwrap();
    assert_eq!(runs.swap(0, Ordering::SeqCst), 1);

    // Listener lost: dropped
    cache.set_enabled(false);
    cache.get_or_calculate(calculate).await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}
