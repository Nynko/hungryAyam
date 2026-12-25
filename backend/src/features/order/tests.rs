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
    use crate::types::actor::Actor;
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

    // ── Paid items ────────────────────────────────────────────────

    async fn get(router: &Router, token: &str, uri: &str) -> Value {
        let req = Request::get(uri)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap()
    }

    async fn seed_item(pool: &PgPool, user_id: Uuid, rid: Uuid, name: &str, cents: i32) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO items (restaurant_id, name, base_price_cents, created_by, updated_by) \
             VALUES ($1, $2, $3, $4, $4) RETURNING id",
        )
        .bind(rid)
        .bind(name)
        .bind(cents)
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn new_session(router: &Router, token: &str, rid: Uuid) -> String {
        let (status, s) = create(router, token, "/api/order-sessions", session_body(rid, "2030-01-01T12:00:00Z")).await;
        assert_eq!(status, StatusCode::CREATED, "{s}");
        s["data"]["id"].as_str().unwrap().to_string()
    }

    fn order_body(rid: Uuid, session_id: &str, items: &[Uuid]) -> Value {
        let items: Vec<Value> =
            items.iter().map(|id| json!({"item_id": id, "slot_id": null, "notes": null})).collect();
        json!({"restaurant_id": rid, "session_id": session_id, "offer_id": null, "items": items})
    }

    /// Place an order and return the ids of its order items.
    async fn place(router: &Router, token: &str, rid: Uuid, session_id: &str, items: &[Uuid]) -> Vec<String> {
        let (status, o) = create(router, token, "/api/orders", order_body(rid, session_id, items)).await;
        assert_eq!(status, StatusCode::CREATED, "{o}");
        o["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_string())
            .collect()
    }

    async fn paid_count(pool: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM order_items WHERE paid_at IS NOT NULL")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[sqlx::test]
    async fn paid_items_leave_only_the_unpaid_summary(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let nasi = seed_item(&pool, user_id, rid, "Nasi", 1000).await;
        let sid = new_session(&router, &token, rid).await;
        let items = place(&router, &token, rid, &sid, &[nasi, nasi]).await;

        let uri = format!("/api/order-sessions/{sid}/paid-items");
        let full = format!("/api/order-sessions/{sid}/summary");
        let unpaid = format!("{full}?unpaid_only=true");

        let (status, body) = create(&router, &token, &uri, json!({"order_item_ids": [items[0]], "paid": true})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let paid = body["data"][0]["items"].as_array().unwrap().iter().filter(|i| !i["paid_at"].is_null()).count();
        assert_eq!(paid, 1);
        assert_eq!(get(&router, &token, &unpaid).await["data"]["regular_items"][0]["quantity"], 1);
        assert_eq!(get(&router, &token, &full).await["data"]["regular_items"][0]["quantity"], 2);

        // Still possible once finished, and reversible
        sqlx::query("UPDATE order_sessions SET status = 5").execute(&pool).await.unwrap();
        let (status, _) = create(&router, &token, &uri, json!({"order_item_ids": [items[0]], "paid": false})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(get(&router, &token, &unpaid).await["data"]["regular_items"][0]["quantity"], 2);
    }

    #[sqlx::test]
    async fn paying_one_item_of_an_offer_pays_the_whole_order(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let main = seed_item(&pool, user_id, rid, "Ayam", 1000).await;
        let drink = seed_item(&pool, user_id, rid, "Es Teh", 300).await;
        let sid = new_session(&router, &token, rid).await;
        let bundle = place(&router, &token, rid, &sid, &[main, drink]).await;
        place(&router, &token, rid, &sid, &[main]).await;

        // Turn the first order into an offer order
        let offer_id: Uuid = sqlx::query_scalar(
            "INSERT INTO offers (restaurant_id, title, base_price_cents, created_by) VALUES ($1, 'Menu', 1200, $2) RETURNING id",
        )
        .bind(rid)
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE orders SET offer_id = $1 WHERE id = (SELECT order_id FROM order_items WHERE id = $2::uuid)")
            .bind(offer_id)
            .bind(&bundle[0])
            .execute(&pool)
            .await
            .unwrap();

        let uri = format!("/api/order-sessions/{sid}/paid-items");
        let (status, body) = create(&router, &token, &uri, json!({"order_item_ids": [bundle[0]], "paid": true})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(paid_count(&pool).await, 2); // both bundle items, not the other order

        let summary = get(&router, &token, &format!("/api/order-sessions/{sid}/summary?unpaid_only=true")).await;
        assert_eq!(summary["data"]["offer_groups"], json!([]));
        assert_eq!(summary["data"]["regular_items"][0]["quantity"], 1);
    }

    #[sqlx::test]
    async fn invalid_payments_are_rejected_and_change_nothing(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let nasi = seed_item(&pool, user_id, rid, "Nasi", 1000).await;
        let s1 = new_session(&router, &token, rid).await;
        let s2 = new_session(&router, &token, rid).await;
        let mine = place(&router, &token, rid, &s1, &[nasi]).await;
        let other = place(&router, &token, rid, &s2, &[nasi]).await;
        let uri = format!("/api/order-sessions/{s1}/paid-items");

        // One valid id + one from another session; nothing selected; no site access
        let mixed = json!({"order_item_ids": [mine[0], other[0]], "paid": true});
        assert!(!create(&router, &token, &uri, mixed).await.0.is_success());
        assert!(!create(&router, &token, &uri, json!({"order_item_ids": [], "paid": true})).await.0.is_success());
        let valid = json!({"order_item_ids": [mine[0]], "paid": true});
        assert_eq!(create(&router, "wrong-token", &uri, valid.clone()).await.0, StatusCode::FORBIDDEN);

        // Cancelled session
        let (status, _) = create(&router, &token, &format!("/api/order-sessions/{s1}/cancel"), json!({})).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!create(&router, &token, &uri, valid).await.0.is_success());

        assert_eq!(paid_count(&pool).await, 0);
    }

    // ── Concurrency ───────────────────────────────────────────────

    #[sqlx::test]
    async fn concurrent_payments_do_not_deadlock_or_overwrite(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let nasi = seed_item(&pool, user_id, rid, "Nasi", 1000).await;
        let sid = new_session(&router, &token, rid).await;
        let items = place(&router, &token, rid, &sid, &[nasi; 6]).await;
        let uri = format!("/api/order-sessions/{sid}/paid-items");

        // Overlapping selections, in opposite orders
        let results = futures::future::join_all((0..10).map(|i| {
            let (router, token, uri, mut ids) = (router.clone(), token.clone(), uri.clone(), items.clone());
            if i % 2 == 0 { ids.reverse(); }
            tokio::spawn(async move {
                create(&router, &token, &uri, json!({"order_item_ids": ids, "paid": true})).await
            })
        }))
        .await;
        for r in results {
            let (status, body) = r.unwrap();
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        assert_eq!(paid_count(&pool).await, 6);

        // Only the first payment set paid_at
        let distinct: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT paid_at) FROM order_items")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(distinct, 1);
    }

    #[sqlx::test]
    async fn only_one_concurrent_send_request_wins(pool: PgPool) {
        let (_, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let sid = new_session(&router, &token, rid).await;
        let (status, _) = create(&router, &token, &format!("/api/order-sessions/{sid}/close"), json!({})).await;
        assert_eq!(status, StatusCode::OK);

        let uri = format!("/api/order-sessions/{sid}/request");
        let results = futures::future::join_all((0..10).map(|_| {
            let (router, token, uri) = (router.clone(), token.clone(), uri.clone());
            tokio::spawn(async move { create(&router, &token, &uri, json!({})).await.0 })
        }))
        .await;
        let won = results.into_iter().filter(|r| r.as_ref().unwrap().is_success()).count();
        assert_eq!(won, 1);
    }

    #[sqlx::test]
    async fn stale_status_transition_is_refused(pool: PgPool) {
        use crate::features::order::domain::order_session::OrderSessionStatus as S;
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let sid: Uuid = new_session(&router, &token, rid).await.parse().unwrap();
        let repo = OrderRepository::new(pool.clone());

        // Cancelled between the check (Confirmed) and the write (Finished)
        sqlx::query("UPDATE order_sessions SET status = 2").execute(&pool).await.unwrap();
        let result = repo.set_session_status(sid, &[S::Confirmed], S::Finished, Actor::User(user_id)).await.unwrap();
        assert!(result.is_none());
        assert_eq!(repo.get_session_by_id(sid).await.unwrap().unwrap().status, S::Cancelled);
    }

    /// `(status, actor, user_id)` of each recorded status change, oldest first.
    async fn status_changes(pool: &PgPool, sid: &str) -> Vec<(i16, String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT status, actor, user_id FROM order_session_status_changes \
             WHERE session_id = $1::uuid ORDER BY created_at, id",
        )
        .bind(sid)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test]
    async fn status_changes_record_who_really_made_them(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let sid = new_session(&router, &token, rid).await;

        // A logged-in user closes the session
        let (status, _) = create(&router, &token, &format!("/api/order-sessions/{sid}/close"), json!({})).await;
        assert_eq!(status, StatusCode::OK);

        // A visitor with only the site password, no name, is refused
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/order-sessions/{sid}/reopen"))
            .header("cookie", format!("site_access={}", sha256_hex("test_access_code")))
            .body(Body::empty())
            .unwrap();
        let resp = router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // A guest who only gave a name can reopen it
        let (status, guest) = create(&router, &token, "/api/auth/guest", json!({ "name": "Alice" })).await;
        assert_eq!(status, StatusCode::CREATED, "{guest}");
        let guest_id: Uuid = guest["data"]["user"]["id"].as_str().unwrap().parse().unwrap();
        let guest_token = guest["data"]["token"].as_str().unwrap();
        let (status, _) = create(&router, guest_token, &format!("/api/order-sessions/{sid}/reopen"), json!({})).await;
        assert_eq!(status, StatusCode::OK);

        assert_eq!(
            status_changes(&pool, &sid).await,
            vec![
                (0, "user".to_string(), Some(user_id)),
                (1, "user".to_string(), Some(user_id)),
                (0, "user".to_string(), Some(guest_id)),
            ]
        );
        let updated_by: Option<Uuid> = sqlx::query_scalar("SELECT updated_by FROM order_sessions WHERE id = $1::uuid")
            .bind(&sid)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(updated_by, Some(guest_id));
    }

    #[sqlx::test]
    async fn refused_status_change_is_not_recorded(pool: PgPool) {
        use crate::features::order::domain::order_session::OrderSessionStatus as S;
        let (_, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let sid = new_session(&router, &token, rid).await;
        let repo = OrderRepository::new(pool.clone());

        let result = repo
            .set_session_status(sid.parse().unwrap(), &[S::Confirmed], S::Finished, Actor::Scheduler)
            .await
            .unwrap();
        assert!(result.is_none());
        assert_eq!(status_changes(&pool, &sid).await.len(), 1); // creation only
    }

    /// The close transaction is held open while an order is being placed: the
    /// order must wait for it, then be refused (the SMS is already written).
    #[sqlx::test]
    async fn order_waiting_on_a_closing_session_is_refused(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let nasi = seed_item(&pool, user_id, rid, "Nasi", 1000).await;
        let sid = new_session(&router, &token, rid).await;

        let mut closing = pool.begin().await.unwrap();
        sqlx::query("UPDATE order_sessions SET status = 1").execute(&mut *closing).await.unwrap();

        let body = order_body(rid, &sid, &[nasi]);
        let placing = tokio::spawn(async move { create(&router, &token, "/api/orders", body).await });
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!placing.is_finished(), "the order should wait for the session lock");
        closing.commit().await.unwrap();

        let (status, body) = placing.await.unwrap();
        assert!(!status.is_success(), "{body}");
        let orders: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders").fetch_one(&pool).await.unwrap();
        assert_eq!(orders, 0);
    }

    #[sqlx::test]
    async fn deleting_the_last_order_never_loses_a_new_one(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let nasi = seed_item(&pool, user_id, rid, "Nasi", 1000).await;

        for _ in 0..20 {
            let sid = new_session(&router, &token, rid).await;
            let (_, first) = create(&router, &token, "/api/orders", order_body(rid, &sid, &[nasi])).await;
            let first_id: Uuid = first["data"]["id"].as_str().unwrap().parse().unwrap();

            let repo = OrderRepository::new(pool.clone());
            let session_id: Uuid = sid.parse().unwrap();
            let body = order_body(rid, &sid, &[nasi]);
            let (deleted, (status, second)) = tokio::join!(
                repo.delete_order(first_id, session_id),
                create(&router, &token, "/api/orders", body),
            );
            assert!(deleted.unwrap().0);

            // Either the new order was refused, or it is still there
            if status.is_success() {
                let id: Uuid = second["data"]["id"].as_str().unwrap().parse().unwrap();
                assert!(repo.get_order_by_id(id).await.unwrap().is_some(), "accepted order was lost");
            } else {
                assert!(repo.get_session_by_id(session_id).await.unwrap().is_none());
            }
        }
    }

    #[sqlx::test]
    async fn opposite_moves_do_not_deadlock(pool: PgPool) {
        let (user_id, token, rid) = seed(&pool).await;
        let router = app(pool.clone());
        let nasi = seed_item(&pool, user_id, rid, "Nasi", 1000).await;
        let s1 = new_session(&router, &token, rid).await;
        let s2 = new_session(&router, &token, rid).await;
        let mut orders = vec![];
        for s in [&s1, &s2, &s1, &s2] {
            let (_, o) = create(&router, &token, "/api/orders", order_body(rid, s, &[nasi])).await;
            orders.push(o["data"]["id"].as_str().unwrap().to_string());
        }
        let move_to = |order: &str, session: &str| {
            let (router, token) = (router.clone(), token.clone());
            let uri = format!("/api/orders/{order}/move-to-session");
            let body = json!({"new_session_id": session});
            async move { create(&router, &token, &uri, body).await }
        };
        for _ in 0..10 {
            let (a, b) = tokio::join!(move_to(&orders[0], &s2), move_to(&orders[1], &s1));
            assert!(a.0.is_success() && b.0.is_success(), "{} {}", a.1, b.1);
            let (a, b) = tokio::join!(move_to(&orders[0], &s1), move_to(&orders[1], &s2));
            assert!(a.0.is_success() && b.0.is_success(), "{} {}", a.1, b.1);
        }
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