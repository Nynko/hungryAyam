-- Audit trail of session status changes, with who really made each change.
-- Before this, changes without a logged-in user (visitors, scheduler,
-- iPhone Shortcut) were attributed to the oldest user in the database. Users
-- now have to be logged in (a guest name is enough) to change a status.

-- NULL = not made by a user (scheduler, iPhone Shortcut): see
-- order_session_status_changes for who.
ALTER TABLE order_sessions ALTER COLUMN updated_by DROP NOT NULL;
-- NULL = reset by the scheduler (scheduled_task_log records when).
ALTER TABLE menu_section_items ALTER COLUMN updated_by DROP NOT NULL;

CREATE TABLE order_session_status_changes (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id uuid NOT NULL REFERENCES order_sessions(id) ON DELETE CASCADE,
    status smallint NOT NULL,
    actor text NOT NULL CHECK (actor IN ('user', 'scheduler', 'shortcut')),
    -- Set for actor = 'user' (NULL afterwards if that user is deleted)
    user_id uuid REFERENCES users(id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (actor = 'user' OR user_id IS NULL)
);

CREATE INDEX idx_order_session_status_changes_session
    ON order_session_status_changes (session_id, created_at);

-- Creation of existing sessions is known (created_by, created_at). Later
-- changes before this migration are not: their updated_by may be the
-- stand-in user, so they are not copied.
INSERT INTO order_session_status_changes (session_id, status, actor, user_id, created_at)
SELECT id, 0, 'user', created_by, created_at FROM order_sessions;
