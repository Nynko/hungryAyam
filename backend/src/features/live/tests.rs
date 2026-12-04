use std::{
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use super::LiveEvent;

/// Read the next event of the stream (skipping keep-alives, and statistics
/// events which have their own tests).
async fn next_event(body: &mut Body) -> LiveEvent {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = body.frame().await.expect("stream ended").unwrap().into_data().unwrap();
            let text = String::from_utf8(frame.to_vec()).unwrap();
            if let Some(data) = text.strip_prefix("data:") {
                let event = serde_json::from_str(data.trim()).unwrap();
                if event != LiveEvent::Stats {
                    return event;
                }
            }
        }
    })
    .await
    .expect("no live event received")
}

async fn insert(pool: &PgPool, sql: &str, ids: &[Uuid]) -> Uuid {
    let mut q = sqlx::query_scalar(sql);
    for id in ids {
        q = q.bind(id);
    }
    q.fetch_one(pool).await.unwrap()
}

#[sqlx::test]
async fn clients_are_told_about_every_kind_of_change(pool: PgPool) {
    let hash = crate::utils::password::sha256_hex("test_access_code");
    sqlx::query("INSERT INTO app_settings (id, access_hash) VALUES (1, $1)").bind(&hash).execute(&pool).await.unwrap();
    let state = crate::state::build_state(
        Arc::new(AtomicBool::new(true)),
        pool.clone(),
        Arc::new(tokio::sync::Notify::new()),
        std::path::PathBuf::from("/tmp/test_uploads"),
        None,
        "http://localhost:5173".to_string(),
        None,
        None,
    );
    let live = state.live.clone();
    let router = crate::app::build_app(state);

    // Site access is required
    let res = router.clone().oneshot(Request::get("/api/live").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let request = || {
        Request::get("/api/live").header("cookie", format!("site_access={hash}")).body(Body::empty()).unwrap()
    };
    let res = router.clone().oneshot(request()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "text/event-stream");
    assert_eq!(res.headers()["x-accel-buffering"], "no");
    let mut a = res.into_body();
    let mut b = router.oneshot(request()).await.unwrap().into_body();

    let listener = live.spawn_listener(pool.clone());
    assert_eq!(next_event(&mut a).await, LiveEvent::Resync);
    assert_eq!(next_event(&mut b).await, LiveEvent::Resync);

    let user = insert(&pool, "INSERT INTO users (name, auth_method) VALUES ('t', 'Guest') RETURNING id", &[]).await;
    let rid = insert(&pool, "INSERT INTO restaurants (name, created_by, updated_by) VALUES ('Ayam', $1, $1) RETURNING id", &[user]).await;
    let item = insert(&pool, "INSERT INTO items (restaurant_id, name, base_price_cents, created_by, updated_by) VALUES ($1, 'Nasi', 100, $2, $2) RETURNING id", &[rid, user]).await;
    let new_session = "INSERT INTO order_sessions (restaurant_id, status, created_by, updated_by) VALUES ($1, 0, $2, $2) RETURNING id";

    let s1 = insert(&pool, new_session, &[rid, user]).await;
    let s1_changed = LiveEvent::Session { session_id: s1 };
    assert_eq!(next_event(&mut a).await, s1_changed);
    assert_eq!(next_event(&mut b).await, s1_changed); // every client gets it
    let s2 = insert(&pool, new_session, &[rid, user]).await;
    let s2_changed = LiveEvent::Session { session_id: s2 };
    assert_eq!(next_event(&mut a).await, s2_changed);

    // Order placed
    let order = insert(&pool, "INSERT INTO orders (user_id, session_id, total_price_cents) VALUES ($1, $2, 200) RETURNING id", &[user, s1]).await;
    assert_eq!(next_event(&mut a).await, s1_changed);
    for _ in 0..2 {
        insert(&pool, "INSERT INTO order_items (order_id, item_id) VALUES ($1, $2) RETURNING id", &[order, item]).await;
    }
    // Two items paid together: a single event
    sqlx::query("UPDATE order_items SET paid_at = NOW()").execute(&pool).await.unwrap();
    assert_eq!(next_event(&mut a).await, s1_changed);
    // Order moved: both sessions
    sqlx::query("UPDATE orders SET session_id = $1").bind(s2).execute(&pool).await.unwrap();
    assert_eq!(next_event(&mut a).await, s1_changed);
    assert_eq!(next_event(&mut a).await, s2_changed);
    // Status changed
    sqlx::query("UPDATE order_sessions SET status = 1 WHERE id = $1").bind(s1).execute(&pool).await.unwrap();
    assert_eq!(next_event(&mut a).await, s1_changed);
    // Chat message
    insert(&pool, "INSERT INTO session_messages (session_id, direction, body, via) VALUES ($1, 'incoming', 'ok', 'ovh') RETURNING id", &[s1]).await;
    assert_eq!(next_event(&mut a).await, LiveEvent::Messages { session_id: s1 });
    // Order, then session deleted
    sqlx::query("DELETE FROM orders").execute(&pool).await.unwrap();
    assert_eq!(next_event(&mut a).await, s2_changed);
    sqlx::query("DELETE FROM order_sessions WHERE id = $1").bind(s1).execute(&pool).await.unwrap();
    assert_eq!(next_event(&mut a).await, s1_changed);

    // Database connection lost: clients are told to reload, then events resume
    sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND query ILIKE 'LISTEN%'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(next_event(&mut a).await, LiveEvent::Resync);
    sqlx::query("UPDATE order_sessions SET status = 1 WHERE id = $1").bind(s2).execute(&pool).await.unwrap();
    assert_eq!(next_event(&mut a).await, s2_changed);

    listener.abort();
}
