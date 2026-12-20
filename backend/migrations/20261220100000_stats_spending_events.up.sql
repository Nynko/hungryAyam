-- Spending statistics also depend on each order's price and owner, and on user
-- names (see backend/src/features/stats).
DROP TRIGGER orders_stats_notify ON orders;
CREATE TRIGGER orders_stats_notify
    AFTER INSERT OR DELETE OR UPDATE OF session_id, offer_id, user_id, total_price_cents ON orders
    FOR EACH STATEMENT EXECUTE FUNCTION stats_notify();
CREATE TRIGGER users_stats_notify AFTER UPDATE ON users
    FOR EACH ROW WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION stats_notify();
