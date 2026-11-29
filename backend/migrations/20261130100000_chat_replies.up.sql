-- Who wrote an outgoing chat message from the app (NULL for automatic SMS).
ALTER TABLE session_messages ADD COLUMN sent_by UUID REFERENCES users(id) ON DELETE SET NULL;

-- SMS received on the OVH account that were already processed (matched to a
-- session or not), so the poller handles each one once.
CREATE TABLE ovh_incoming_processed (
    id            BIGINT PRIMARY KEY,
    processed_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
