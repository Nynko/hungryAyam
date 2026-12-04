DROP TRIGGER session_messages_notify ON session_messages;
DROP TRIGGER order_items_notify ON order_items;
DROP TRIGGER orders_notify ON orders;
DROP TRIGGER order_sessions_notify ON order_sessions;
DROP FUNCTION session_messages_notify();
DROP FUNCTION order_items_notify();
DROP FUNCTION orders_notify();
DROP FUNCTION order_sessions_notify();
DROP FUNCTION notify_session_event(text, uuid);
