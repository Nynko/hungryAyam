-- Announce every change that can affect the statistics, so that their cache is
-- dropped (see backend/src/features/stats). Payments, notes and most status
-- changes don't matter. Deleting a session or restaurant cascades to its orders.

CREATE FUNCTION stats_notify() RETURNS trigger AS $$
BEGIN
    PERFORM pg_notify('session_events', '{"type":"stats"}');
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER orders_stats_notify
    AFTER INSERT OR DELETE OR UPDATE OF session_id, offer_id ON orders
    FOR EACH STATEMENT EXECUTE FUNCTION stats_notify();
CREATE TRIGGER order_items_stats_notify
    AFTER INSERT OR DELETE OR UPDATE OF order_id, item_id ON order_items
    FOR EACH STATEMENT EXECUTE FUNCTION stats_notify();
-- Orders of cancelled sessions (status 2) don't count
CREATE TRIGGER order_sessions_stats_notify AFTER UPDATE ON order_sessions
    FOR EACH ROW WHEN ((OLD.status = 2) <> (NEW.status = 2)) EXECUTE FUNCTION stats_notify();
CREATE TRIGGER items_stats_notify AFTER UPDATE ON items
    FOR EACH ROW WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION stats_notify();
CREATE TRIGGER restaurants_stats_notify AFTER UPDATE ON restaurants
    FOR EACH ROW WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION stats_notify();
CREATE TRIGGER offers_stats_notify AFTER UPDATE ON offers
    FOR EACH ROW WHEN (OLD.title IS DISTINCT FROM NEW.title) EXECUTE FUNCTION stats_notify();
