use chrono::{NaiveDate, NaiveTime};
use uuid::Uuid;

/// AvailabilityRuleRow — maps directly to the `availability_rules` table.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(dead_code)]
pub struct AvailabilityRuleRow {
    pub id: Uuid,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub start_time: Option<NaiveTime>,
    pub end_time: Option<NaiveTime>,
    pub weekdays: Option<Vec<i16>>,
    pub public_holidays_country: Option<String>,
    pub public_holidays_mode: Option<String>,
    pub active: bool,
}

impl From<AvailabilityRuleRow> for super::domain::AvailabilityRule {
    fn from(r: AvailabilityRuleRow) -> Self {
        use super::domain::PublicHolidaysMode;
        Self {
            id: r.id,
            valid_from: r.valid_from,
            valid_to: r.valid_to,
            start_time: r.start_time,
            end_time: r.end_time,
            weekdays: r.weekdays,
            public_holidays_country: r.public_holidays_country,
            public_holidays_mode: r.public_holidays_mode.as_deref().and_then(|s| match s {
                "exclude" => Some(PublicHolidaysMode::Exclude),
                "only" => Some(PublicHolidaysMode::Only),
                _ => None,
            }),
            active: r.active,
        }
    }
}
