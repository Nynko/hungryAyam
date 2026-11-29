-- Chat between the group and the restaurant, per order session:
-- outgoing = SMS sent to the restaurant, incoming = the restaurant's replies.
CREATE TABLE session_messages (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id  UUID NOT NULL REFERENCES order_sessions(id) ON DELETE CASCADE,
    direction   TEXT NOT NULL CHECK (direction IN ('outgoing', 'incoming')),
    body        TEXT NOT NULL,
    -- How the message travelled: 'shortcut' (iPhone) or 'ovh' (fallback)
    via         TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX session_messages_session_idx ON session_messages (session_id, created_at);
