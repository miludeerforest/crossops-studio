-- Apply explicitly to the new database only. Never run from API startup.
BEGIN;
DO $$ BEGIN
    IF current_database() <> 'crossops_db' THEN
        RAISE EXCEPTION 'Expected database crossops_db';
    END IF;
END $$;
CREATE SCHEMA IF NOT EXISTS core;
CREATE TABLE IF NOT EXISTS core.users (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username text NOT NULL UNIQUE CHECK (username <> '' AND username = btrim(username)),
    password_hash text NOT NULL,
    role text NOT NULL DEFAULT 'user' CHECK (role IN ('user', 'admin')),
    enabled boolean NOT NULL DEFAULT true,
    source text NOT NULL CHECK (source IN ('abp', 'sop', 'local')),
    source_id bigint,
    CHECK ((source = 'local') = (source_id IS NULL)),
    UNIQUE (source, source_id),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE IF NOT EXISTS core.sessions (
    token_digest bytea PRIMARY KEY CHECK (octet_length(token_digest) = 32),
    user_id bigint NOT NULL REFERENCES core.users ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_owner ON core.sessions (user_id);
CREATE INDEX IF NOT EXISTS sessions_expiry ON core.sessions (expires_at);
CREATE TABLE IF NOT EXISTS core.unified_jobs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    owner_id bigint NOT NULL REFERENCES core.users,
    domain text NOT NULL CHECK (domain IN ('commerce', 'logistics', 'studio')),
    title text NOT NULL,
    status text NOT NULL CHECK (status IN ('queued', 'running', 'completed', 'failed')),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS jobs_recent ON core.unified_jobs (owner_id, updated_at DESC, id DESC);
COMMIT;
