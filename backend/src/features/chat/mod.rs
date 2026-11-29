//! Chat with the restaurant, per order session.
//!
//! - Outgoing messages are the order SMS, recorded when the iPhone Shortcut
//!   confirms it (`/api/confirm-sms`) or the OVH fallback sends it.
//! - Admins can also reply from the chat; those messages are sent through OVH.
//! - Incoming messages are the restaurant's replies: pushed by an iPhone
//!   automation to `/api/incoming-sms`, or polled from the OVH account (replies
//!   to SMS sent through OVH). They are attached to the session of the most
//!   recent notification sent to that phone number.

use anyhow::Result;
use serde::Serialize;
use sqlx::PgPool;
use ts_rs::TS;
use uuid::Uuid;

use crate::features::{order::domain::order_session::OrderSessionStatus, sms::normalize_phone};

pub mod routes;
#[cfg(test)]
mod tests;

/// Replies are matched to notifications sent within this window.
const REPLY_WINDOW_HOURS: f64 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum MessageDirection {
    /// Sent to the restaurant.
    Outgoing,
    /// Received from the restaurant.
    Incoming,
}

impl MessageDirection {
    fn as_str(self) -> &'static str {
        match self {
            Self::Outgoing => "outgoing",
            Self::Incoming => "incoming",
        }
    }
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct SessionMessage {
    pub id: Uuid,
    pub session_id: Uuid,
    pub direction: MessageDirection,
    pub body: String,
    /// `shortcut` (sent/received by the iPhone) or `ovh` (OVH API).
    pub via: String,
    /// Name of the admin who wrote it from the app (outgoing replies only).
    pub sent_by_name: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Messages of a session, plus whether replying from the app is possible.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct SessionChat {
    pub messages: Vec<SessionMessage>,
    /// True if the server can send SMS (OVH configured). Replying also
    /// requires being an admin.
    pub reply_enabled: bool,
}

pub async fn record_message(
    pool: &PgPool,
    session_id: Uuid,
    direction: MessageDirection,
    body: &str,
    via: &str,
    sent_by: Option<Uuid>,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO session_messages (session_id, direction, body, via, sent_by) VALUES ($1, $2, $3, $4, $5)",
        session_id,
        direction.as_str(),
        body,
        via,
        sent_by,
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_messages(pool: &PgPool, session_id: Uuid) -> Result<Vec<SessionMessage>> {
    let rows = sqlx::query!(
        r#"
        SELECT m.id, m.session_id, m.direction, m.body, m.via, m.created_at,
               u.name as "sent_by_name?"
        FROM session_messages m
        LEFT JOIN users u ON u.id = m.sent_by
        WHERE m.session_id = $1
        ORDER BY m.created_at ASC
        "#,
        session_id,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| SessionMessage {
            id: r.id,
            session_id: r.session_id,
            direction: if r.direction == "incoming" { MessageDirection::Incoming } else { MessageDirection::Outgoing },
            body: r.body,
            via: r.via,
            sent_by_name: r.sent_by_name,
            created_at: r.created_at,
        })
        .collect())
}

/// Find the session a reply from `from` belongs to: the most recent
/// notification sent to that number in the last 24 hours whose session isn't
/// cancelled.
pub async fn find_session_for_reply(pool: &PgPool, from: &str) -> Result<Option<Uuid>> {
    let Some(from) = normalize_phone(from) else {
        return Ok(None);
    };
    let candidates = sqlx::query!(
        r#"
        SELECT ne.session_id as "session_id!", ne.phone
        FROM notification_events ne
        JOIN order_sessions os ON os.id = ne.session_id
        WHERE ne.email_sent_at > NOW() - make_interval(hours => $1)
          AND os.status <> $2
        ORDER BY ne.email_sent_at DESC
        "#,
        REPLY_WINDOW_HOURS as i32,
        OrderSessionStatus::Cancelled.as_i16(),
    )
    .fetch_all(pool)
    .await?;
    Ok(candidates
        .into_iter()
        .find(|c| normalize_phone(&c.phone).as_deref() == Some(from.as_str()))
        .map(|c| c.session_id))
}

/// Phone number SMS for a session should be sent to (the restaurant's SMS number).
pub async fn session_sms_phone(pool: &PgPool, session_id: Uuid) -> Result<Option<String>> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT r.sms_phone_number
        FROM order_sessions os
        JOIN restaurants r ON r.id = os.restaurant_id
        WHERE os.id = $1
        "#,
        session_id,
    )
    .fetch_optional(pool)
    .await?
    .flatten())
}

/// True if an SMS went out through OVH in the last 24 hours, i.e. a reply may
/// arrive on the OVH account and is worth polling for.
pub async fn ovh_reply_expected(pool: &PgPool) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM session_messages
            WHERE via = 'ovh' AND direction = 'outgoing'
              AND created_at > NOW() - make_interval(hours => $1)
        ) as "exists!"
        "#,
        REPLY_WINDOW_HOURS as i32,
    )
    .fetch_one(pool)
    .await?)
}

/// Fetch SMS received on the OVH account since the last 24 hours, and attach
/// the new ones to their session. Each OVH message is processed once.
/// Returns the number of replies stored.
pub async fn poll_ovh_incoming(pool: &PgPool, client: &crate::features::sms::OvhSmsClient) -> Result<usize> {
    let since = chrono::Utc::now() - chrono::Duration::hours(REPLY_WINDOW_HOURS as i64);
    let ids = client.list_incoming(since).await?;
    if ids.is_empty() {
        return Ok(0);
    }

    let processed: Vec<i64> = sqlx::query_scalar!(
        "SELECT id FROM ovh_incoming_processed WHERE id = ANY($1)",
        &ids,
    )
    .fetch_all(pool)
    .await?;

    let mut stored = 0;
    for id in ids.into_iter().filter(|id| !processed.contains(id)) {
        let sms = client.get_incoming(id).await?;
        match find_session_for_reply(pool, &sms.sender).await? {
            Some(session_id) => {
                record_message(pool, session_id, MessageDirection::Incoming, sms.message.trim(), "ovh", None).await?;
                stored += 1;
                tracing::info!("OVH reply {id} stored for session {session_id}");
            }
            None => tracing::info!("OVH reply {id} from {} matches no recent order, ignored", sms.sender),
        }
        sqlx::query!("INSERT INTO ovh_incoming_processed (id) VALUES ($1) ON CONFLICT DO NOTHING", id)
            .execute(pool)
            .await?;
    }
    Ok(stored)
}
