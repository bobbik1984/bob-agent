-- Incremental migration 0003: pre-copy crash-safe action journal,
-- immutable intake_items protection, and project-isolated attribution rules
-- (zero permission/zone fields).

CREATE TRIGGER immutable_intake_items_update
BEFORE UPDATE ON intake_items
BEGIN
    SELECT RAISE(ABORT, 'INTAKE_ITEM_IMMUTABLE');
END;

CREATE TRIGGER immutable_intake_items_delete
BEFORE DELETE ON intake_items
BEGIN
    SELECT RAISE(ABORT, 'INTAKE_ITEM_IMMUTABLE');
END;

CREATE TABLE action_journal (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    batch_id TEXT NOT NULL CHECK (
        instr(batch_id, char(0)) = 0
        AND length(trim(batch_id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    intake_item_id TEXT REFERENCES intake_items(id),
    intent TEXT NOT NULL CHECK (
        intent IN ('copy_archive', 'fast_move_archive', 'undo_copy_archive', 'undo_move_archive')
    ),
    stage TEXT NOT NULL CHECK (
        stage IN (
            'planned',
            'staging',
            'verifying',
            'committing',
            'committed',
            'cancelled',
            'failed',
            'conflict_paused'
        )
    ),
    source_ref TEXT NOT NULL CHECK (
        instr(source_ref, char(0)) = 0
        AND length(trim(source_ref, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    source_identity TEXT CHECK (
        source_identity IS NULL OR (
            instr(source_identity, char(0)) = 0
            AND length(trim(source_identity, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    expected_byte_len INTEGER CHECK (
        expected_byte_len IS NULL OR expected_byte_len >= 0
    ),
    staging_uri TEXT CHECK (
        staging_uri IS NULL OR (
            instr(staging_uri, char(0)) = 0
            AND length(trim(staging_uri, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    target_uri TEXT NOT NULL CHECK (
        instr(target_uri, char(0)) = 0
        AND length(trim(target_uri, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    no_overwrite INTEGER NOT NULL DEFAULT 1 CHECK (no_overwrite = 1),
    final_sha256 TEXT CHECK (
        final_sha256 IS NULL OR (
            length(hex(final_sha256)) = 128
            AND length(final_sha256) = 64
            AND final_sha256 NOT GLOB '*[^a-f0-9]*'
        )
    ),
    bytes_copied INTEGER NOT NULL DEFAULT 0 CHECK (
        bytes_copied >= 0
        AND (expected_byte_len IS NULL OR bytes_copied <= expected_byte_len)
    ),
    resource_id TEXT REFERENCES resources(id),
    version_id TEXT REFERENCES resource_versions(id),
    replica_id TEXT REFERENCES version_replicas(id),
    compensates_action_id TEXT REFERENCES action_journal(id),
    failure_code TEXT CHECK (
        failure_code IS NULL OR (
            instr(failure_code, char(0)) = 0
            AND length(trim(failure_code, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0),
    CHECK (stage <> 'committed' OR final_sha256 IS NOT NULL),
    CHECK (stage <> 'committing' OR final_sha256 IS NOT NULL),
    CHECK (
        intent NOT IN ('undo_copy_archive', 'undo_move_archive')
        OR compensates_action_id IS NOT NULL
    )
) STRICT;
CREATE INDEX idx_action_journal_stage ON action_journal(stage, updated_at, id);
CREATE INDEX idx_action_journal_batch ON action_journal(batch_id, created_at, id);

CREATE TABLE triage_rules (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    scope TEXT NOT NULL CHECK (scope IN ('user', 'project')),
    keyword TEXT NOT NULL CHECK (
        instr(keyword, char(0)) = 0
        AND length(trim(keyword, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    project_id TEXT NOT NULL CHECK (
        instr(project_id, char(0)) = 0
        AND length(trim(project_id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    category TEXT NOT NULL CHECK (
        instr(category, char(0)) = 0
        AND length(trim(category, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    suggested_subpath TEXT CHECK (
        suggested_subpath IS NULL OR (
            instr(suggested_subpath, char(0)) = 0
            AND length(trim(suggested_subpath, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    hit_count INTEGER NOT NULL DEFAULT 0 CHECK (hit_count >= 0),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
) STRICT;
CREATE UNIQUE INDEX idx_triage_rules_user_kw ON triage_rules(keyword) WHERE scope = 'user';
CREATE UNIQUE INDEX idx_triage_rules_project_kw ON triage_rules(project_id, keyword) WHERE scope = 'project';
