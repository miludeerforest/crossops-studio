BEGIN;
DO $$ BEGIN
    IF current_database() <> 'crossops_db' THEN
        RAISE EXCEPTION 'Expected database crossops_db';
    END IF;
END $$;
GRANT USAGE ON SCHEMA logistics TO crossops_test_app;
GRANT SELECT ON logistics.shipments TO crossops_test_app;
GRANT USAGE ON SEQUENCE logistics.shipment_id_seq TO crossops_test_app;
GRANT INSERT (carrier_code, carrier_name, waybill, inbound_number, product_name, product_sku,
              route_time, route_info, status, updated_at, route_history)
    ON logistics.shipments TO crossops_test_app;
GRANT INSERT (owner_id, domain, title, status) ON core.unified_jobs TO crossops_test_app;
GRANT SELECT, INSERT (job_id, shipment_id) ON logistics.update_items TO crossops_test_app;
GRANT INSERT (username, password_hash, source), UPDATE (enabled, logistics_read)
    ON core.users TO crossops_test_app;
GRANT SELECT, INSERT (code, sealed), UPDATE (sealed, changed_at, revision)
    ON logistics.carrier_accounts TO crossops_test_app;
GRANT UPDATE (check_result) ON logistics.update_items TO crossops_test_app;
GRANT UPDATE (login_guard) ON logistics.carrier_accounts TO crossops_test_app;
COMMIT;
