-- Run from deploy/snapshot-workbenches.py, in the same transaction as COPY.
DO $$ BEGIN
  IF current_database() <> 'crossops_db' THEN RAISE EXCEPTION 'Wrong destination'; END IF;
END $$;
CREATE SCHEMA studio;
SET LOCAL search_path=studio,pg_catalog;
\ir ../modules/creative/crates/abp-api/migrations/0001_baseline.sql
ALTER TABLE studio.users ADD COLUMN core_id bigint UNIQUE REFERENCES core.users(id);
ALTER TABLE studio.users ADD CONSTRAINT no_login CHECK (hashed_password='!');
CREATE INDEX studio_image_url ON studio.saved_images(url);
CREATE INDEX studio_result_url ON studio.video_queue(result_url);
CREATE INDEX studio_preview_url ON studio.video_queue(preview_url);
-- Historical logistics fields are side tables: never modify the existing shipment snapshot.
CREATE TABLE logistics.details (
    id bigint PRIMARY KEY REFERENCES logistics.shipments(id) ON DELETE CASCADE,
    waybill text NOT NULL, box_count text, quantity_per_box text, order_time text,
    measurements text, product_image_url text, last_error text
);
CREATE TABLE logistics.insights (id boolean PRIMARY KEY DEFAULT true CHECK(id), payload jsonb NOT NULL);
CREATE TABLE logistics.job_archive (id text PRIMARY KEY, status text, created_at text, finished_at text);
CREATE TABLE logistics.item_archive (job_id text NOT NULL REFERENCES logistics.job_archive(id), shipment_id bigint NOT NULL, status text NOT NULL, PRIMARY KEY(job_id,shipment_id));
CREATE TABLE logistics.preferences (id boolean PRIMARY KEY DEFAULT true CHECK(id), daily_update_time text NOT NULL);
GRANT USAGE ON SCHEMA studio TO crossops_test_app;
GRANT SELECT ON ALL TABLES IN SCHEMA studio TO crossops_test_app;
GRANT INSERT(core_id,username,role,hashed_password,default_share),UPDATE(role,nickname,avatar,default_share,level,experience,exp_updated_at,hashed_password) ON studio.users TO crossops_test_app;
GRANT INSERT,UPDATE ON studio.system_config,studio.task_runs TO crossops_test_app;
GRANT INSERT,DELETE,UPDATE ON studio.saved_images,studio.video_queue,studio.keyword_histories,studio.user_activities TO crossops_test_app;
GRANT INSERT ON studio.experience_logs,studio.image_logs TO crossops_test_app;
GRANT USAGE ON ALL SEQUENCES IN SCHEMA studio TO crossops_test_app;
GRANT SELECT ON logistics.details,logistics.insights,logistics.job_archive,logistics.item_archive,logistics.preferences TO crossops_test_app;
GRANT UPDATE(daily_update_time) ON logistics.preferences TO crossops_test_app;
