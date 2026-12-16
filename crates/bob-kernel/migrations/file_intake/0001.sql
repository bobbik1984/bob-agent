-- Private SQLite file only. Never included in Store::open or a peer migration.
CREATE TABLE intake_schema (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    owner_id TEXT NOT NULL,
    checksum TEXT NOT NULL
) STRICT;

-- A source occurrence has its own retry identity, independent of its digest.
-- This is pending metadata, not proof of custody, upload or delivery.
CREATE TABLE intake_items (
    id TEXT PRIMARY KEY CHECK (length(trim(id)) > 0),
    batch_id TEXT NOT NULL CHECK (length(trim(batch_id)) > 0),
    source_ref TEXT NOT NULL CHECK (length(trim(source_ref)) > 0),
    file_name TEXT NOT NULL CHECK (length(trim(file_name)) > 0),
    content_sha256 TEXT NOT NULL CHECK (
        length(content_sha256) = 64 AND content_sha256 NOT GLOB '*[^a-f0-9]*'
    ),
    byte_len INTEGER NOT NULL CHECK (byte_len >= 0),
    received_at INTEGER NOT NULL CHECK (received_at >= 0),
    project_state TEXT NOT NULL CHECK (project_state IN ('unassigned','conflict','manual')),
    project_id TEXT,
    CHECK (
        (project_state = 'manual' AND project_id IS NOT NULL AND length(trim(project_id)) > 0)
        OR (project_state <> 'manual' AND project_id IS NULL)
    )
) STRICT;
CREATE INDEX intake_batch ON intake_items(batch_id, received_at, id);
