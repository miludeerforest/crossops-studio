"""Explicit one-time import. No passwords, carrier credentials, API keys or live work items."""
import sys
from pathlib import Path
from runpy import run_path

root = Path(__file__).resolve().parents[1]
psql = run_path(str(root / 'deploy/snapshot-shipments.py'))['psql']


def copy(table, fields, source=None, where='', expression=None):
    schema, name = table.split('.')
    database = 'banana_db' if schema == 'studio' else 'logistics_sop'
    rows = psql(database, f"""BEGIN READ ONLY; SET LOCAL statement_timeout='40s';
        COPY (SELECT {expression or fields} FROM public.{source or name} {where}) TO STDOUT;
        ROLLBACK;
    """.encode())
    count = rows.count(b'\n')
    if rows and not rows.endswith(b'\n'):
        raise SystemExit('Incomplete snapshot')
    if table in ('logistics.insights', 'logistics.preferences') and count != 1:
        raise SystemExit('Expected singleton: ' + table)
    print(table, count, flush=True)
    output.extend(f'COPY {table} ({fields}) FROM STDIN;\n'.encode())
    output.extend(rows)
    output.extend(b'\\.\n')
    output.extend(f"DO $$ BEGIN IF (SELECT count(*) FROM {table}) <> {count} THEN RAISE EXCEPTION 'Incomplete copy'; END IF; END $$;\n".encode())


if sys.argv[1:] not in (['--check'], ['--apply']):
    raise SystemExit('Use --check for transactional rehearsal, --apply to commit')
schema = (root / 'migrations/0007_workbenches.sql').read_text()
baseline = (root / 'modules/creative/crates/abp-api/migrations/0001_baseline.sql').read_text()
schema = schema.replace(r'\ir ../modules/creative/crates/abp-api/migrations/0001_baseline.sql', baseline)
output = bytearray(("BEGIN; SET LOCAL lock_timeout='3s';\n" + schema).encode())
copy('studio.users', 'id,username,nickname,avatar,default_share,experience,level,exp_updated_at,created_at,hashed_password',
     expression="id,username,nickname,avatar,default_share,coalesce(experience,0),coalesce(level,1),exp_updated_at,created_at,'!'")
copy('studio.saved_images', 'id,user_id,filename,file_path,url,prompt,created_at,width,height,category,is_shared')
copy('studio.video_queue', 'id,filename,file_path,prompt,status,result_url,error_msg,created_at,user_id,category,preview_url,is_merged,is_shared,retry_count,last_retry_at,review_score,review_result,review_status,reviewed_at',where="WHERE status IN ('archived','done','failed')")
copy('studio.experience_logs', 'id,user_id,video_id,score,exp_change,exp_before,exp_after,level_before,level_after,created_at')
copy('studio.image_logs', 'id,user_id,count,created_at')
copy('studio.keyword_histories', 'id,user_id,record,created_at')
copy('studio.user_activities', 'id,user_id,action,details,created_at')
copy('studio.system_config','key,value',where="WHERE key IN ('site_title','site_subtitle','cache_retention_days','max_concurrent_image','max_concurrent_story','max_concurrent_video','max_concurrent_per_user','model_name','analysis_model_name','video_model_name','gemini_flash_model_name','gemini_tts_model_name','voice_clone_analysis_model','voice_clone_tts_model','review_model_name','content_review_model')")
copy('logistics.details','id,waybill,box_count,quantity_per_box,order_time,measurements,product_image_url,last_error','shipments')
copy('logistics.insights','payload','dashboard_snapshots')
copy('logistics.job_archive','id,status,created_at,finished_at','tracking_jobs')
copy('logistics.item_archive','job_id,shipment_id,status','tracking_job_items')
copy('logistics.preferences','daily_update_time','settings')
for name in ('users','saved_images','experience_logs','image_logs','keyword_histories','user_activities'):
    output.extend(f"SELECT setval(pg_get_serial_sequence('studio.{name}','id'),coalesce(max(id),1),count(*)>0) FROM studio.{name};\n".encode())
output.extend(b"""
UPDATE studio.users a SET core_id=u.id,role=u.role FROM core.users u
 WHERE u.source='abp' AND u.source_id=a.id AND u.username=a.username;
DO $$ BEGIN
  IF NOT EXISTS(SELECT FROM studio.users WHERE core_id IS NOT NULL AND role='admin')
    OR EXISTS(SELECT FROM logistics.details d JOIN logistics.shipments s USING(id) WHERE d.waybill<>s.waybill)
    OR EXISTS(SELECT FROM studio.saved_images WHERE file_path NOT LIKE '/app/uploads/gallery/%' OR file_path LIKE '%..%')
    OR EXISTS(SELECT FROM studio.video_queue WHERE file_path NOT LIKE '/app/uploads/%' OR file_path LIKE '%..%')
  THEN RAISE EXCEPTION 'Source mismatch'; END IF;
END $$;
""")
output.extend(b'COMMIT;\n' if sys.argv[1]=='--apply' else b'ROLLBACK;\n')
psql('crossops_db',bytes(output))
print('Committed' if sys.argv[1]=='--apply' else 'Rolled back')
