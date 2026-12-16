-- Incremental migration 0004: dedicated private search index table and
-- durable pre-mutation execution intents for ownership-verified recovery & undo.

CREATE TABLE file_search_docs (
    resource_id TEXT PRIMARY KEY REFERENCES resources(id),
    project_id TEXT CHECK (
        project_id IS NULL OR (
            instr(project_id, char(0)) = 0
            AND length(trim(project_id, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    project_aliases TEXT NOT NULL DEFAULT '' CHECK (instr(project_aliases, char(0)) = 0),
    canonical_name TEXT NOT NULL CHECK (
        instr(canonical_name, char(0)) = 0
        AND length(trim(canonical_name, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    category TEXT NOT NULL CHECK (
        instr(category, char(0)) = 0
        AND length(trim(category, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    version_labels TEXT NOT NULL DEFAULT '' CHECK (instr(version_labels, char(0)) = 0),
    source_names TEXT NOT NULL DEFAULT '' CHECK (instr(source_names, char(0)) = 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
) STRICT;
CREATE INDEX idx_file_search_project ON file_search_docs(project_id, updated_at, resource_id);

CREATE TABLE action_execution_intents (
    action_id TEXT PRIMARY KEY REFERENCES action_journal(id),
    approved_staging_root TEXT CHECK (
        approved_staging_root IS NULL OR (
            instr(approved_staging_root, char(0)) = 0
            AND length(trim(approved_staging_root, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    staging_file_name TEXT CHECK (
        staging_file_name IS NULL OR (
            instr(staging_file_name, char(0)) = 0
            AND length(trim(staging_file_name, char(9, 10, 11, 12, 13, 32))) > 0
            AND instr(staging_file_name, '/') = 0
            AND instr(staging_file_name, '\') = 0
        )
    ),
    staging_identity TEXT CHECK (
        staging_identity IS NULL OR (
            instr(staging_identity, char(0)) = 0
            AND length(trim(staging_identity, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    source_mtime_token INTEGER,
    target_identity TEXT CHECK (
        target_identity IS NULL OR (
            instr(target_identity, char(0)) = 0
            AND length(trim(target_identity, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    intended_resource_id TEXT,
    intended_version_id TEXT,
    intended_replica_id TEXT,
    intended_decision_id TEXT,
    intended_project_id TEXT,
    intended_canonical_name TEXT,
    intended_category TEXT,
    intended_sensitivity TEXT CHECK (
        intended_sensitivity IS NULL
        OR intended_sensitivity IN ('unclassified', 'local_restricted', 'local_standard', 'confirmed_table')
    ),
    intended_parent_version_id TEXT,
    intended_version_label TEXT,
    intended_artifact_version_ref TEXT,
    undo_target_replica_id TEXT REFERENCES version_replicas(id),
    undo_target_version_id TEXT REFERENCES resource_versions(id),
    undo_target_resource_id TEXT REFERENCES resources(id),
    undo_decision_id TEXT,
    undo_return_decision_id TEXT
) STRICT;
