-- Announce every change to an order session on the `session_events` channel, so
-- that open pages can refresh (see backend/src/features/live). Done with
-- triggers so that no code path (API, scheduler, SMS webhooks) can forget to.
-- Notifications are sent on commit, and identical ones are merged within a
-- transaction.

CREATE FUNCTION notify_session_event(kind text, session_id uuid) RETURNS void AS $$
    SELECT pg_notify('session_events', json_build_object('type', kind, 'session_id', session_id)::text);
$$ LANGUAGE sql;

CREATE FUNCTION order_sessions_notify() RETURNS trigger AS $$
BEGIN
    PERFORM notify_session_event('session', COALESCE(NEW.id, OLD.id));
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE FUNCTION orders_notify() RETURNS trigger AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        PERFORM notify_session_event('session', OLD.session_id);
    END IF;
    -- An order moved to another session changes both
    IF TG_OP <> 'DELETE' THEN
        PERFORM notify_session_event('session', NEW.session_id);
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE FUNCTION order_items_notify() RETURNS trigger AS $$
BEGIN
    PERFORM notify_session_event('session', o.session_id) FROM orders o WHERE o.id = NEW.order_id;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE FUNCTION session_messages_notify() RETURNS trigger AS $$
BEGIN
    PERFORM notify_session_event('messages', NEW.session_id);
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER order_sessions_notify AFTER INSERT OR UPDATE OR DELETE ON order_sessions
    FOR EACH ROW EXECUTE FUNCTION order_sessions_notify();
CREATE TRIGGER orders_notify AFTER INSERT OR UPDATE OR DELETE ON orders
    FOR EACH ROW EXECUTE FUNCTION orders_notify();
-- Items are only added or removed together with their order
CREATE TRIGGER order_items_notify AFTER UPDATE ON order_items
    FOR EACH ROW EXECUTE FUNCTION order_items_notify();
CREATE TRIGGER session_messages_notify AFTER INSERT ON session_messages
    FOR EACH ROW EXECUTE FUNCTION session_messages_notify();
