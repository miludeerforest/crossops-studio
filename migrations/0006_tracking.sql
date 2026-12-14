BEGIN;
DO $$ BEGIN
    IF current_database() <> 'crossops_db' THEN
        RAISE EXCEPTION 'Expected database crossops_db';
    END IF;
END $$;
-- The web role can enqueue but cannot complete a shipment or mutate the route.
ALTER TABLE logistics.update_items
    DROP CONSTRAINT update_items_state_check,
    ADD CONSTRAINT update_items_state_check CHECK (state IN ('paused','completed')),
    DROP CONSTRAINT update_items_shipment_id_key;
CREATE UNIQUE INDEX update_items_one_pending ON logistics.update_items (shipment_id) WHERE state='paused';
CREATE INDEX update_items_by_shipment ON logistics.update_items (shipment_id);
COMMIT;
