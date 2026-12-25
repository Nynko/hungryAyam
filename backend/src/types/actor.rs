use uuid::Uuid;

/// Who made a change, for the audit trail.
///
/// Changes are recorded with the real author: never a stand-in user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    /// A logged-in user (guest or password account).
    User(Uuid),
    /// Someone who passed the site password but has no user session.
    Visitor,
    /// The background scheduler (auto-close, auto-finish, SMS fallback…).
    Scheduler,
    /// The iPhone Shortcut, through a signed notification request.
    Shortcut,
}

impl Actor {
    /// Value stored in the `actor` column of audit tables.
    pub fn kind(&self) -> &'static str {
        match self {
            Actor::User(_) => "user",
            Actor::Visitor => "visitor",
            Actor::Scheduler => "scheduler",
            Actor::Shortcut => "shortcut",
        }
    }

    /// The user behind the change, if any (stored in `updated_by`).
    pub fn user_id(&self) -> Option<Uuid> {
        match self {
            Actor::User(id) => Some(*id),
            _ => None,
        }
    }
}
