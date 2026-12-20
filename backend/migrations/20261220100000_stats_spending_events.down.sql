DROP TRIGGER users_stats_notify ON users;
DROP TRIGGER orders_stats_notify ON orders;
CREATE TRIGGER orders_stats_notify
    AFTER INSERT OR DELETE OR UPDATE OF session_id, offer_id ON orders
    FOR EACH STATEMENT EXECUTE FUNCTION stats_notify();
