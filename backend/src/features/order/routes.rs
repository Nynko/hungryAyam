use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{delete, get, post},
    Router,
};
use uuid::Uuid;

use crate::{
    auth::middleware::{AuthUser, EditorUser, SiteAccess},
    errors::{api_errors::ApiError, json_extractor::ApiJson},
    features::order::{
        domain::{
            order::Order,
            order_session::OrderSession,
            order_settings::RestaurantOrderSettings,
        },
        dto::{
            CreateOrderRequest, CreateOrderSessionRequest, MoveOrderToSessionRequest,
            OrderSessionStatusResponse, OrderSummary, SessionOrderSummary,
            SetItemsPaidRequest, UpdateOrderSessionRequest, UpdateOrderSettingsRequest,
        },
        repository::SessionJoin,
        service::aggregate_session_summary,
    },
    state::AppState,
    types::response::ApiResponse,
};

pub fn order_routes() -> Router<AppState> {
    Router::new()
        // ── Order Session routes ──────────────────────────────────
        .route("/api/order-sessions", post(create_session))
        .route("/api/order-sessions/:id", get(get_session))
        .route("/api/update-order-session", post(update_session))
        .route("/api/order-sessions/:id", delete(delete_session))
        // Session lifecycle transitions
        .route("/api/order-sessions/:id/cancel", post(cancel_session))
        .route("/api/order-sessions/:id/close", post(close_session))
        .route("/api/order-sessions/:id/request", post(request_session))
        .route("/api/order-sessions/:id/mark-sms-sent", post(mark_sms_sent_session))
        .route("/api/order-sessions/:id/confirm", post(confirm_session))
        .route("/api/order-sessions/:id/finish", post(finish_session))
        .route("/api/order-sessions/:id/reopen", post(reopen_session))
        .route("/api/order-sessions/:id/summary", get(get_session_summary))
        .route("/api/order-sessions/:id/paid-items", post(set_items_paid))
        // Session listing
        .route(
            "/api/restaurants/:restaurant_id/order-sessions",
            get(list_sessions_for_restaurant),
        )
        .route(
            "/api/restaurants/:restaurant_id/order-sessions/active",
            get(get_active_session),
        )
        .route(
            "/api/restaurants/:restaurant_id/order-sessions/open",
            get(list_open_sessions),
        )
        // ── Order routes ──────────────────────────────────────────
        .route("/api/orders", post(create_order))
        .route("/api/orders/:id", get(get_order))
        .route("/api/orders/:id", delete(delete_order))
        .route("/api/orders/:id/move-to-session", post(move_order_to_session))
        .route(
            "/api/order-sessions/:session_id/orders",
            get(list_orders_for_session),
        )
        .route(
            "/api/order-sessions/:session_id/orders/summaries",
            get(list_order_summaries),
        )
        .route(
            "/api/order-sessions/:session_id/orders/mine",
            get(list_my_orders_in_session),
        )
        .route(
            "/api/restaurants/:restaurant_id/orders/mine",
            get(list_my_orders_in_open_sessions),
        )
        // ── Restaurant Order Settings routes ──────────────────────
        .route(
            "/api/restaurants/:restaurant_id/order-settings",
            get(get_order_settings),
        )
        .route(
            "/api/update-order-settings",
            post(update_order_settings),
        )
}

// ==================== ORDER SESSION HANDLERS ====================

/// Create a new order session (requires authenticated user)
#[derive(Debug, serde::Deserialize)]
pub struct CreateSessionParams {
    /// When true, return the restaurant's open session instead of creating a
    /// new one if exactly one is already open (200 OK instead of 201 Created).
    /// Fails if several are open.
    #[serde(default)]
    pub join_existing: bool,
}

pub async fn create_session(
    AuthUser(user): AuthUser,
    State(app_state): State<AppState>,
    Query(params): Query<CreateSessionParams>,
    ApiJson(request): ApiJson<CreateOrderSessionRequest>,
) -> Result<(StatusCode, ApiJson<ApiResponse<OrderSession>>), ApiError> {
    if !params.join_existing {
        let session = app_state
            .order_service
            .create_session(request, user.id)
            .await?;
        return Ok((StatusCode::CREATED, ApiJson(ApiResponse::success(session))));
    }

    match app_state
        .order_service
        .create_or_join_session(request, user.id)
        .await?
    {
        SessionJoin::Created(session) => Ok((StatusCode::CREATED, ApiJson(ApiResponse::success(session)))),
        SessionJoin::Joined(session) => Ok((StatusCode::OK, ApiJson(ApiResponse::success(session)))),
        SessionJoin::Ambiguous => Err(ApiError::BadRequest(
            "Several pickup times are now available. Please choose one.".to_string(),
        )),
    }
}

/// Get an order session by ID (with orders and items)
pub async fn get_session(
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSession>>, ApiError> {
    let session = app_state
        .order_service
        .get_session_with_orders(id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(session)))
}

/// Update an order session's mutable fields (requires editor user)
pub async fn update_session(
    EditorUser(user): EditorUser,
    State(app_state): State<AppState>,
    ApiJson(request): ApiJson<UpdateOrderSessionRequest>,
) -> Result<ApiJson<ApiResponse<OrderSession>>, ApiError> {
    let session = app_state
        .order_service
        .update_session(request, user.id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(session)))
}

/// Delete a cancelled order session (requires editor user)
pub async fn delete_session(
    EditorUser(_user): EditorUser,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<()>>, ApiError> {
    let deleted = app_state.order_service.delete_session(id).await?;
    if deleted {
        Ok(ApiJson(ApiResponse::success(())))
    } else {
        Err(ApiError::NotFound)
    }
}

/// Resolve a user ID for `updated_by` audit fields on session state transitions.
/// Uses the authenticated user's ID when available; falls back to the first user
/// in the database (same system-user fallback used by the scheduler).
async fn resolve_user_id(auth: Option<AuthUser>, db: &sqlx::PgPool) -> Result<Uuid, ApiError> {
    if let Some(AuthUser(user)) = auth {
        return Ok(user.id);
    }
    sqlx::query_scalar!(r#"SELECT id FROM users ORDER BY created_at ASC LIMIT 1"#)
        .fetch_optional(db)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .ok_or_else(|| ApiError::Internal("No users in database".to_string()))
}

/// Cancel an order session
pub async fn cancel_session(
    _site: SiteAccess,
    auth: Option<AuthUser>,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSessionStatusResponse>>, ApiError> {
    let user_id = resolve_user_id(auth, &app_state.db).await?;
    let session = app_state
        .order_service
        .cancel_session(id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(OrderSessionStatusResponse {
        session,
    })))
}

/// Close an order session — stop accepting new orders
pub async fn close_session(
    _site: SiteAccess,
    auth: Option<AuthUser>,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSessionStatusResponse>>, ApiError> {
    let user_id = resolve_user_id(auth, &app_state.db).await?;
    let session = app_state
        .order_service
        .close_session(id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(OrderSessionStatusResponse {
        session,
    })))
}

#[derive(Debug, serde::Deserialize)]
pub struct SessionSummaryParams {
    /// When true, leave out the items already marked as paid.
    #[serde(default)]
    pub unpaid_only: bool,
}

/// `GET /api/order-sessions/:id/summary`
///
/// Returns the aggregated order summary for a session: regular items grouped
/// by (item + note) and offer groups with slot combos. Matches the frontend
/// display logic exactly.
pub async fn get_session_summary(
    _site: SiteAccess,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(params): Query<SessionSummaryParams>,
) -> Result<ApiJson<ApiResponse<SessionOrderSummary>>, ApiError> {
    let summary = aggregate_session_summary(&app_state.db, id, params.unpaid_only)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(ApiJson(ApiResponse::success(summary)))
}

/// `POST /api/order-sessions/:id/paid-items`
///
/// Marks items as paid or unpaid, for anyone's order: whoever is at the till
/// can tick for the group. Returns the session's updated orders.
pub async fn set_items_paid(
    _site: SiteAccess,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
    ApiJson(request): ApiJson<SetItemsPaidRequest>,
) -> Result<ApiJson<ApiResponse<Vec<Order>>>, ApiError> {
    let orders = app_state
        .order_service
        .set_items_paid(id, &request.order_item_ids, request.paid)
        .await?;
    Ok(ApiJson(ApiResponse::success(orders)))
}

/// Send an order request to the restaurant — transitions Closed → Requested
/// and sends the notification email (HMAC-signed) so the iPhone Shortcut
/// can forward it as an SMS.
pub async fn request_session(
    _site: SiteAccess,
    auth: Option<AuthUser>,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSessionStatusResponse>>, ApiError> {
    let user_id = resolve_user_id(auth, &app_state.db).await?;
    let session = app_state
        .order_service
        .request_session(id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;

    // Send notification email if SMTP and a notification address are configured.
    // This is the manual equivalent of the scheduler's auto-close notification.
    if let Some(svc) = &app_state.email_service {
        let notification_email: Option<String> = sqlx::query_scalar!(
            r#"SELECT notification_email FROM app_settings WHERE id = 1"#
        )
        .fetch_optional(&app_state.db)
        .await
        .ok()
        .flatten()
        .flatten();

        if let Some(to) = notification_email.as_deref() {
            // Fetch restaurant info
            let restaurant = sqlx::query!(
                r#"SELECT name, sms_phone_number, sms_message_template FROM restaurants WHERE id = $1"#,
                session.restaurant_id,
            )
            .fetch_optional(&app_state.db)
            .await
            .ok()
            .flatten();

            if let Some(r) = restaurant {
                if let Err(e) = crate::features::notification::send_order_notification(
                    &app_state.db,
                    session.id,
                    session.pickup_time,
                    &r.name,
                    r.sms_phone_number.as_deref(),
                    svc,
                    to,
                    app_state.notification_secret.as_deref(),
                    r.sms_message_template.as_deref(),
                ).await {
                    tracing::warn!("request_session: notification failed: {e}");
                    // Don't fail the request — status was already updated
                }
            }
        }
    }

    Ok(ApiJson(ApiResponse::success(OrderSessionStatusResponse {
        session,
    })))
}

/// Manually mark a session as SMS-sent — transitions Closed/Requested → SmsSent
pub async fn mark_sms_sent_session(
    _site: SiteAccess,
    auth: Option<AuthUser>,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSessionStatusResponse>>, ApiError> {
    let user_id = resolve_user_id(auth, &app_state.db).await?;
    let session = app_state
        .order_service
        .mark_sms_sent(id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(OrderSessionStatusResponse {
        session,
    })))
}

/// Confirm the restaurant will fulfil the order — transitions Closed/Requested → Confirmed
pub async fn confirm_session(
    _site: SiteAccess,
    auth: Option<AuthUser>,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSessionStatusResponse>>, ApiError> {
    let user_id = resolve_user_id(auth, &app_state.db).await?;
    let session = app_state
        .order_service
        .confirm_session(id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(OrderSessionStatusResponse {
        session,
    })))
}

/// Mark a session as finished — transitions Confirmed → Finished
pub async fn finish_session(
    _site: SiteAccess,
    auth: Option<AuthUser>,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSessionStatusResponse>>, ApiError> {
    let user_id = resolve_user_id(auth, &app_state.db).await?;
    let session = app_state
        .order_service
        .finish_session(id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(OrderSessionStatusResponse {
        session,
    })))
}

/// Reopen a closed session — resume accepting orders
pub async fn reopen_session(
    _site: SiteAccess,
    auth: Option<AuthUser>,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<OrderSessionStatusResponse>>, ApiError> {
    let user_id = resolve_user_id(auth, &app_state.db).await?;
    let session = app_state
        .order_service
        .reopen_session(id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(OrderSessionStatusResponse {
        session,
    })))
}

/// List all open sessions for a restaurant (by pickup time, ascending)
pub async fn list_open_sessions(
    State(app_state): State<AppState>,
    Path(restaurant_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Vec<OrderSession>>>, ApiError> {
    let sessions = app_state
        .order_service
        .list_open_sessions(restaurant_id)
        .await?;
    Ok(ApiJson(ApiResponse::success(sessions)))
}

/// List all sessions for a restaurant (most recent first)
pub async fn list_sessions_for_restaurant(
    State(app_state): State<AppState>,
    Path(restaurant_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Vec<OrderSession>>>, ApiError> {
    let sessions = app_state
        .order_service
        .list_sessions_by_restaurant(restaurant_id)
        .await?;
    Ok(ApiJson(ApiResponse::success(sessions)))
}

/// Get the currently active (Open) session for a restaurant
pub async fn get_active_session(
    State(app_state): State<AppState>,
    Path(restaurant_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Option<OrderSession>>>, ApiError> {
    let session = app_state
        .order_service
        .get_active_session(restaurant_id)
        .await?;
    Ok(ApiJson(ApiResponse::success(session)))
}

// ==================== ORDER HANDLERS ====================

/// Create a new order (requires authenticated user).
/// If no session_id is given, resolves or auto-creates a session.
pub async fn create_order(
    AuthUser(user): AuthUser,
    State(app_state): State<AppState>,
    ApiJson(request): ApiJson<CreateOrderRequest>,
) -> Result<(StatusCode, ApiJson<ApiResponse<Order>>), ApiError> {
    let order = app_state
        .order_service
        .create_order(request, user.id)
        .await?;
    Ok((StatusCode::CREATED, ApiJson(ApiResponse::success(order))))
}

/// Get an order by ID (with items)
pub async fn get_order(
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Order>>, ApiError> {
    let order = app_state
        .order_service
        .get_order(id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(order)))
}

/// Delete an order (only while the parent session is Open; user must own the order)
pub async fn delete_order(
    AuthUser(user): AuthUser,
    State(app_state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<()>>, ApiError> {
    let deleted = app_state.order_service.delete_order(id, user.id, user.role).await?;
    if deleted {
        Ok(ApiJson(ApiResponse::success(())))
    } else {
        Err(ApiError::NotFound)
    }
}

/// Move an order to a different session
pub async fn move_order_to_session(
    AuthUser(user): AuthUser,
    State(app_state): State<AppState>,
    Path(order_id): Path<Uuid>,
    ApiJson(request): ApiJson<MoveOrderToSessionRequest>,
) -> Result<ApiJson<ApiResponse<Order>>, ApiError> {
    let order = app_state
        .order_service
        .move_order_to_session(order_id, request.new_session_id, user.id, user.role)
        .await?;
    Ok(ApiJson(ApiResponse::success(order)))
}

/// List all orders in a session (with items)
pub async fn list_orders_for_session(
    State(app_state): State<AppState>,
    Path(session_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Vec<Order>>>, ApiError> {
    let orders = app_state
        .order_service
        .list_orders_by_session(session_id)
        .await?;
    Ok(ApiJson(ApiResponse::success(orders)))
}

/// List lightweight order summaries for a session (no item details)
pub async fn list_order_summaries(
    State(app_state): State<AppState>,
    Path(session_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Vec<OrderSummary>>>, ApiError> {
    let summaries = app_state
        .order_service
        .list_order_summaries(session_id)
        .await?;
    Ok(ApiJson(ApiResponse::success(summaries)))
}

/// List orders placed by the current user in a session (with items)
pub async fn list_my_orders_in_session(
    AuthUser(user): AuthUser,
    State(app_state): State<AppState>,
    Path(session_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Vec<Order>>>, ApiError> {
    let orders = app_state
        .order_service
        .list_orders_by_user_in_session(session_id, user.id)
        .await?;
    Ok(ApiJson(ApiResponse::success(orders)))
}

/// List orders placed by the current user across all open sessions for a restaurant
pub async fn list_my_orders_in_open_sessions(
    AuthUser(user): AuthUser,
    State(app_state): State<AppState>,
    Path(restaurant_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<Vec<Order>>>, ApiError> {
    let orders = app_state
        .order_service
        .list_orders_by_user_in_open_sessions(restaurant_id, user.id)
        .await?;
    Ok(ApiJson(ApiResponse::success(orders)))
}

// ==================== ORDER SETTINGS HANDLERS ====================

/// Get order settings for a restaurant (creates defaults if none exist)
pub async fn get_order_settings(
    State(app_state): State<AppState>,
    Path(restaurant_id): Path<Uuid>,
) -> Result<ApiJson<ApiResponse<RestaurantOrderSettings>>, ApiError> {
    let settings = app_state
        .order_service
        .get_order_settings(restaurant_id)
        .await?;
    Ok(ApiJson(ApiResponse::success(settings)))
}

/// Update order settings for a restaurant (requires editor user)
pub async fn update_order_settings(
    EditorUser(_user): EditorUser,
    State(app_state): State<AppState>,
    ApiJson(request): ApiJson<UpdateOrderSettingsRequest>,
) -> Result<ApiJson<ApiResponse<RestaurantOrderSettings>>, ApiError> {
    let settings = app_state
        .order_service
        .update_order_settings(request)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(ApiJson(ApiResponse::success(settings)))
}
