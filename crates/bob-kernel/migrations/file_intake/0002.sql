-- Incremental migration 0002: migration ledger, logical resources,
-- immutable resource versions, multi-location replicas, and append-only
-- intake decisions (preserving original intake_items untouched).

CREATE TABLE intake_migrations (
    version INTEGER PRIMARY KEY CHECK (version >= 1),
    checksum TEXT NOT NULL CHECK (
        length(hex(checksum)) = 128
        AND length(checksum) = 64
        AND checksum NOT GLOB '*[^a-f0-9]*'
    ),
    applied_at INTEGER NOT NULL CHECK (applied_at >= 0)
) STRICT;

CREATE TABLE resources (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    owner_instance TEXT NOT NULL CHECK (
        instr(owner_instance, char(0)) = 0
        AND length(trim(owner_instance, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    revision INTEGER NOT NULL DEFAULT 1 CHECK (revision >= 1),
    project_id TEXT CHECK (
        project_id IS NULL OR (
            instr(project_id, char(0)) = 0
            AND length(trim(project_id, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    canonical_name TEXT NOT NULL CHECK (
        instr(canonical_name, char(0)) = 0
        AND length(trim(canonical_name, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    category TEXT NOT NULL CHECK (
        instr(category, char(0)) = 0
        AND length(trim(category, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    sensitivity TEXT NOT NULL CHECK (
        sensitivity IN ('unclassified', 'local_restricted', 'local_standard', 'confirmed_table')
    ),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0)
) STRICT;
CREATE INDEX idx_resources_project ON resources(project_id, category, id);

CREATE TABLE resource_versions (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    resource_id TEXT NOT NULL REFERENCES resources(id),
    parent_version_id TEXT,
    version_label TEXT CHECK (
        version_label IS NULL OR (
            instr(version_label, char(0)) = 0
            AND length(trim(version_label, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    content_sha256 TEXT NOT NULL CHECK (
        length(hex(content_sha256)) = 128
        AND length(content_sha256) = 64
        AND content_sha256 NOT GLOB '*[^a-f0-9]*'
    ),
    byte_len INTEGER NOT NULL CHECK (byte_len >= 0),
    artifact_version_ref TEXT CHECK (
        artifact_version_ref IS NULL OR (
            instr(artifact_version_ref, char(0)) = 0
            AND length(trim(artifact_version_ref, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    UNIQUE(resource_id, id),
    FOREIGN KEY(resource_id, parent_version_id) REFERENCES resource_versions(resource_id, id)
) STRICT;
CREATE INDEX idx_resource_versions_resource ON resource_versions(resource_id, created_at, id);
CREATE INDEX idx_resource_versions_sha ON resource_versions(content_sha256);

CREATE TRIGGER immutable_resource_version_update
BEFORE UPDATE ON resource_versions
BEGIN
    SELECT RAISE(ABORT, 'RESOURCE_VERSION_IMMUTABLE');
END;

CREATE TRIGGER immutable_resource_version_delete
BEFORE DELETE ON resource_versions
BEGIN
    SELECT RAISE(ABORT, 'RESOURCE_VERSION_IMMUTABLE');
END;

CREATE TABLE version_replicas (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    version_id TEXT NOT NULL REFERENCES resource_versions(id),
    adapter TEXT NOT NULL CHECK (adapter IN ('local_fs', 'managed_unsorted')),
    location_uri TEXT NOT NULL CHECK (
        instr(location_uri, char(0)) = 0
        AND length(trim(location_uri, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    replica_kind TEXT NOT NULL CHECK (
        replica_kind IN ('exact', 'derived_preview', 'derived_sanitized')
    ),
    derived_from_replica_id TEXT REFERENCES version_replicas(id),
    availability TEXT NOT NULL CHECK (
        availability IN ('available', 'pending', 'missing', 'revoked', 'conflict')
    ),
    verified_sha256 TEXT CHECK (
        verified_sha256 IS NULL OR (
            length(hex(verified_sha256)) = 128
            AND length(verified_sha256) = 64
            AND verified_sha256 NOT GLOB '*[^a-f0-9]*'
        )
    ),
    verify_method TEXT CHECK (
        verify_method IS NULL OR verify_method IN ('stream_sha256', 'rehash_full', 'stat_and_hash')
    ),
    verified_at INTEGER CHECK (verified_at IS NULL OR verified_at >= 0),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    updated_at INTEGER NOT NULL CHECK (updated_at >= 0),
    CHECK (
        (replica_kind = 'exact' AND derived_from_replica_id IS NULL)
        OR (replica_kind <> 'exact' AND derived_from_replica_id IS NOT NULL)
    ),
    CHECK (
        availability <> 'available'
        OR (verified_sha256 IS NOT NULL AND verify_method IS NOT NULL AND verified_at IS NOT NULL)
    )
) STRICT;
CREATE INDEX idx_version_replicas_version ON version_replicas(version_id, availability, id);

CREATE TABLE intake_decisions (
    id TEXT PRIMARY KEY CHECK (
        instr(id, char(0)) = 0
        AND length(trim(id, char(9, 10, 11, 12, 13, 32))) > 0
    ),
    intake_item_id TEXT NOT NULL REFERENCES intake_items(id),
    seq INTEGER NOT NULL CHECK (seq >= 1),
    decision_kind TEXT NOT NULL CHECK (
        decision_kind IN ('assign_project', 'bind_version', 'filed', 'returned_pending', 'undone')
    ),
    project_id TEXT CHECK (
        project_id IS NULL OR (
            instr(project_id, char(0)) = 0
            AND length(trim(project_id, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    resource_id TEXT REFERENCES resources(id),
    version_id TEXT REFERENCES resource_versions(id),
    replica_id TEXT REFERENCES version_replicas(id),
    journal_id TEXT CHECK (
        journal_id IS NULL OR (
            instr(journal_id, char(0)) = 0
            AND length(trim(journal_id, char(9, 10, 11, 12, 13, 32))) > 0
        )
    ),
    decided_at INTEGER NOT NULL CHECK (decided_at >= 0),
    UNIQUE(intake_item_id, seq),
    CHECK (decision_kind <> 'assign_project' OR project_id IS NOT NULL),
    CHECK (
        decision_kind NOT IN ('bind_version', 'filed')
        OR (resource_id IS NOT NULL AND version_id IS NOT NULL)
    )
) STRICT;
CREATE INDEX idx_intake_decisions_item ON intake_decisions(intake_item_id, seq);

CREATE TRIGGER immutable_intake_decision_update
BEFORE UPDATE ON intake_decisions
BEGIN
    SELECT RAISE(ABORT, 'INTAKE_DECISION_IMMUTABLE');
END;

CREATE TRIGGER immutable_intake_decision_delete
BEFORE DELETE ON intake_decisions
BEGIN
    SELECT RAISE(ABORT, 'INTAKE_DECISION_IMMUTABLE');
END;
