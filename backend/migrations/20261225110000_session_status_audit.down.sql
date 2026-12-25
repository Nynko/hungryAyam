DROP TABLE order_session_status_changes;
-- Rows written without a user cannot get one back: the NOT NULL constraints
-- are only restored if no such row exists.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM order_sessions WHERE updated_by IS NULL) THEN
        ALTER TABLE order_sessions ALTER COLUMN updated_by SET NOT NULL;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM menu_section_items WHERE updated_by IS NULL) THEN
        ALTER TABLE menu_section_items ALTER COLUMN updated_by SET NOT NULL;
    END IF;
END $$;
