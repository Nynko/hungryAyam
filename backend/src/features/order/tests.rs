// Order feature tests
//
// TODO: Add tests for:
// - OrderSession lifecycle (create → close → send, create → cancel)
// - Session status transition validation (e.g. cannot cancel a sent session)
// - Order creation with auto-session creation
// - Order creation with explicit session
// - Order price computation (single items, duplicates)
// - Item validation (wrong restaurant, nonexistent items)
// - Order deletion rules (only while session is Open)
// - RestaurantOrderSettings CRUD and defaults
// - Edge cases: expired sessions, allow_late behaviour

#[cfg(test)]
mod order_session_tests {
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
        Router,
    };
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use std::sync::{atomic::AtomicBool, Arc};
    use tokio::sync::Notify;
    use tower::ServiceExt;
    use uuid::Uuid;

    use crate::{
        app::build_app,
        features::order::{domain::order_session::CreateOrderSession, repository::{OrderRepository, SessionJoin}},
        state::build_state,
        utils::password::sha256_hex,
    };

    /// Seed app settings, a user with a session token, and a restaurant.
    /// Returns (user_id, token, restaurant_id).
    async fn seed(pool: &PgPool) -> (Uuid, String, Uuid) {
        sqlx::query("INSERT INTO app_settings (id, access_hash) VALUES (1, $1)")
            .bind(sha256_hex("test_access_code"))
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
        (user_id, token, restaurant_id)
    }

    fn app(pool: PgPool) -> Router {
        let state = build_state(
            Arc::new(AtomicBool::new(true)),
            pool,
            Arc::new(Notify::new()),
            std::path::PathBuf::from("/tmp/test_uploads"),
            None,
            "http://localhost:5173".to_string(),
            None,
            None,
        );
        build_app(state)
    }

    fn session_body(restaurant_id: Uuid, pickup: &str) -> Value {
        json!({
            "restaurant_id": restaurant_id,
            "start_date": "2030-01-01T09:00:00Z",
            "end_date": "2030-01-01T11:00:00Z",
            "pickup_time": pickup,
            "allow_late": false,
        })
    }

    async fn create(router: &Router, token: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn open_session_count(pool: &PgPool, restaurant_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM order_sessions WHERE restaurant_id = $1 AND status = 0")
            .bind(restaurant_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn join_existing_reuses_the_open_session(pool: PgPool) {
        let (_, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let join = "/api/order-sessions?join_existing=true";

        // B creates the slot with their pickup time
        let (status, b) = create(&router, &token, join, session_body(rid, "2030-01-01T12:30:00Z")).await;
        assert_eq!(status, StatusCode::CREATED, "{b}");

        // A, whose page still shows no slot, joins B's instead of creating a second one
        let (status, a) = create(&router, &token, join, session_body(rid, "2030-01-01T12:00:00Z")).await;
        assert_eq!(status, StatusCode::OK, "{a}");
        assert_eq!(a["data"]["id"], b["data"]["id"]);
        assert_eq!(a["data"]["pickup_time"], "2030-01-01T12:30:00Z");
        assert_eq!(open_session_count(&pool, rid).await, 1);
    }

    #[sqlx::test]
    async fn explicit_new_slot_still_creates_and_join_then_refuses(pool: PgPool) {
        let (_, token, rid) = seed(&pool).await;
        let router = app(pool.clone());

        let (s1, _) = create(&router, &token, "/api/order-sessions", session_body(rid, "2030-01-01T12:00:00Z")).await;
        let (s2, _) = create(&router, &token, "/api/order-sessions", session_body(rid, "2030-01-01T13:00:00Z")).await;
        assert_eq!((s1, s2), (StatusCode::CREATED, StatusCode::CREATED));
        assert_eq!(open_session_count(&pool, rid).await, 2);

        // Two slots open: joining is ambiguous, nothing is created
        let (status, body) =
            create(&router, &token, "/api/order-sessions?join_existing=true", session_body(rid, "2030-01-01T12:00:00Z")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(open_session_count(&pool, rid).await, 2);
    }

    #[sqlx::test]
    async fn item_availability_rule_is_enforced_for_the_pickup_day(pool: PgPool) {
        let (_, token, rid) = seed(&pool).await;
        let router = app(pool.clone());

        let (status, item) = create(&router, &token, "/api/items", json!({
            "restaurant_id": rid, "name": "Couscous du mardi", "description": null,
            "base_price_cents": 1200, "image_url": null, "tags": []
        })).await;
        assert!(status.is_success(), "{item}");
        let item_id = item["data"]["id"].as_str().unwrap().to_string();

        // Tuesdays only (ISO: Monday = 0)
        let (status, rule) = create(&router, &token, "/api/availability-rules", json!({
            "valid_from": null, "valid_to": null, "start_time": null, "end_time": null,
            "weekdays": [1], "public_holidays_country": null, "public_holidays_mode": null, "active": true
        })).await;
        assert!(status.is_success(), "{rule}");
        let (status, body) = create(&router, &token, &format!("/api/items/{item_id}/availability-rule"),
            json!({"availability_rule_id": rule["data"]["id"]})).await;
        assert!(status.is_success(), "{body}");

        let session_on = |day: &str| json!({
            "restaurant_id": rid,
            "start_date": format!("2030-01-{day}T09:00:00Z"),
            "end_date": format!("2030-01-{day}T11:00:00Z"),
            "pickup_time": format!("2030-01-{day}T12:00:00Z"),
            "allow_late": false,
        });
        let order = |session_id: &Value| json!({
            "restaurant_id": rid, "session_id": session_id, "offer_id": null,
            "items": [{"item_id": item_id, "slot_id": null, "notes": null}]
        });

        // 2030-01-01 is a Tuesday: accepted
        let (_, tuesday) = create(&router, &token, "/api/order-sessions", session_on("01")).await;
        let (status, body) = create(&router, &token, "/api/orders", order(&tuesday["data"]["id"])).await;
        assert!(status.is_success(), "{body}");

        // 2030-01-02 is a Wednesday: refused, naming the item
        let (_, wednesday) = create(&router, &token, "/api/order-sessions", session_on("02")).await;
        let (status, body) = create(&router, &token, "/api/orders", order(&wednesday["data"]["id"])).await;
        assert!(!status.is_success());
        assert!(body["error"].as_str().unwrap().contains("Couscous du mardi"), "{body}");
    }

    #[sqlx::test]
    async fn concurrent_joins_create_a_single_session(pool: PgPool) {
        let (user_id, _, rid) = seed(&pool).await;
        let repo = OrderRepository::new(pool.clone());

        let attempts = (0..10).map(|i| {
            let repo = repo.clone();
            tokio::spawn(async move {
                let req = CreateOrderSession {
                    restaurant_id: rid,
                    start_date: "2030-01-01T09:00:00Z".parse().unwrap(),
                    end_date: "2030-01-01T11:00:00Z".parse().unwrap(),
                    pickup_time: Some(format!("2030-01-01T12:{:02}:00Z", i).parse().unwrap()),
                    allow_late: false,
                };
                repo.create_session_unless_open(req, user_id).await.unwrap()
            })
        });
        let results = futures::future::join_all(attempts).await;

        let mut created = 0;
        let mut ids = std::collections::HashSet::new();
        for r in results {
            match r.unwrap() {
                SessionJoin::Created(s) => { created += 1; ids.insert(s.id); }
                SessionJoin::Joined(s) => { ids.insert(s.id); }
                SessionJoin::Ambiguous => panic!("unexpected ambiguous result"),
            }
        }
        assert_eq!(created, 1);
        assert_eq!(ids.len(), 1);
        assert_eq!(open_session_count(&pool, rid).await, 1);
    }
}

#[cfg(test)]
mod order_tests {
    #[test]
    fn placeholder() {
        assert!(true);
    }
}

#[cfg(test)]
mod order_settings_tests {
    #[test]
    fn placeholder() {
        assert!(true);
    }
}