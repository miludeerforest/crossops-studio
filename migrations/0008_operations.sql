BEGIN;
DO $$ BEGIN
 IF current_database()<>'crossops_db' THEN RAISE EXCEPTION 'Expected crossops_db'; END IF;
END $$;
CREATE TABLE logistics.model_settings (
 id boolean PRIMARY KEY CHECK(id), model_url text NOT NULL, model_name text NOT NULL, api_key text NOT NULL
);
GRANT SELECT,INSERT,UPDATE(model_url,model_name,api_key) ON logistics.model_settings TO crossops_test_app;
GRANT UPDATE(payload) ON logistics.insights TO crossops_test_app;
-- Reversible removal from active views, without deleting any original shipment or its history.
CREATE TABLE logistics.hidden_shipments (
 shipment_id bigint PRIMARY KEY REFERENCES logistics.shipments(id),
 hidden_by bigint NOT NULL REFERENCES core.users(id), hidden_at timestamptz NOT NULL DEFAULT now()
);
GRANT SELECT,INSERT(shipment_id,hidden_by),DELETE ON logistics.hidden_shipments TO crossops_test_app;
COMMIT;
