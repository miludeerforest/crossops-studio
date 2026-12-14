"""One-time SOP shipment snapshot. No credentials or intermediate files."""
import os
import subprocess
import sys

COLUMNS = ("id,carrier_code,carrier_name,waybill,inbound_number,product_name,"
           "product_sku,route_time,route_info,status,updated_at,route_history")


def psql(database, script):
    # The PostgreSQL container name is deployment specific, so it is never in source.
    container = os.environ.get("CROSSOPS_PG_CONTAINER", "postgresql")
    command = ["docker", "exec", "-i", container, "sh", "-ec",
               'exec psql -X -qAt -v ON_ERROR_STOP=1 -U "${POSTGRES_USER:-postgres}" -d "$1"',
               "_", database]
    result = subprocess.run(command, input=script, capture_output=True, timeout=60)
    if result.returncode:
        # COPY diagnostics may contain actual shipment data.
        raise SystemExit(f"Snapshot stopped: psql failed for {database}")
    return result.stdout


def main():
    if sys.argv[1:] != ["--apply"]:
        raise SystemExit("usage: python3 deploy/snapshot-shipments.py --apply")
    source = psql("logistics_sop", f"""BEGIN READ ONLY;
        SET LOCAL statement_timeout='25s';
        COPY (SELECT {COLUMNS} FROM public.shipments ORDER BY id) TO STDOUT;
        ROLLBACK;
    """.encode())
    count = source.count(b"\n")
    if not count or not source.endswith(b"\n"):
        raise SystemExit("Refusing empty or incomplete snapshot")
    # Text COPY escapes tabs, backslashes and newlines. Fail closed on a nonempty target.
    start = f"""BEGIN;
        SET LOCAL lock_timeout='3s';
        LOCK TABLE logistics.shipments IN EXCLUSIVE MODE;
        DO $$ BEGIN
            IF current_database() <> 'crossops_db' OR EXISTS (SELECT FROM logistics.shipments) THEN
                RAISE EXCEPTION 'Expected empty crossops_db logistics table';
            END IF;
        END $$;
        COPY logistics.shipments ({COLUMNS}) FROM STDIN;
"""
    end = f"""\\.
        DO $$ BEGIN
            IF (SELECT count(*) FROM logistics.shipments) <> {count} THEN
                RAISE EXCEPTION 'Snapshot count mismatch';
            END IF;
        END $$;
        COMMIT;
"""
    psql("crossops_db", start.encode() + source + end.encode())
    print(f"Imported {count} shipments")


if __name__ == "__main__":
    main()
