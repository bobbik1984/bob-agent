-- Incremental migration 0005: standing delegation watches, scan run ledger,
-- and per-watch file observations (strictly local inside file-intake.sqlite3).

CREATE TABLE standing_watches (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    root_path TEXT NOT NULL UNIQUE CHECK (
        instr(root_path, char(0)) = 0
        AND length(trim(root_path, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    project_id TEXT CHECK (
        project_id IS NULL OR (
            instr(project_id, char(0)) = 0
            AND length(trim(project_id, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    purpose TEXT NOT NULL CHECK (
        instr(purpose, char(0)) = 0
        AND length(trim(purpose, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    state TEXT NOT NULL CHECK (state IN ('active', 'paused', 'revoked')),
    allow_cloud_llm INTEGER NOT NULL DEFAULT 0 CHECK (allow_cloud_llm IN (0, 1)),
    max_depth INTEGER NOT NULL DEFAULT 4 CHECK (max_depth >= 0),
    max_files_per_scan INTEGER NOT NULL DEFAULT 500 CHECK (max_files_per_scan >= 1),
    expires_at INTEGER CHECK (expires_at IS NULL OR expires_at >= 0),
    last_scan_at INTEGER CHECK (last_scan_at IS NULL OR last_scan_at >= 0),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
) STRICT;
CREATE INDEX idx_standing_watches_state ON standing_watches(state, updated_at, id);

CREATE TABLE watch_scan_runs (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    watch_id TEXT NOT NULL REFERENCES standing_watches(id),
    started_at INTEGER NOT NULL CHECK (started_at >= 0),
    finished_at INTEGER NOT NULL CHECK (finished_at >= started_at),
    day_key TEXT NOT NULL CHECK (
        instr(day_key, char(0)) = 0
        AND length(trim(day_key, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    status TEXT NOT NULL CHECK (
        status IN (
            'succeeded',
            'partial',
            'failed',
            'skipped_paused',
            'skipped_revoked',
            'skipped_expired'
        )
    ),
    seen_count INTEGER NOT NULL CHECK (seen_count >= 0),
    new_count INTEGER NOT NULL CHECK (new_count >= 0),
    updated_count INTEGER NOT NULL CHECK (updated_count >= 0),
    skipped_count INTEGER NOT NULL CHECK (skipped_count >= 0),
    error_reason TEXT CHECK (
        error_reason IS NULL OR (
            instr(error_reason, char(0)) = 0
            AND length(trim(error_reason, char(9, 10, 11, 12, 13, 32))) > 0
        )
    )
) STRICT;
CREATE INDEX idx_watch_scan_runs_watch_day ON watch_scan_runs(watch_id, day_key, started_at, id);

CREATE TABLE watch_observations (
    watch_id TEXT NOT NULL REFERENCES standing_watches(id),
    rel_path TEXT NOT NULL CHECK (
        instr(rel_path, char(0)) = 0
        AND length(trim(rel_path, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    content_sha256 TEXT NOT NULL CHECK (
        length(hex(content_sha256)) = 128
        AND length(content_sha256) = 64
        AND content_sha256 NOT GLOB '*[^a-f0-9]*'
    ),
    byte_len INTEGER NOT NULL CHECK (byte_len >= 0),
    mtime_ms INTEGER NOT NULL CHECK (mtime_ms >= 0),
    resource_id TEXT NOT NULL REFERENCES resources(id),
    version_id TEXT NOT NULL REFERENCES resource_versions(id),
    first_seen_at INTEGER NOT NULL CHECK (first_seen_at >= 0),
    last_seen_at INTEGER NOT NULL CHECK (last_seen_at >= 0),
    PRIMARY KEY(watch_id, rel_path)
) STRICT;
CREATE INDEX idx_watch_observations_watch_last_seen ON watch_observations(watch_id, last_seen_at, rel_path);

CREATE TABLE watch_run_observations (
    run_id TEXT NOT NULL REFERENCES watch_scan_runs(id),
    rel_path TEXT NOT NULL CHECK (
        instr(rel_path, char(0)) = 0
        AND length(trim(rel_path, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    resource_id TEXT NOT NULL REFERENCES resources(id),
    version_id TEXT NOT NULL REFERENCES resource_versions(id),
    content_sha256 TEXT NOT NULL CHECK (
        length(hex(content_sha256)) = 128
        AND length(content_sha256) = 64
        AND content_sha256 NOT GLOB '*[^a-f0-9]*'
    ),
    action TEXT NOT NULL CHECK (action IN ('new', 'updated', 'verified_unchanged')),
    PRIMARY KEY(run_id, rel_path)
) STRICT;
CREATE INDEX idx_watch_run_observations_run ON watch_run_observations(run_id, rel_path);
