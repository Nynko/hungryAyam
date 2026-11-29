use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::{atomic::AtomicBool, Arc};
use tower::ServiceExt;
use uuid::Uuid;

use crate::{app::build_app, state::build_state, utils::password::sha256_hex};

/// Token of the iPhone automation (INCOMING_SMS_TOKEN).
const SECRET: &str = "incoming-token";
/// HMAC key for notifications — must not be accepted by /api/incoming-sms.
const NOTIFICATION_SECRET: &str = "notification-secret";

/// Seed settings, a user (with token), a restaurant and a session in `status`.
/// Returns (token, session_id).
async fn seed(pool: &PgPool, status: i16) -> (String, Uuid) {
    sqlx::query("INSERT INTO app_settings (id, access_hash) VALUES (1, $1)")
        .bind(sha256_hex("code"))
        .execute(pool)
        .await
        .unwrap();
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users (name, auth_method, role) VALUES ('tester', 'Password', 'Editor') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let token: String = sqlx::query_scalar(
        "INSERT INTO user_sessions (user_id, token, expires_at) \
         VALUES ($1, gen_random_uuid()::text, NOW() + INTERVAL '1 day') RETURNING token",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let restaurant_id: Uuid = sqlx::query_scalar(
        "INSERT INTO restaurants (name, created_by, updated_by) VALUES ('Ayam', $1, $1) RETURNING id",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let session_id: Uuid = sqlx::query_scalar(
        "INSERT INTO order_sessions (restaurant_id, status, created_by, updated_by) VALUES ($1, $2, $3, $3) RETURNING id",
    )
    .bind(restaurant_id)
    .bind(status)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (token, session_id)
}

/// Record a notification sent to the restaurant `sent_ago` hours ago.
async fn seed_event(pool: &PgPool, session_id: Uuid, phone: &str, sent_ago_hours: i32) -> String {
    let sig = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO notification_events (sig, session_id, ts, phone, time_str, orders, restaurant, message, email_sent_at) \
         VALUES ($1, $2, 0, $3, '12:15', '2 Ayam', 'Ayam', 'Bonjour, commande pour 12:15', NOW() - make_interval(hours => $4))",
    )
    .bind(&sig)
    .bind(session_id)
    .bind(phone)
    .bind(sent_ago_hours)
    .execute(pool)
    .await
    .unwrap();
    sig
}

fn app(pool: PgPool) -> Router {
    build_app(build_state(
        Arc::new(AtomicBool::new(true)),
        pool,
        Arc::new(tokio::sync::Notify::new()),
        std::path::PathBuf::from("/tmp/test_uploads"),
        None,
        "http://localhost:5173".to_string(),
        Some(NOTIFICATION_SECRET.to_string()),
        None,
    ).with_incoming_sms_token(Some(SECRET.to_string())))
}

async fn call(router: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn incoming(router: &Router, secret: &str, from: &str, text: &str) -> (StatusCode, Value) {
    call(
        router,
        Request::post("/api/incoming-sms")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {secret}"))
            .body(Body::from(json!({"from": from, "text": text}).to_string()))
            .unwrap(),
    )
    .await
}

async fn messages(router: &Router, token: &str, session_id: Uuid) -> Value {
    let (status, body) = call(
        router,
        Request::get(format!("/api/order-sessions/{session_id}/messages"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["data"]["messages"].clone()
}

#[sqlx::test]
async fn reply_is_attached_to_the_session_and_shown_in_chat(pool: PgPool) {
    let (token, session_id) = seed(&pool, 6).await; // SmsSent
    seed_event(&pool, session_id, "06 50 53 00 80", 1).await;
    let router = app(pool);

    // iPhone gives the sender in international format
    let (status, body) = incoming(&router, SECRET, "+33 6 50 53 00 80", "  OK pour 12h15 👍 ").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["matched"], true);
    assert_eq!(body["data"]["session_id"], session_id.to_string());

    let msgs = messages(&router, &token, session_id).await;
    assert_eq!(msgs.as_array().unwrap().len(), 1);
    assert_eq!(msgs[0]["direction"], "incoming");
    assert_eq!(msgs[0]["body"], "OK pour 12h15 👍");
}

#[sqlx::test]
async fn reply_goes_to_the_most_recent_order_for_that_number(pool: PgPool) {
    let (token, old_session) = seed(&pool, 4).await;
    seed_event(&pool, old_session, "+33650530080", 5).await;
    let new_session: Uuid = sqlx::query_scalar(
        "INSERT INTO order_sessions (restaurant_id, status, created_by, updated_by) \
         SELECT restaurant_id, 6, created_by, created_by FROM order_sessions WHERE id = $1 RETURNING id",
    )
    .bind(old_session)
    .fetch_one(&pool)
    .await
    .unwrap();
    seed_event(&pool, new_session, "+33650530080", 1).await;
    let router = app(pool);

    let (_, body) = incoming(&router, SECRET, "0650530080", "C'est noté").await;
    assert_eq!(body["data"]["session_id"], new_session.to_string());
    assert!(messages(&router, &token, old_session).await.as_array().unwrap().is_empty());
}

#[sqlx::test]
async fn reply_from_unknown_old_or_cancelled_is_not_stored(pool: PgPool) {
    let (_, session_id) = seed(&pool, 2).await; // Cancelled
    seed_event(&pool, session_id, "+33650530080", 1).await;
    let router = app(pool.clone());

    // Cancelled session
    let (_, body) = incoming(&router, SECRET, "+33650530080", "ok").await;
    assert_eq!(body["data"]["matched"], false);

    // Unknown number
    let (_, body) = incoming(&router, SECRET, "+33611111111", "ok").await;
    assert_eq!(body["data"]["matched"], false);

    // Notification older than 24h
    sqlx::query("UPDATE order_sessions SET status = 6").execute(&pool).await.unwrap();
    sqlx::query("UPDATE notification_events SET email_sent_at = NOW() - INTERVAL '25 hours'")
        .execute(&pool)
        .await
        .unwrap();
    let (_, body) = incoming(&router, SECRET, "+33650530080", "ok").await;
    assert_eq!(body["data"]["matched"], false);

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM session_messages").fetch_one(&pool).await.unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test]
async fn incoming_sms_requires_the_secret(pool: PgPool) {
    let (_, session_id) = seed(&pool, 6).await;
    seed_event(&pool, session_id, "+33650530080", 1).await;
    let router = app(pool);

    let (status, _) = incoming(&router, "wrong", "+33650530080", "ok").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The notification HMAC secret is not a valid token for this endpoint
    let (status, _) = incoming(&router, NOTIFICATION_SECRET, "+33650530080", "ok").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test]
async fn incoming_sms_disabled_without_token(pool: PgPool) {
    let (_, session_id) = seed(&pool, 6).await;
    seed_event(&pool, session_id, "+33650530080", 1).await;
    let router = build_app(build_state(
        Arc::new(AtomicBool::new(true)),
        pool,
        Arc::new(tokio::sync::Notify::new()),
        std::path::PathBuf::from("/tmp/test_uploads"),
        None,
        "http://localhost:5173".to_string(),
        Some(NOTIFICATION_SECRET.to_string()),
        None,
    ));

    let (status, _) = incoming(&router, NOTIFICATION_SECRET, "+33650530080", "ok").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test]
async fn confirmed_sms_appears_as_outgoing_message(pool: PgPool) {
    let (token, session_id) = seed(&pool, 3).await; // Requested
    let sig = seed_event(&pool, session_id, "+33650530080", 0).await;
    let router = app(pool);

    let (status, _) = call(&router, Request::get(format!("/api/confirm-sms?sig={sig}")).body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK);
    incoming(&router, SECRET, "+33650530080", "Parfait").await;

    let msgs = messages(&router, &token, session_id).await;
    assert_eq!(msgs.as_array().unwrap().len(), 2);
    assert_eq!(msgs[0]["direction"], "outgoing");
    assert_eq!(msgs[0]["body"], "Bonjour, commande pour 12:15");
    assert_eq!(msgs[0]["via"], "shortcut");
    assert_eq!(msgs[1]["direction"], "incoming");
}

// ── Admin replies and OVH replies ──────────────────────────────────────────

use axum::{extract::State, routing::{get, post}, Json};
use std::sync::Mutex;

use crate::features::sms::OvhSmsClient;

#[derive(Clone, Default)]
struct MockOvh {
    sent: Arc<Mutex<Vec<Value>>>,
    /// (id, sender, message) of SMS received on the OVH account
    incoming: Arc<Mutex<Vec<(i64, String, String)>>>,
    detail_calls: Arc<Mutex<usize>>,
}

async fn mock_ovh() -> (OvhSmsClient, MockOvh) {
    let mock = MockOvh::default();
    let app = Router::new()
        .route("/1.0/auth/time", get(|| async { Json(chrono::Utc::now().timestamp()) }))
        .route(
            "/1.0/sms/:svc/jobs",
            post(|State(m): State<MockOvh>, body: String| async move {
                let v: Value = serde_json::from_str(&body).unwrap();
                let receivers = v["receivers"].clone();
                m.sent.lock().unwrap().push(v);
                Json(json!({"ids": [1], "validReceivers": receivers, "invalidReceivers": [], "totalCreditsRemoved": 1}))
            }),
        )
        .route(
            "/1.0/sms/:svc/incoming",
            get(|State(m): State<MockOvh>| async move {
                Json(m.incoming.lock().unwrap().iter().map(|(id, _, _)| *id).collect::<Vec<_>>())
            }),
        )
        .route(
            "/1.0/sms/:svc/incoming/:id",
            get(|State(m): State<MockOvh>, axum::extract::Path((_, id)): axum::extract::Path<(String, i64)>| async move {
                *m.detail_calls.lock().unwrap() += 1;
                let all = m.incoming.lock().unwrap().clone();
                let (id, sender, message) = all.into_iter().find(|(i, _, _)| *i == id).unwrap();
                Json(json!({"id": id, "sender": sender, "message": message, "creationDatetime": "2030-01-01T12:00:00+01:00"}))
            }),
        )
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/1.0", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (OvhSmsClient::new(Some(base), "AK".into(), "AS".into(), "CK".into(), "sms-test-1".into(), None), mock)
}

fn app_with_sms(pool: PgPool, client: Option<OvhSmsClient>) -> Router {
    build_app(build_state(
        Arc::new(AtomicBool::new(true)),
        pool,
        Arc::new(tokio::sync::Notify::new()),
        std::path::PathBuf::from("/tmp/test_uploads"),
        None,
        "http://localhost:5173".to_string(),
        Some(NOTIFICATION_SECRET.to_string()),
        client,
    ).with_incoming_sms_token(Some(SECRET.to_string())))
}

async fn reply(router: &Router, token: &str, session_id: Uuid, body: &str) -> (StatusCode, Value) {
    call(
        router,
        Request::post(format!("/api/order-sessions/{session_id}/messages"))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(json!({"body": body}).to_string()))
            .unwrap(),
    )
    .await
}

async fn make_admin(pool: &PgPool) {
    sqlx::query("UPDATE users SET role = 'Admin'").execute(pool).await.unwrap();
}

async fn set_restaurant_sms(pool: &PgPool, phone: &str) {
    sqlx::query("UPDATE restaurants SET sms_phone_number = $1").bind(phone).execute(pool).await.unwrap();
}

#[sqlx::test]
async fn admin_reply_is_sent_through_ovh_and_shown(pool: PgPool) {
    let (token, session_id) = seed(&pool, 6).await;
    make_admin(&pool).await;
    set_restaurant_sms(&pool, "06 50 53 00 80").await;
    let (client, mock) = mock_ovh().await;
    let router = app_with_sms(pool, Some(client));

    let (status, body) = reply(&router, &token, session_id, "  Pouvez-vous ajouter une sauce ?  ").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let sent = mock.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["receivers"], json!(["+33650530080"]));
    assert_eq!(sent[0]["message"], "Pouvez-vous ajouter une sauce ?");

    let msgs = body["data"]["messages"].clone();
    assert_eq!(msgs[0]["direction"], "outgoing");
    assert_eq!(msgs[0]["via"], "ovh");
    assert_eq!(msgs[0]["sent_by_name"], "tester");
    assert_eq!(body["data"]["reply_enabled"], true);
}

#[sqlx::test]
async fn only_admins_can_reply(pool: PgPool) {
    let (token, session_id) = seed(&pool, 6).await; // Editor
    set_restaurant_sms(&pool, "+33650530080").await;
    let (client, mock) = mock_ovh().await;
    let router = app_with_sms(pool, Some(client));

    let (status, _) = reply(&router, &token, session_id, "Hello").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(mock.sent.lock().unwrap().is_empty());
}

#[sqlx::test]
async fn reply_disabled_without_ovh(pool: PgPool) {
    let (token, session_id) = seed(&pool, 6).await;
    make_admin(&pool).await;
    set_restaurant_sms(&pool, "+33650530080").await;
    let router = app_with_sms(pool, None);

    let (status, body) = call(
        &router,
        Request::get(format!("/api/order-sessions/{session_id}/messages"))
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["reply_enabled"], false);

    let (status, _) = reply(&router, &token, session_id, "Hello").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test]
async fn ovh_replies_are_polled_into_the_chat_once(pool: PgPool) {
    let (token, session_id) = seed(&pool, 6).await;
    seed_event(&pool, session_id, "06 50 53 00 80", 1).await;
    let (client, mock) = mock_ovh().await;
    mock.incoming.lock().unwrap().extend([
        (101, "+33650530080".to_string(), "Oui, sauce ajoutée".to_string()),
        (102, "+33611111111".to_string(), "Spam".to_string()),
    ]);

    // Nothing sent through OVH yet: no reply expected
    assert!(!crate::features::chat::ovh_reply_expected(&pool).await.unwrap());
    crate::features::chat::record_message(&pool, session_id, crate::features::chat::MessageDirection::Outgoing, "Sauce ?", "ovh", None)
        .await
        .unwrap();
    assert!(crate::features::chat::ovh_reply_expected(&pool).await.unwrap());

    let stored = crate::features::chat::poll_ovh_incoming(&pool, &client).await.unwrap();
    assert_eq!(stored, 1);
    assert_eq!(*mock.detail_calls.lock().unwrap(), 2);

    // Second poll: both already processed, nothing fetched again
    let stored = crate::features::chat::poll_ovh_incoming(&pool, &client).await.unwrap();
    assert_eq!(stored, 0);
    assert_eq!(*mock.detail_calls.lock().unwrap(), 2);

    let router = app_with_sms(pool, Some(client));
    let msgs = messages(&router, &token, session_id).await;
    let msgs = msgs.as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1]["direction"], "incoming");
    assert_eq!(msgs[1]["body"], "Oui, sauce ajoutée");
    assert_eq!(msgs[1]["via"], "ovh");
}
