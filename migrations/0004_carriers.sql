BEGIN;
DO $$ BEGIN
    IF current_database() <> 'crossops_db' THEN
        RAISE EXCEPTION 'Expected database crossops_db';
    END IF;
END $$;
-- The vault key is outside PostgreSQL. NULL means explicitly cleared.
CREATE TABLE logistics.carrier_accounts (
    code text PRIMARY KEY CHECK (code IN ('xingzhong','xinghan','yashang','fangxing')),
    sealed bytea CHECK (octet_length(sealed) BETWEEN 29 AND 4096),
    revision bigint NOT NULL DEFAULT 1,
    changed_at timestamptz NOT NULL DEFAULT now()
);
-- A local replay checkpoint never changes the paused state or the shipment.
ALTER TABLE logistics.update_items ADD COLUMN check_result text
    CHECK (check_result IN ('ok','no_history','mismatch','invalid_history'));
COMMIT;
