-- When the item was marked as paid (null = not paid yet)
ALTER TABLE order_items ADD COLUMN paid_at timestamptz;
