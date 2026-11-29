use axum::{
    extract::{Path, State},
    http::HeaderMap,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use ts_rs::TS;
use uuid::Uuid;

use super::{
    find_session_for_reply, list_messages, record_message, session_sms_phone, MessageDirection, SessionChat,
};
use crate::{
    auth::middleware::{AdminUser, SiteAccess},
    errors::api_errors::ApiError,
    state::AppState,
    types::response::ApiResponse,
};

pub fn chat_routes() -> Router<AppState> {
    Router::new()
        .route("/api/incoming-sms", post(incoming_sms))
        .route("/api/order-sessions/:id/messages", get(get_messages).post(send_message))
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct IncomingSmsRequest {
    /// Sender phone number, any common format.
    pub from: String,
    pub text: String,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct IncomingSmsResponse {
    /// False if no recent order was sent to this number (reply not stored).
    pub matched: bool,
    pub session_id: Option<Uuid>,
}

/// Called by the iPhone automation when a restaurant replies to an order SMS.
/// Authenticated with `Authorization: Bearer <INCOMING_SMS_TOKEN>`.
async fn incoming_sms(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<IncomingSmsRequest>,
) -> Result<Json<ApiResponse<IncomingSmsResponse>>, ApiError> {
    let Some(secret) = state.incoming_sms_token.as_deref() else {
        warn!("incoming-sms called but INCOMING_SMS_TOKEN is not set");
        return Err(ApiError::BadRequest("Incoming SMS not configured".to_string()));
    };
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !crate::features::notification::constant_time_eq(token.as_bytes(), secret.as_bytes()) {
        warn!("incoming-sms: invalid or missing token");
        return Err(ApiError::Unauthorized);
    }

    let text = request.text.trim();
    if text.is_empty() {
        return Err(ApiError::BadRequest("Empty message".to_string()));
    }

    let Some(session_id) = find_session_for_reply(&state.db, &request.from).await? else {
        info!("incoming-sms: no recent order sent to {}, reply ignored", request.from);
        return Ok(Json(ApiResponse::success(IncomingSmsResponse { matched: false, session_id: None })));
    };

    record_message(&state.db, session_id, MessageDirection::Incoming, text, "shortcut", None).await?;
    info!("incoming-sms: reply stored for session {session_id}");
    Ok(Json(ApiResponse::success(IncomingSmsResponse { matched: true, session_id: Some(session_id) })))
}

/// Chat messages of a session, oldest first.
async fn get_messages(
    _site: SiteAccess,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<SessionChat>>, ApiError> {
    Ok(Json(ApiResponse::success(SessionChat {
        messages: list_messages(&state.db, id).await?,
        reply_enabled: state.sms_client.is_some(),
    })))
}

/// Longest reply accepted (about 4 SMS).
const MAX_REPLY_CHARS: usize = 600;

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct SendMessageRequest {
    pub body: String,
}

/// Reply to the restaurant from the chat (admin only): sent by SMS through OVH.
/// The restaurant's answer comes back to the OVH account and is polled into
/// the chat by the scheduler.
async fn send_message(
    AdminUser(admin): AdminUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<SendMessageRequest>,
) -> Result<Json<ApiResponse<SessionChat>>, ApiError> {
    let client = state.sms_client.as_ref().ok_or_else(|| {
        ApiError::BadRequest("Sending SMS is not configured on the server (OVH_* variables).".to_string())
    })?;
    let body = request.body.trim();
    if body.is_empty() {
        return Err(ApiError::BadRequest("Empty message".to_string()));
    }
    if body.chars().count() > MAX_REPLY_CHARS {
        return Err(ApiError::BadRequest(format!("Message too long (max {MAX_REPLY_CHARS} characters)")));
    }
    let phone = session_sms_phone(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::BadRequest("This restaurant has no SMS number.".to_string()))?;

    client
        .send(&phone, body)
        .await
        .map_err(|e| ApiError::Internal(format!("SMS not sent: {e:#}")))?;
    record_message(&state.db, id, MessageDirection::Outgoing, body, "ovh", Some(admin.id)).await?;
    // Start polling for the answer
    state.scheduler_notify.notify_one();

    Ok(Json(ApiResponse::success(SessionChat {
        messages: list_messages(&state.db, id).await?,
        reply_enabled: true,
    })))
}
