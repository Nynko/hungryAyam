-- Editor is now granted by an admin only: the self-service by email domain is gone.
ALTER TABLE app_settings DROP COLUMN editor_email_domain;
