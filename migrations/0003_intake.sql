BEGIN;
DO $$ BEGIN
    IF current_database() <> 'crossops_db' THEN
        RAISE EXCEPTION 'Expected database crossops_db';
    END IF;
END $$;
LOCK TABLE logistics.shipments IN ACCESS EXCLUSIVE MODE;
CREATE SEQUENCE logistics.shipment_id_seq OWNED BY logistics.shipments.id;
SELECT setval('logistics.shipment_id_seq', coalesce(max(id), 0) + 1, false)
FROM logistics.shipments;
ALTER TABLE logistics.shipments ALTER COLUMN id SET DEFAULT nextval('logistics.shipment_id_seq');
CREATE UNIQUE INDEX shipments_canonical ON logistics.shipments (upper(btrim(waybill)));

-- Only explicitly selected shipments get items. No worker or transition to runnable yet.
CREATE TABLE logistics.update_items (
    job_id bigint NOT NULL REFERENCES core.unified_jobs,
    shipment_id bigint NOT NULL REFERENCES logistics.shipments,
    state text NOT NULL DEFAULT 'paused' CHECK (state = 'paused'),
    PRIMARY KEY (job_id, shipment_id),
    UNIQUE (shipment_id)
);
COMMIT;
