//! Live updates: tells open pages what changed, so they can refetch it.
//!
//! Database triggers announce changes on the `session_events` Postgres channel.
//! One listener per server relays them to every client connected to
//! `GET /api/live` (Server-Sent Events). Events only carry ids: clients load
//! the data through the regular endpoints.

use std::{convert::Infallible, time::Duration};

use axum::{
    extract::State,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    routing::get,
    Router,
};
use serde::{Deserialize, Serialize};
use sqlx::{postgres::PgListener, PgPool};
use tokio::sync::broadcast::{self, error::RecvError};
use tracing::warn;
use ts_rs::TS;
use uuid::Uuid;

use crate::{auth::middleware::SiteAccess, state::AppState};

#[cfg(test)]
mod tests;

const CHANNEL: &str = "session_events";
/// Must stay below nginx's `proxy_read_timeout` (30 s) for `/api/`.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "lowercase")]
#[ts(export)]
pub enum LiveEvent {
    /// A session, its orders or their payments changed (or it was deleted).
    Session { session_id: Uuid },
    /// A message was added to a session's chat.
    Messages { session_id: Uuid },
    /// Some events may have been missed: reload everything.
    Resync,
}

#[derive(Clone)]
pub struct LiveEvents(broadcast::Sender<LiveEvent>);

impl LiveEvents {
    pub fn new() -> Self {
        Self(broadcast::channel(256).0)
    }

    /// Relay database notifications to the connected clients, forever.
    pub fn spawn_listener(&self, pool: PgPool) -> tokio::task::JoinHandle<()> {
        let events = self.clone();
        tokio::spawn(async move {
            loop {
                if let Err(e) = events.listen(&pool).await {
                    warn!("Live updates: database listener failed, retrying: {e}");
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        })
    }

    async fn listen(&self, pool: &PgPool) -> sqlx::Result<()> {
        let mut listener = PgListener::connect_with(pool).await?;
        listener.listen(CHANNEL).await?;
        // Changes made while not listening were missed
        self.send(LiveEvent::Resync);
        loop {
            match listener.try_recv().await? {
                Some(n) => match serde_json::from_str(n.payload()) {
                    Ok(event) => self.send(event),
                    Err(e) => warn!("Live updates: invalid payload '{}': {e}", n.payload()),
                },
                // The connection was lost, and has been re-established
                None => self.send(LiveEvent::Resync),
            }
        }
    }

    fn send(&self, event: LiveEvent) {
        // Only fails when nobody is connected
        let _ = self.0.send(event);
    }
}

pub fn live_routes() -> Router<AppState> {
    Router::new().route("/api/live", get(live))
}

/// `GET /api/live` — stream of [`LiveEvent`]s.
async fn live(_site: SiteAccess, State(state): State<AppState>) -> impl IntoResponse {
    let stream = futures::stream::unfold(state.live.0.subscribe(), |mut rx| async move {
        let event = match rx.recv().await {
            Ok(event) => event,
            // This client is too slow and skipped some events
            Err(RecvError::Lagged(_)) => LiveEvent::Resync,
            Err(RecvError::Closed) => return None,
        };
        let data = serde_json::to_string(&event).expect("LiveEvent is serializable");
        Some((Ok::<_, Infallible>(Event::default().data(data)), rx))
    });
    // Ask nginx not to buffer the stream
    ([("x-accel-buffering", "no")], Sse::new(stream).keep_alive(KeepAlive::new().interval(KEEP_ALIVE)))
}
