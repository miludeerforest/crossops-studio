BEGIN;
DO $$ BEGIN
    IF current_database() <> 'crossops_db' THEN
        RAISE EXCEPTION 'Expected database crossops_db';
    END IF;
END $$;
-- No session tokens, upstream body or password in the checkpoint.
ALTER TABLE logistics.carrier_accounts ADD COLUMN login_guard jsonb NOT NULL DEFAULT '{}'
    CHECK (jsonb_typeof(login_guard) = 'object'
       AND coalesce((login_guard->>'credential_errors')::integer,0) BETWEEN 0 AND 2);
COMMIT;
