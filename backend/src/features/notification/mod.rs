use anyhow::{anyhow, Result};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use sqlx::PgPool;
use tracing::warn;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

/// Compute HMAC-SHA256 over `"{ts}|{phone}|{time_str}"`.
/// Returns a lowercase hex string.
pub fn sign(secret: &str, ts: i64, phone: &str, time_str: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts any key size");
    mac.update(format!("{ts}|{phone}|{time_str}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Verify that a signature is correct and that the timestamp is within
/// `max_age_secs` of now (prevents replay of old tokens).
pub fn verify(
    secret: &str,
    sig: &str,
    ts: i64,
    phone: &str,
    time_str: &str,
    max_age_secs: i64,
) -> Result<()> {
    let now = chrono::Utc::now().timestamp();
    if (now - ts).abs() > max_age_secs {
        return Err(anyhow!("token expired (ts={ts}, now={now})"));
    }

    let expected = sign(secret, ts, phone, time_str);

    // Constant-time comparison to avoid timing attacks
    if !constant_time_eq(sig.as_bytes(), expected.as_bytes()) {
        return Err(anyhow!("invalid signature"));
    }

    Ok(())
}

/// Render an SMS message template by substituting placeholders.
///
/// Supported placeholders:
/// - `{PickupTime}` → the pickup time string (e.g. "12:15")
/// - `{Orders}` → the orders summary (e.g. "2 Ayam Goreng\n1 Nasi")
///
/// Uses [`DEFAULT_SMS_TEMPLATE`] when `template` is `None`.
pub fn render_sms_message(template: Option<&str>, pickup_time: &str, orders: &str) -> String {
    template
        .unwrap_or(DEFAULT_SMS_TEMPLATE)
        .replace("{PickupTime}", pickup_time)
        .replace("{Orders}", orders)
}

/// Message used when a restaurant has no SMS message of its own.
/// Kept in sync with the placeholder of the SMS message field in the
/// restaurant settings (frontend).
pub const DEFAULT_SMS_TEMPLATE: &str =
    "Bonjour, est-il possible de commander à emporter pour {PickupTime} ? Ce serait :\n{Orders}\nMerci !";

/// Format a pickup time as `HH:MM` in the restaurant's timezone.
pub fn format_pickup_time(t: chrono::DateTime<chrono::Utc>, tz: chrono_tz::Tz) -> String {
    t.with_timezone(&tz).format("%H:%M").to_string()
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Build and send the order notification email for a session.
///
/// Fetches the order summary from DB, builds the signed body, records a
/// `notification_events` row (used by the OVH SMS fallback) and sends the email.
/// The row is written before sending so that an SMTP failure still ends up
/// covered by the fallback.
///
/// `sms_template` is the restaurant's own message template.
///
/// Callers must already have verified that email is configured and that the
/// session should receive a notification.
pub async fn send_order_notification(
    pool: &PgPool,
    session_id: Uuid,
    pickup_time: Option<chrono::DateTime<chrono::Utc>>,
    restaurant_name: &str,
    restaurant_phone: Option<&str>,
    email_service: &crate::features::email::EmailService,
    notification_email: &str,
    notification_secret: Option<&str>,
    sms_template: Option<&str>,
) -> anyhow::Result<()> {
    let summary = crate::features::order::service::aggregate_session_summary(pool, session_id, false)
        .await
        .unwrap_or_default();

    // Show the pickup time in the restaurant's local time, not UTC
    let timezone: Option<String> = sqlx::query_scalar!(
        r#"
        SELECT ros.timezone
        FROM order_sessions os
        JOIN restaurant_order_settings ros ON ros.restaurant_id = os.restaurant_id
        WHERE os.id = $1
        "#,
        session_id,
    )
    .fetch_optional(pool)
    .await
    .unwrap_or_default();
    let tz: chrono_tz::Tz = timezone
        .as_deref()
        .and_then(|t| t.parse().ok())
        .unwrap_or(chrono_tz::UTC);

    let pickup = pickup_time
        .map(|t| format_pickup_time(t, tz))
        .unwrap_or_else(|| "not set".to_string());

    let phone = restaurant_phone.unwrap_or("—");

    let orders_text = summary.to_text();
    let msg = render_sms_message(sms_template, &pickup, &orders_text);

    // Sign if secret is configured, and record the event for delivery tracking
    let sig_line = if let Some(secret) = notification_secret {
        let ts = chrono::Utc::now().timestamp();
        let sig = sign(secret, ts, phone, &pickup);
        if let Err(e) = sqlx::query!(
            r#"
            INSERT INTO notification_events
                (sig, session_id, ts, phone, time_str, orders, restaurant, message)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (sig) DO NOTHING
            "#,
            sig,
            session_id,
            ts,
            phone,
            pickup,
            orders_text,
            restaurant_name,
            msg,
        )
        .execute(pool)
        .await
        {
            warn!("send_order_notification: failed to insert notification_event: {e}");
        }
        format!("TS:{ts}\nSIG:{sig}\n")
    } else {
        String::new()
    };

    let body = format!(
        "{sig_line}RESTAURANT:{restaurant}\nPHONE:{phone}\nTIME:{pickup}\nBODY:{msg}",
        sig_line = sig_line,
        restaurant = restaurant_name,
        phone = phone,
        pickup = pickup,
        msg = msg,
    );

    if let Err(e) = email_service.send_plain(notification_email, "HungryAyam Order", body).await {
        warn!("send_order_notification: failed to send email: {e}");
        return Err(anyhow::anyhow!("Failed to send notification email: {e}"));
    }

    Ok(())
}

pub mod routes;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn pickup_time_uses_restaurant_timezone() {
        let winter = chrono::Utc.with_ymd_and_hms(2026, 11, 30, 11, 0, 0).unwrap();
        let summer = chrono::Utc.with_ymd_and_hms(2026, 7, 1, 10, 15, 0).unwrap();
        assert_eq!(format_pickup_time(winter, chrono_tz::Europe::Paris), "12:00");
        assert_eq!(format_pickup_time(summer, chrono_tz::Europe::Paris), "12:15");
        assert_eq!(format_pickup_time(winter, chrono_tz::Asia::Singapore), "19:00");
        assert_eq!(format_pickup_time(winter, chrono_tz::UTC), "11:00");
    }

    #[test]
    fn sms_message_falls_back_to_default_template() {
        assert_eq!(
            render_sms_message(None, "12:15", "2x Ayam Goreng"),
            "Bonjour, est-il possible de commander à emporter pour 12:15 ? Ce serait :\n2x Ayam Goreng\nMerci !"
        );
        assert_eq!(render_sms_message(Some("Pour {PickupTime}: {Orders}"), "12:15", "1x Nasi"), "Pour 12:15: 1x Nasi");
    }
}
