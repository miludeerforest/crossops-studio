BEGIN;
DO $$ BEGIN
    IF current_database() <> 'crossops_db' THEN
        RAISE EXCEPTION 'Expected database crossops_db';
    END IF;
END $$;
ALTER TABLE core.users ADD COLUMN IF NOT EXISTS logistics_read boolean NOT NULL DEFAULT false;
CREATE SCHEMA IF NOT EXISTS logistics;
-- The original SOP ID is stable. This is a read model, not a carrier job queue.
CREATE TABLE IF NOT EXISTS logistics.shipments (
    id bigint PRIMARY KEY,
    carrier_code text NOT NULL,
    carrier_name text NOT NULL,
    waybill text NOT NULL UNIQUE,
    inbound_number text NOT NULL,
    product_name text NOT NULL,
    product_sku text NOT NULL,
    route_time text NOT NULL,
    route_info text NOT NULL,
    status text NOT NULL,
    updated_at text NOT NULL,
    route_history jsonb NOT NULL CHECK (jsonb_typeof(route_history) = 'array'),
    imported_at timestamptz NOT NULL DEFAULT transaction_timestamp()
);
COMMIT;
