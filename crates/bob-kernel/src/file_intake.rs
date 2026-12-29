//! Opt-in, local-only receipt metadata, incremental resource/version/replica
//! catalog, and pre-copy crash-safe action journal. No general Store
//! connection, model, network, file reader, or serialization boundary.

mod fs_ops;
mod migrations;
mod search_and_undo;
pub mod standing_watch;
mod types;

use crate::app::LocalApp;
use crate::outbox::{reject_link, Error as OutboxError};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use std::path::Path;

pub use fs_ops::{
    atomic_rename_no_replace, available_space_bytes, canonical_local_uri, hash_file_streaming,
    inspect_source_file, local_path_from_uri, validate_local_managed_dir, ArchiveOutcome,
    CopyArchiveRequest, DiskUsageReport, FastMoveArchiveRequest, FileSnapshot, TransferProgress,
};
pub use search_and_undo::{
    extract_version_label, LocalClassifyInput, LocalClassifyResult, ReconcileReport,
    ResourceSearchHit, ResourceSearchQuery, ResourceSearchResponse, UndoArchiveOutcome,
    UndoArchiveRequest, UndoableArchiveSummary,
};
pub use standing_watch::{
    validate_watch_root_path, MissingDayGap, NewStandingWatch, StandingWatch, WatchCoverageReport,
    WatchObservedItem, WatchScanStatus, WatchScanSummary, WatchState, DEFAULT_MAX_DEPTH,
    DEFAULT_MAX_FILES_PER_SCAN, WATCH_ACTION_NEW, WATCH_ACTION_UPDATED,
    WATCH_ACTION_VERIFIED_UNCHANGED,
};
pub use types::{
    ActionIntent, ActionJournalEntry, ActionProgressUpdate, ActionStage, DecisionKind,
    FastMoveIneligibleReason, IntakeDecision, IntakeError, IntakeItem, NewActionPlan,
    NewIntakeDecision, NewResource, NewResourceVersion, NewTriageRule, NewVersionReplica,
    ProjectChoice, Receipt, ReplicaAdapter, ReplicaAvailability, ReplicaKind, ResourceRecord,
    ResourceVersion, RuleScope, SensitivityClass, TriageRule, VerifyMethod, VersionReplica,
};

use types::{require, valid_opt_sha256, valid_opt_str, valid_sha256, valid_str};

const DB_NAME: &str = "file-intake.sqlite3";

pub type Result<T> = std::result::Result<T, IntakeError>;

pub struct FileIntake {
    db: Connection,
    owner_id: String,
}

impl LocalApp {
    /// Only a trusted host may supply this private, non-synced directory.
    /// No user-selected source path, remote request or normal app startup may
    /// choose it. Opening the ordinary app never opens the private database.
    pub fn open_file_intake(&self, private_dir: &Path) -> Result<FileIntake> {
        if !private_dir.is_absolute()
            || !private_dir.is_dir()
            || private_dir
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(IntakeError::Storage);
        }
        for dir in private_dir.ancestors() {
            if dir.as_os_str().is_empty() {
                break;
            }
            // Only reject symlink / reparse directories, not directory link counts.
            let meta = dir.symlink_metadata().map_err(|_| IntakeError::Storage)?;
            if meta.is_symlink() {
                return Err(IntakeError::ReparseOrLinkDirectory);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(IntakeError::ReparseOrLinkDirectory);
                }
            }
        }
        let path = private_dir.join(DB_NAME);
        for suffix in ["", "-journal", "-wal", "-shm"] {
            reject_link(&private_dir.join(format!("{DB_NAME}{suffix}"))).map_err(
                |err| match err {
                    OutboxError::LinkedDatabase => IntakeError::ReparseOrLinkDirectory,
                    _ => IntakeError::Storage,
                },
            )?;
        }

        // Inspect existing DBs read-only first so incompatible/future DBs never trigger recovery writes.
        let existed = migrations::preflight_existing_readonly(&path, &self.origin)?;
        let flags = if existed {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
        };
        let mut db = Connection::open_with_flags(path, flags)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
             PRAGMA temp_store=MEMORY;
             PRAGMA synchronous=FULL;
             PRAGMA foreign_keys=ON;
             PRAGMA recursive_triggers=ON;
             PRAGMA busy_timeout=5000;",
        )?;
        migrations::initialize_or_migrate(&mut db, &self.origin)?;
        Ok(FileIntake {
            db,
            owner_id: self.origin.clone(),
        })
    }
}

fn ensure_exists(tx: &Transaction<'_>, table: &str, id: &str) -> Result<()> {
    let sql = match table {
        "intake_items" => "SELECT EXISTS(SELECT 1 FROM intake_items WHERE id=?1)",
        "resources" => "SELECT EXISTS(SELECT 1 FROM resources WHERE id=?1)",
        "resource_versions" => "SELECT EXISTS(SELECT 1 FROM resource_versions WHERE id=?1)",
        "version_replicas" => "SELECT EXISTS(SELECT 1 FROM version_replicas WHERE id=?1)",
        "action_journal" => "SELECT EXISTS(SELECT 1 FROM action_journal WHERE id=?1)",
        _ => return Err(IntakeError::Storage),
    };
    let found: bool = tx.query_row(sql, [id], |r| r.get(0))?;
    if found {
        Ok(())
    } else {
        Err(IntakeError::NotFound)
    }
}

fn ensure_version_belongs_to_resource(
    tx: &Transaction<'_>,
    version_id: &str,
    resource_id: &str,
) -> Result<()> {
    let matches: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM resource_versions WHERE id=?1 AND resource_id=?2)",
        params![version_id, resource_id],
        |r| r.get(0),
    )?;
    if matches {
        Ok(())
    } else {
        Err(IntakeError::Invalid)
    }
}

fn validate_lineage(
    tx: &Transaction<'_>,
    resource_id: Option<&str>,
    version_id: Option<&str>,
    replica_id: Option<&str>,
) -> Result<(
    Option<ResourceRecord>,
    Option<ResourceVersion>,
    Option<VersionReplica>,
)> {
    let replica = match replica_id {
        Some(rep_id) => Some(FileIntake::read_replica(tx, rep_id)?.ok_or(IntakeError::NotFound)?),
        None => None,
    };

    let eff_version_id = match (version_id, &replica) {
        (Some(vid), Some(rep)) => {
            if rep.version_id != vid {
                return Err(IntakeError::Invalid);
            }
            Some(vid)
        }
        (Some(vid), None) => Some(vid),
        (None, Some(rep)) => Some(rep.version_id.as_str()),
        (None, None) => None,
    };

    let version = match eff_version_id {
        Some(vid) => Some(FileIntake::read_version(tx, vid)?.ok_or(IntakeError::NotFound)?),
        None => None,
    };

    let eff_resource_id = match (resource_id, &version) {
        (Some(rid), Some(ver)) => {
            if ver.resource_id != rid {
                return Err(IntakeError::Invalid);
            }
            Some(rid)
        }
        (Some(rid), None) => Some(rid),
        (None, Some(ver)) => Some(ver.resource_id.as_str()),
        (None, None) => None,
    };

    let resource = match eff_resource_id {
        Some(rid) => Some(FileIntake::read_resource(tx, rid)?.ok_or(IntakeError::NotFound)?),
        None => None,
    };

    Ok((resource, version, replica))
}

impl FileIntake {
    pub fn schema_version(&self) -> Result<i64> {
        let ver: i64 = self.db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        Ok(ver)
    }

    pub fn foreign_keys_enabled(&self) -> Result<bool> {
        let on: i64 = self.db.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        Ok(on == 1)
    }

    pub fn recursive_triggers_enabled(&self) -> Result<bool> {
        let on: i64 = self
            .db
            .query_row("PRAGMA recursive_triggers", [], |r| r.get(0))?;
        Ok(on == 1)
    }

    /// The caller assigns a fresh ID per occurrence and retains it across retries.
    /// `intake_items` stays immutable; subsequent attributions live in `intake_decisions`.
    pub fn record(&mut self, item: &IntakeItem) -> Result<Receipt> {
        let (state, project) = match &item.project {
            ProjectChoice::Unassigned => ("unassigned", None),
            ProjectChoice::Conflict => ("conflict", None),
            ProjectChoice::Manual(id) if valid_str(id) => ("manual", Some(id)),
            _ => return Err(IntakeError::Invalid),
        };
        require(
            [&item.id, &item.batch_id, &item.source_ref, &item.file_name]
                .iter()
                .all(|s| valid_str(s))
                && item.byte_len >= 0
                && item.received_at >= 0
                && valid_sha256(&item.content_sha256),
        )?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO intake_items
                (id, batch_id, source_ref, file_name, content_sha256, byte_len,
                 received_at, project_state, project_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT(id) DO NOTHING",
            params![
                item.id,
                item.batch_id,
                item.source_ref,
                item.file_name,
                item.content_sha256,
                item.byte_len,
                item.received_at,
                state,
                project,
            ],
        )?;
        let receipt = if inserted == 1 {
            Receipt::Recorded
        } else if Self::read_item(&tx, &item.id)?.as_ref() == Some(item) {
            Receipt::Replay
        } else {
            return Err(IntakeError::Conflict);
        };
        tx.commit()?;
        Ok(receipt)
    }

    /// For the local owner only. Deliberately no cross-project listing or export.
    pub fn get(&self, id: &str) -> Result<Option<IntakeItem>> {
        Self::read_item(&self.db, id)
    }

    pub fn create_resource(&mut self, input: &NewResource) -> Result<ResourceRecord> {
        require(
            valid_str(&input.id)
                && valid_opt_str(&input.project_id)
                && valid_str(&input.canonical_name)
                && valid_str(&input.category)
                && input.created_at >= 0,
        )?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO resources
                (id, owner_instance, revision, project_id, canonical_name, category,
                 sensitivity, created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?7) ON CONFLICT(id) DO NOTHING",
            params![
                input.id,
                self.owner_id,
                input.project_id,
                input.canonical_name,
                input.category,
                input.sensitivity.as_str(),
                input.created_at,
            ],
        )?;
        if inserted != 1 {
            return Err(IntakeError::Conflict);
        }
        search_and_undo::refresh_search_doc_tx(&tx, &input.id, None, input.created_at)?;
        let created = Self::read_resource(&tx, &input.id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn get_resource(&self, id: &str) -> Result<Option<ResourceRecord>> {
        Self::read_resource(&self.db, id)
    }

    pub fn record_version(&mut self, input: &NewResourceVersion) -> Result<ResourceVersion> {
        require(
            valid_str(&input.id)
                && valid_str(&input.resource_id)
                && valid_opt_str(&input.parent_version_id)
                && valid_opt_str(&input.version_label)
                && valid_sha256(&input.content_sha256)
                && input.byte_len >= 0
                && valid_opt_str(&input.artifact_version_ref)
                && input.created_at >= 0
                && input.parent_version_id.as_deref() != Some(input.id.as_str()),
        )?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_exists(&tx, "resources", &input.resource_id)?;
        if let Some(parent_id) = &input.parent_version_id {
            ensure_exists(&tx, "resource_versions", parent_id)?;
            ensure_version_belongs_to_resource(&tx, parent_id, &input.resource_id)?;
        }
        let inserted = tx.execute(
            "INSERT INTO resource_versions
                (id, resource_id, parent_version_id, version_label, content_sha256,
                 byte_len, artifact_version_ref, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(id) DO NOTHING",
            params![
                input.id,
                input.resource_id,
                input.parent_version_id,
                input.version_label,
                input.content_sha256,
                input.byte_len,
                input.artifact_version_ref,
                input.created_at,
            ],
        )?;
        if inserted != 1 {
            return Err(IntakeError::Conflict);
        }
        search_and_undo::refresh_search_doc_tx(&tx, &input.resource_id, None, input.created_at)?;
        let created = Self::read_version(&tx, &input.id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn get_version(&self, id: &str) -> Result<Option<ResourceVersion>> {
        Self::read_version(&self.db, id)
    }

    pub fn get_replica(&self, id: &str) -> Result<Option<VersionReplica>> {
        Self::read_replica(&self.db, id)
    }

    pub fn list_versions_for_resource(&self, resource_id: &str) -> Result<Vec<ResourceVersion>> {
        let mut stmt = self.db.prepare(
            "SELECT id, resource_id, parent_version_id, version_label, content_sha256,
                    byte_len, artifact_version_ref, created_at
             FROM resource_versions
             WHERE resource_id=?1
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([resource_id], Self::decode_version)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// SHA-256 duplicate lookup is strictly scoped to a single authorized project.
    pub fn find_versions_by_sha_in_project(
        &self,
        project_id: &str,
        content_sha256: &str,
    ) -> Result<Vec<ResourceVersion>> {
        require(valid_str(project_id) && valid_sha256(content_sha256))?;
        let mut stmt = self.db.prepare(
            "SELECT rv.id, rv.resource_id, rv.parent_version_id, rv.version_label,
                    rv.content_sha256, rv.byte_len, rv.artifact_version_ref, rv.created_at
             FROM resource_versions rv
             INNER JOIN resources r ON r.id = rv.resource_id
             WHERE r.project_id=?1 AND rv.content_sha256=?2
             ORDER BY rv.created_at ASC, rv.id ASC",
        )?;
        let rows = stmt
            .query_map(params![project_id, content_sha256], Self::decode_version)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn record_replica(&mut self, input: &NewVersionReplica) -> Result<VersionReplica> {
        require(
            valid_str(&input.id)
                && valid_str(&input.version_id)
                && valid_str(&input.location_uri)
                && valid_opt_str(&input.derived_from_replica_id)
                && valid_opt_sha256(&input.verified_sha256)
                && input.verified_at.is_none_or(|t| t >= 0)
                && input.created_at >= 0
                && input.derived_from_replica_id.as_deref() != Some(input.id.as_str()),
        )?;
        let kind_valid = match input.replica_kind {
            ReplicaKind::Exact => input.derived_from_replica_id.is_none(),
            ReplicaKind::DerivedPreview | ReplicaKind::DerivedSanitized => {
                input.derived_from_replica_id.is_some()
            }
        };
        require(kind_valid)?;
        if input.availability == ReplicaAvailability::Available {
            require(
                input.verified_sha256.is_some()
                    && input.verify_method.is_some()
                    && input.verified_at.is_some(),
            )?;
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = Self::read_version(&tx, &input.version_id)?.ok_or(IntakeError::NotFound)?;
        if input.replica_kind == ReplicaKind::Exact {
            if let Some(ref sha) = input.verified_sha256 {
                require(sha == &version.content_sha256)?;
            }
        }
        if let Some(src_rep) = &input.derived_from_replica_id {
            let src = Self::read_replica(&tx, src_rep)?.ok_or(IntakeError::NotFound)?;
            require(src.version_id == input.version_id)?;
        }
        let inserted = tx.execute(
            "INSERT INTO version_replicas
                (id, version_id, adapter, location_uri, replica_kind, derived_from_replica_id,
                 availability, verified_sha256, verify_method, verified_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
             ON CONFLICT(id) DO NOTHING",
            params![
                input.id,
                input.version_id,
                input.adapter.as_str(),
                input.location_uri,
                input.replica_kind.as_str(),
                input.derived_from_replica_id,
                input.availability.as_str(),
                input.verified_sha256,
                input.verify_method.map(|m| m.as_str()),
                input.verified_at,
                input.created_at,
            ],
        )?;
        if inserted != 1 {
            return Err(IntakeError::Conflict);
        }
        let created = Self::read_replica(&tx, &input.id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn update_replica_availability(
        &mut self,
        id: &str,
        availability: ReplicaAvailability,
        verified_sha256: Option<String>,
        verify_method: Option<VerifyMethod>,
        verified_at: Option<i64>,
        updated_at: i64,
    ) -> Result<VersionReplica> {
        require(
            valid_str(id)
                && valid_opt_sha256(&verified_sha256)
                && verified_at.is_none_or(|t| t >= 0)
                && updated_at >= 0,
        )?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = Self::read_replica(&tx, id)?.ok_or(IntakeError::NotFound)?;
        if existing.availability == ReplicaAvailability::Revoked {
            return Err(IntakeError::InvalidTransition);
        }
        require(updated_at >= existing.updated_at)?;

        let version =
            Self::read_version(&tx, &existing.version_id)?.ok_or(IntakeError::NotFound)?;
        if existing.replica_kind == ReplicaKind::Exact {
            if let Some(ref sha) = verified_sha256 {
                require(sha == &version.content_sha256)?;
            }
        }

        let (final_sha, final_method, final_verified_at) = if availability
            == ReplicaAvailability::Available
        {
            let (Some(sha), Some(method), Some(ts)) = (verified_sha256, verify_method, verified_at)
            else {
                return Err(IntakeError::Invalid);
            };
            require(ts >= existing.updated_at)?;
            if let Some(prev_ts) = existing.verified_at {
                require(ts >= prev_ts)?;
            }
            if existing.replica_kind == ReplicaKind::Exact {
                require(sha == version.content_sha256)?;
            }
            (Some(sha), Some(method), Some(ts))
        } else {
            (
                verified_sha256.or(existing.verified_sha256),
                verify_method.or(existing.verify_method),
                verified_at.or(existing.verified_at),
            )
        };

        tx.execute(
            "UPDATE version_replicas
             SET availability=?2, verified_sha256=?3, verify_method=?4,
                 verified_at=?5, updated_at=?6
             WHERE id=?1",
            params![
                id,
                availability.as_str(),
                final_sha,
                final_method.map(|m| m.as_str()),
                final_verified_at,
                updated_at,
            ],
        )?;
        let updated = Self::read_replica(&tx, id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn list_replicas_for_version(&self, version_id: &str) -> Result<Vec<VersionReplica>> {
        let mut stmt = self.db.prepare(
            "SELECT id, version_id, adapter, location_uri, replica_kind, derived_from_replica_id,
                    availability, verified_sha256, verify_method, verified_at, created_at, updated_at
             FROM version_replicas
             WHERE version_id=?1
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([version_id], Self::decode_replica)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Appends an attribution/filing/undo decision while keeping `intake_items` immutable.
    pub fn append_decision(
        &mut self,
        input: &NewIntakeDecision,
    ) -> Result<(IntakeDecision, Receipt)> {
        require(
            valid_str(&input.id)
                && valid_str(&input.intake_item_id)
                && valid_opt_str(&input.project_id)
                && valid_opt_str(&input.resource_id)
                && valid_opt_str(&input.version_id)
                && valid_opt_str(&input.replica_id)
                && valid_opt_str(&input.journal_id)
                && input.decided_at >= 0,
        )?;
        let kind_valid = match input.decision_kind {
            DecisionKind::AssignProject => input.project_id.is_some(),
            DecisionKind::BindVersion | DecisionKind::Filed => {
                input.resource_id.is_some() && input.version_id.is_some()
            }
            DecisionKind::ReturnedPending | DecisionKind::Undone => true,
        };
        require(kind_valid)?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = Self::read_decision(&tx, &input.id)? {
            let matches = existing.intake_item_id == input.intake_item_id
                && existing.decision_kind == input.decision_kind
                && existing.project_id == input.project_id
                && existing.resource_id == input.resource_id
                && existing.version_id == input.version_id
                && existing.replica_id == input.replica_id
                && existing.journal_id == input.journal_id
                && existing.decided_at == input.decided_at;
            if matches {
                return Ok((existing, Receipt::Replay));
            }
            return Err(IntakeError::Conflict);
        }

        ensure_exists(&tx, "intake_items", &input.intake_item_id)?;
        let (eff_resource, _, _) = validate_lineage(
            &tx,
            input.resource_id.as_deref(),
            input.version_id.as_deref(),
            input.replica_id.as_deref(),
        )?;
        if let (Some(ref res), Some(ref dec_project)) = (&eff_resource, &input.project_id) {
            require(res.project_id.as_deref() == Some(dec_project.as_str()))?;
        }
        if let Some(jid) = &input.journal_id {
            let journal = Self::read_action(&tx, jid)?.ok_or(IntakeError::NotFound)?;
            if let Some(ref j_item) = journal.intake_item_id {
                require(j_item == &input.intake_item_id)?;
            }
            if let (Some(ref j_res), Some(ref d_res)) = (&journal.resource_id, &input.resource_id) {
                require(j_res == d_res)?;
            }
            if let (Some(ref j_ver), Some(ref d_ver)) = (&journal.version_id, &input.version_id) {
                require(j_ver == d_ver)?;
            }
            if let (Some(ref j_rep), Some(ref d_rep)) = (&journal.replica_id, &input.replica_id) {
                require(j_rep == d_rep)?;
            }
        }

        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM intake_decisions WHERE intake_item_id=?1",
            [&input.intake_item_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO intake_decisions
                (id, intake_item_id, seq, decision_kind, project_id, resource_id,
                 version_id, replica_id, journal_id, decided_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                input.id,
                input.intake_item_id,
                next_seq,
                input.decision_kind.as_str(),
                input.project_id,
                input.resource_id,
                input.version_id,
                input.replica_id,
                input.journal_id,
                input.decided_at,
            ],
        )?;
        let created = Self::read_decision(&tx, &input.id)?.ok_or(IntakeError::Storage)?;
        if let Some(ref res) = eff_resource {
            search_and_undo::refresh_search_doc_tx(&tx, &res.id, None, input.decided_at)?;
        }
        tx.commit()?;
        Ok((created, Receipt::Recorded))
    }

    pub fn list_decisions_for_item(&self, intake_item_id: &str) -> Result<Vec<IntakeDecision>> {
        let mut stmt = self.db.prepare(
            "SELECT id, intake_item_id, seq, decision_kind, project_id, resource_id,
                    version_id, replica_id, journal_id, decided_at
             FROM intake_decisions
             WHERE intake_item_id=?1
             ORDER BY seq ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([intake_item_id], Self::decode_decision)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Persists a pre-copy/pre-move plan in `action_journal` before touching target files.
    pub fn plan_action(&mut self, input: &NewActionPlan) -> Result<ActionJournalEntry> {
        require(
            valid_str(&input.id)
                && valid_str(&input.batch_id)
                && valid_opt_str(&input.intake_item_id)
                && valid_str(&input.source_ref)
                && valid_opt_str(&input.source_identity)
                && input.expected_byte_len.is_none_or(|b| b >= 0)
                && valid_opt_str(&input.staging_uri)
                && valid_str(&input.target_uri)
                && valid_opt_str(&input.resource_id)
                && valid_opt_str(&input.version_id)
                && valid_opt_str(&input.replica_id)
                && valid_opt_str(&input.compensates_action_id)
                && input.created_at >= 0,
        )?;
        if input.intent.is_undo() {
            require(
                input.compensates_action_id.is_some()
                    && input.compensates_action_id.as_deref() != Some(input.id.as_str()),
            )?;
        } else {
            require(input.compensates_action_id.is_none())?;
        }

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if Self::read_action(&tx, &input.id)?.is_some() {
            return Err(IntakeError::Conflict);
        }
        if let Some(item_id) = &input.intake_item_id {
            ensure_exists(&tx, "intake_items", item_id)?;
        }
        let (_, eff_version, _) = validate_lineage(
            &tx,
            input.resource_id.as_deref(),
            input.version_id.as_deref(),
            input.replica_id.as_deref(),
        )?;
        if let (Some(exp), Some(ver)) = (input.expected_byte_len, &eff_version) {
            require(exp == ver.byte_len)?;
        }
        if let Some(comp_id) = &input.compensates_action_id {
            let comp = Self::read_action(&tx, comp_id)?.ok_or(IntakeError::NotFound)?;
            let expected_target_intent = input
                .intent
                .compensated_target_intent()
                .ok_or(IntakeError::Invalid)?;
            require(comp.intent == expected_target_intent && comp.stage == ActionStage::Committed)?;
            if let (Some(a), Some(b)) = (&input.intake_item_id, &comp.intake_item_id) {
                require(a == b)?;
            }
            if let (Some(a), Some(b)) = (&input.resource_id, &comp.resource_id) {
                require(a == b)?;
            }
            if let (Some(a), Some(b)) = (&input.version_id, &comp.version_id) {
                require(a == b)?;
            }
            if let Some(ref rep_id) = input.replica_id {
                require(comp.replica_id.as_deref() == Some(rep_id.as_str()))?;
            }
            let existing_comp_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM action_journal
                 WHERE compensates_action_id=?1 AND stage NOT IN ('failed', 'cancelled', 'conflict_paused')",
                [comp_id],
                |r| r.get(0),
            )?;
            if existing_comp_count > 0 {
                return Err(IntakeError::Conflict);
            }
            if let Some(rep_id) = comp.replica_id.as_deref().or(input.replica_id.as_deref()) {
                if Self::read_replica(&tx, rep_id)?
                    .is_some_and(|r| r.availability == ReplicaAvailability::Revoked)
                {
                    return Err(IntakeError::Conflict);
                }
            }
        }

        tx.execute(
            "INSERT INTO action_journal
                (id, batch_id, intake_item_id, intent, stage, source_ref, source_identity,
                 expected_byte_len, staging_uri, target_uri, no_overwrite, final_sha256,
                 bytes_copied, resource_id, version_id, replica_id, compensates_action_id,
                 failure_code, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'planned', ?5, ?6, ?7, ?8, ?9, 1, NULL, 0,
                     ?10, ?11, ?12, ?13, NULL, ?14, ?14)",
            params![
                input.id,
                input.batch_id,
                input.intake_item_id,
                input.intent.as_str(),
                input.source_ref,
                input.source_identity,
                input.expected_byte_len,
                input.staging_uri,
                input.target_uri,
                input.resource_id,
                input.version_id,
                input.replica_id,
                input.compensates_action_id,
                input.created_at,
            ],
        )?;
        let created = Self::read_action(&tx, &input.id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn advance_action(&mut self, update: &ActionProgressUpdate) -> Result<ActionJournalEntry> {
        require(
            valid_str(&update.id)
                && valid_opt_str(&update.staging_uri)
                && valid_opt_sha256(&update.final_sha256)
                && update.bytes_copied.is_none_or(|b| b >= 0)
                && valid_opt_str(&update.resource_id)
                && valid_opt_str(&update.version_id)
                && valid_opt_str(&update.replica_id)
                && valid_opt_str(&update.failure_code)
                && update.updated_at >= 0,
        )?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = Self::read_action(&tx, &update.id)?.ok_or(IntakeError::NotFound)?;
        if !existing.intent.can_transition(existing.stage, update.stage) {
            return Err(IntakeError::InvalidTransition);
        }
        require(update.updated_at >= existing.updated_at)?;
        if existing.intent.is_undo()
            && existing.stage != update.stage
            && matches!(
                update.stage,
                ActionStage::Staging
                    | ActionStage::Verifying
                    | ActionStage::Committing
                    | ActionStage::Committed
            )
        {
            let mut comp_rep_id: Option<String> = None;
            if let Some(ref comp_id) = existing.compensates_action_id {
                let comp = Self::read_action(&tx, comp_id)?.ok_or(IntakeError::NotFound)?;
                if let (Some(a), Some(b)) = (&existing.replica_id, &comp.replica_id) {
                    require(a == b)?;
                }
                if existing.replica_id.is_some() && comp.replica_id.is_none() {
                    return Err(IntakeError::Conflict);
                }
                comp_rep_id = comp.replica_id;
                let competing: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM action_journal
                     WHERE compensates_action_id=?1 AND id!=?2
                       AND stage NOT IN ('failed', 'cancelled', 'conflict_paused')",
                    params![comp_id, existing.id],
                    |r| r.get(0),
                )?;
                if competing > 0 {
                    return Err(IntakeError::Conflict);
                }
            }
            if existing.stage != ActionStage::Committed {
                if let Some(rep_id) = comp_rep_id.as_deref().or(existing.replica_id.as_deref()) {
                    if Self::read_replica(&tx, rep_id)?
                        .is_some_and(|r| r.availability == ReplicaAvailability::Revoked)
                    {
                        return Err(IntakeError::Conflict);
                    }
                }
            }
        }

        // Prevent silent replacement or rebinding of previously established evidence & identities.
        if let (Some(ref prev), Some(ref next)) = (&existing.final_sha256, &update.final_sha256) {
            if prev != next {
                return Err(IntakeError::Conflict);
            }
        }
        if let (Some(ref prev), Some(ref next)) = (&existing.staging_uri, &update.staging_uri) {
            if prev != next {
                return Err(IntakeError::Conflict);
            }
        }
        if let (Some(ref prev), Some(ref next)) = (&existing.resource_id, &update.resource_id) {
            if prev != next {
                return Err(IntakeError::Conflict);
            }
        }
        if let (Some(ref prev), Some(ref next)) = (&existing.version_id, &update.version_id) {
            if prev != next {
                return Err(IntakeError::Conflict);
            }
        }
        if let (Some(ref prev), Some(ref next)) = (&existing.replica_id, &update.replica_id) {
            if prev != next {
                return Err(IntakeError::Conflict);
            }
        }

        let next_bytes = match update.bytes_copied {
            Some(b) => {
                require(b >= existing.bytes_copied)?;
                if let Some(exp) = existing.expected_byte_len {
                    require(b <= exp)?;
                }
                b
            }
            None => existing.bytes_copied,
        };
        let next_sha = update.final_sha256.clone().or(existing.final_sha256);
        let next_staging = update.staging_uri.clone().or(existing.staging_uri);
        let next_resource = update.resource_id.clone().or(existing.resource_id);
        let next_version = update.version_id.clone().or(existing.version_id);
        let next_replica = update.replica_id.clone().or(existing.replica_id);
        let next_failure = update.failure_code.clone().or(existing.failure_code);

        if existing.intent == ActionIntent::CopyArchive
            && matches!(
                update.stage,
                ActionStage::Verifying | ActionStage::Committing | ActionStage::Committed
            )
        {
            require(next_staging.is_some())?;
            if let Some(exp) = existing.expected_byte_len {
                require(next_bytes == exp)?;
            }
        }
        if matches!(
            update.stage,
            ActionStage::Committing | ActionStage::Committed
        ) {
            require(next_sha.is_some())?;
        }

        let (_, eff_version, eff_replica) = validate_lineage(
            &tx,
            next_resource.as_deref(),
            next_version.as_deref(),
            next_replica.as_deref(),
        )?;
        if let (Some(exp), Some(ver)) = (existing.expected_byte_len, &eff_version) {
            require(exp == ver.byte_len)?;
        }
        if let (Some(sha), Some(ver)) = (&next_sha, &eff_version) {
            require(sha == &ver.content_sha256)?;
        }
        if let (Some(sha), Some(rep)) = (&next_sha, &eff_replica) {
            if rep.replica_kind == ReplicaKind::Exact {
                if let Some(ref rsha) = rep.verified_sha256 {
                    require(sha == rsha)?;
                }
            }
        }

        tx.execute(
            "UPDATE action_journal
             SET stage=?2, staging_uri=?3, final_sha256=?4, bytes_copied=?5,
                 resource_id=?6, version_id=?7, replica_id=?8, failure_code=?9,
                 updated_at=?10
             WHERE id=?1",
            params![
                update.id,
                update.stage.as_str(),
                next_staging,
                next_sha,
                next_bytes,
                next_resource,
                next_version,
                next_replica,
                next_failure,
                update.updated_at,
            ],
        )?;
        let updated = Self::read_action(&tx, &update.id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn get_action(&self, id: &str) -> Result<Option<ActionJournalEntry>> {
        Self::read_action(&self.db, id)
    }

    pub fn list_incomplete_actions(&self) -> Result<Vec<ActionJournalEntry>> {
        let mut stmt = self.db.prepare(
            "SELECT id, batch_id, intake_item_id, intent, stage, source_ref, source_identity,
                    expected_byte_len, staging_uri, target_uri, no_overwrite, final_sha256,
                    bytes_copied, resource_id, version_id, replica_id, compensates_action_id,
                    failure_code, created_at, updated_at
             FROM action_journal
             WHERE stage IN ('planned', 'staging', 'verifying', 'committing', 'conflict_paused')
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], Self::decode_action)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_triage_rule(&mut self, input: &NewTriageRule) -> Result<TriageRule> {
        require(
            valid_str(&input.id)
                && valid_str(&input.keyword)
                && valid_str(&input.project_id)
                && valid_str(&input.category)
                && valid_opt_str(&input.suggested_subpath)
                && input.hit_count >= 0
                && input.timestamp >= 0,
        )?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing_by_key: Option<TriageRule> = match input.scope {
            RuleScope::User => tx
                .query_row(
                    "SELECT id, scope, keyword, project_id, category, suggested_subpath,
                            hit_count, created_at, updated_at
                     FROM triage_rules
                     WHERE scope='user' AND keyword=?1",
                    [&input.keyword],
                    Self::decode_rule,
                )
                .optional()?,
            RuleScope::Project => tx
                .query_row(
                    "SELECT id, scope, keyword, project_id, category, suggested_subpath,
                            hit_count, created_at, updated_at
                     FROM triage_rules
                     WHERE scope='project' AND project_id=?1 AND keyword=?2",
                    params![input.project_id, input.keyword],
                    Self::decode_rule,
                )
                .optional()?,
        };
        let rule_id = if let Some(existing) = existing_by_key {
            if existing.id != input.id {
                let id_used: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM triage_rules WHERE id=?1)",
                    [&input.id],
                    |r| r.get(0),
                )?;
                if id_used {
                    return Err(IntakeError::Conflict);
                }
            }
            tx.execute(
                "UPDATE triage_rules
                 SET project_id=?2, category=?3, suggested_subpath=?4,
                     hit_count=?5, updated_at=?6
                 WHERE id=?1",
                params![
                    existing.id,
                    input.project_id,
                    input.category,
                    input.suggested_subpath,
                    input.hit_count,
                    input.timestamp,
                ],
            )?;
            existing.id
        } else {
            let inserted = tx.execute(
                "INSERT INTO triage_rules
                    (id, scope, keyword, project_id, category, suggested_subpath,
                     hit_count, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                 ON CONFLICT(id) DO NOTHING",
                params![
                    input.id,
                    input.scope.as_str(),
                    input.keyword,
                    input.project_id,
                    input.category,
                    input.suggested_subpath,
                    input.hit_count,
                    input.timestamp,
                ],
            )?;
            if inserted != 1 {
                return Err(IntakeError::Conflict);
            }
            input.id.clone()
        };
        let saved = tx
            .query_row(
                "SELECT id, scope, keyword, project_id, category, suggested_subpath,
                        hit_count, created_at, updated_at
                 FROM triage_rules WHERE id=?1",
                [rule_id],
                Self::decode_rule,
            )
            .optional()?
            .ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(saved)
    }

    pub fn list_user_triage_rules(&self) -> Result<Vec<TriageRule>> {
        let mut stmt = self.db.prepare(
            "SELECT id, scope, keyword, project_id, category, suggested_subpath,
                    hit_count, created_at, updated_at
             FROM triage_rules
             WHERE scope='user'
             ORDER BY hit_count DESC, updated_at DESC, id ASC",
        )?;
        let rows = stmt
            .query_map([], Self::decode_rule)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_project_triage_rules(&self, project_id: &str) -> Result<Vec<TriageRule>> {
        require(valid_str(project_id))?;
        let mut stmt = self.db.prepare(
            "SELECT id, scope, keyword, project_id, category, suggested_subpath,
                    hit_count, created_at, updated_at
             FROM triage_rules
             WHERE scope='project' AND project_id=?1
             ORDER BY hit_count DESC, updated_at DESC, id ASC",
        )?;
        let rows = stmt
            .query_map([project_id], Self::decode_rule)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn read_item(db: &Connection, id: &str) -> Result<Option<IntakeItem>> {
        let found = db
            .query_row(
                "SELECT id, batch_id, source_ref, file_name, content_sha256, byte_len,
                        received_at, project_state, project_id
                 FROM intake_items WHERE id=?1",
                [id],
                Self::decode_item,
            )
            .optional()?;
        Ok(found)
    }

    fn read_resource(db: &Connection, id: &str) -> Result<Option<ResourceRecord>> {
        let found = db
            .query_row(
                "SELECT id, owner_instance, revision, project_id, canonical_name, category,
                        sensitivity, created_at, updated_at
                 FROM resources WHERE id=?1",
                [id],
                Self::decode_resource,
            )
            .optional()?;
        Ok(found)
    }

    fn read_version(db: &Connection, id: &str) -> Result<Option<ResourceVersion>> {
        let found = db
            .query_row(
                "SELECT id, resource_id, parent_version_id, version_label, content_sha256,
                        byte_len, artifact_version_ref, created_at
                 FROM resource_versions WHERE id=?1",
                [id],
                Self::decode_version,
            )
            .optional()?;
        Ok(found)
    }

    fn read_replica(db: &Connection, id: &str) -> Result<Option<VersionReplica>> {
        let found = db
            .query_row(
                "SELECT id, version_id, adapter, location_uri, replica_kind, derived_from_replica_id,
                        availability, verified_sha256, verify_method, verified_at, created_at, updated_at
                 FROM version_replicas WHERE id=?1",
                [id],
                Self::decode_replica,
            )
            .optional()?;
        Ok(found)
    }

    fn read_decision(db: &Connection, id: &str) -> Result<Option<IntakeDecision>> {
        let found = db
            .query_row(
                "SELECT id, intake_item_id, seq, decision_kind, project_id, resource_id,
                        version_id, replica_id, journal_id, decided_at
                 FROM intake_decisions WHERE id=?1",
                [id],
                Self::decode_decision,
            )
            .optional()?;
        Ok(found)
    }

    fn read_action(db: &Connection, id: &str) -> Result<Option<ActionJournalEntry>> {
        let found = db
            .query_row(
                "SELECT id, batch_id, intake_item_id, intent, stage, source_ref, source_identity,
                        expected_byte_len, staging_uri, target_uri, no_overwrite, final_sha256,
                        bytes_copied, resource_id, version_id, replica_id, compensates_action_id,
                        failure_code, created_at, updated_at
                 FROM action_journal WHERE id=?1",
                [id],
                Self::decode_action,
            )
            .optional()?;
        Ok(found)
    }

    fn decode_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<IntakeItem> {
        let state: String = row.get(7)?;
        let project = match (state.as_str(), row.get::<_, Option<String>>(8)?) {
            ("manual", Some(id)) => ProjectChoice::Manual(id),
            ("conflict", None) => ProjectChoice::Conflict,
            ("unassigned", None) => ProjectChoice::Unassigned,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        Ok(IntakeItem {
            id: row.get(0)?,
            batch_id: row.get(1)?,
            source_ref: row.get(2)?,
            file_name: row.get(3)?,
            content_sha256: row.get(4)?,
            byte_len: row.get(5)?,
            received_at: row.get(6)?,
            project,
        })
    }

    fn decode_resource(row: &rusqlite::Row<'_>) -> rusqlite::Result<ResourceRecord> {
        let sensitivity = SensitivityClass::parse(&row.get::<_, String>(6)?)?;
        Ok(ResourceRecord {
            id: row.get(0)?,
            owner_instance: row.get(1)?,
            revision: row.get(2)?,
            project_id: row.get(3)?,
            canonical_name: row.get(4)?,
            category: row.get(5)?,
            sensitivity,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    }

    fn decode_version(row: &rusqlite::Row<'_>) -> rusqlite::Result<ResourceVersion> {
        Ok(ResourceVersion {
            id: row.get(0)?,
            resource_id: row.get(1)?,
            parent_version_id: row.get(2)?,
            version_label: row.get(3)?,
            content_sha256: row.get(4)?,
            byte_len: row.get(5)?,
            artifact_version_ref: row.get(6)?,
            created_at: row.get(7)?,
        })
    }

    fn decode_replica(row: &rusqlite::Row<'_>) -> rusqlite::Result<VersionReplica> {
        let adapter = ReplicaAdapter::parse(&row.get::<_, String>(2)?)?;
        let replica_kind = ReplicaKind::parse(&row.get::<_, String>(4)?)?;
        let availability = ReplicaAvailability::parse(&row.get::<_, String>(6)?)?;
        let verify_method = match row.get::<_, Option<String>>(8)? {
            Some(raw) => Some(VerifyMethod::parse(&raw)?),
            None => None,
        };
        Ok(VersionReplica {
            id: row.get(0)?,
            version_id: row.get(1)?,
            adapter,
            location_uri: row.get(3)?,
            replica_kind,
            derived_from_replica_id: row.get(5)?,
            availability,
            verified_sha256: row.get(7)?,
            verify_method,
            verified_at: row.get(9)?,
            created_at: row.get(10)?,
            updated_at: row.get(11)?,
        })
    }

    fn decode_decision(row: &rusqlite::Row<'_>) -> rusqlite::Result<IntakeDecision> {
        let decision_kind = DecisionKind::parse(&row.get::<_, String>(3)?)?;
        Ok(IntakeDecision {
            id: row.get(0)?,
            intake_item_id: row.get(1)?,
            seq: row.get(2)?,
            decision_kind,
            project_id: row.get(4)?,
            resource_id: row.get(5)?,
            version_id: row.get(6)?,
            replica_id: row.get(7)?,
            journal_id: row.get(8)?,
            decided_at: row.get(9)?,
        })
    }

    fn decode_action(row: &rusqlite::Row<'_>) -> rusqlite::Result<ActionJournalEntry> {
        let intent = ActionIntent::parse(&row.get::<_, String>(3)?)?;
        let stage = ActionStage::parse(&row.get::<_, String>(4)?)?;
        let no_overwrite: i64 = row.get(10)?;
        Ok(ActionJournalEntry {
            id: row.get(0)?,
            batch_id: row.get(1)?,
            intake_item_id: row.get(2)?,
            intent,
            stage,
            source_ref: row.get(5)?,
            source_identity: row.get(6)?,
            expected_byte_len: row.get(7)?,
            staging_uri: row.get(8)?,
            target_uri: row.get(9)?,
            no_overwrite: no_overwrite == 1,
            final_sha256: row.get(11)?,
            bytes_copied: row.get(12)?,
            resource_id: row.get(13)?,
            version_id: row.get(14)?,
            replica_id: row.get(15)?,
            compensates_action_id: row.get(16)?,
            failure_code: row.get(17)?,
            created_at: row.get(18)?,
            updated_at: row.get(19)?,
        })
    }

    fn decode_rule(row: &rusqlite::Row<'_>) -> rusqlite::Result<TriageRule> {
        let scope = RuleScope::parse(&row.get::<_, String>(1)?)?;
        Ok(TriageRule {
            id: row.get(0)?,
            scope,
            keyword: row.get(2)?,
            project_id: row.get(3)?,
            category: row.get(4)?,
            suggested_subpath: row.get(5)?,
            hit_count: row.get(6)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    }
}

#[cfg(test)]
mod codex_regression_tests {
    use super::fs_ops::{kernel_staging_file_name, ActionExecutionIntent};
    use super::*;
    use crate::outbox::digest;

    fn setup_intake() -> (tempfile::TempDir, FileIntake) {
        let tmp = tempfile::tempdir().unwrap();
        let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
        let files = app.open_file_intake(tmp.path()).unwrap();
        (tmp, files)
    }

    #[test]
    fn p0_01_reconcile_deletes_only_verified_owned_staging_and_refuses_unowned() {
        let (tmp, mut files) = setup_intake();
        let staging_dir = tmp.path().join("staging");
        let archive_dir = tmp.path().join("archive");
        let src_dir = tmp.path().join("src");
        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();

        let src_file = src_dir.join("orig.dwg");
        std::fs::write(&src_file, b"original-bytes").unwrap();
        let canon_root = std::fs::canonicalize(&staging_dir).unwrap();

        // 1. Owned staging file with matching root, kernel basename, and recorded identity -> cleaned.
        let owned_name = kernel_staging_file_name("act-owned").unwrap();
        let owned_path = staging_dir.join(&owned_name);
        std::fs::write(&owned_path, b"partial-owned").unwrap();
        let owned_snap = inspect_source_file(&owned_path).unwrap();
        files
            .plan_action(&NewActionPlan {
                id: "act-owned".into(),
                batch_id: "b1".into(),
                intake_item_id: None,
                intent: ActionIntent::CopyArchive,
                source_ref: canonical_local_uri(&src_file).unwrap(),
                source_identity: None,
                expected_byte_len: Some(13),
                staging_uri: Some(canonical_local_uri(&owned_path).unwrap()),
                target_uri: canonical_local_uri(&archive_dir.join("a.dwg")).unwrap(),
                resource_id: None,
                version_id: None,
                replica_id: None,
                compensates_action_id: None,
                created_at: 10,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-owned".into(),
                approved_staging_root: Some(canonical_local_uri(&canon_root).unwrap()),
                staging_file_name: Some(owned_name),
                staging_identity: Some(owned_snap.identity),
                source_mtime_token: None,
                target_identity: None,
                intended_resource_id: None,
                intended_version_id: None,
                intended_replica_id: None,
                intended_decision_id: None,
                intended_project_id: None,
                intended_canonical_name: None,
                intended_category: None,
                intended_sensitivity: None,
                intended_parent_version_id: None,
                intended_version_label: None,
                intended_artifact_version_ref: None,
                undo_target_replica_id: None,
                undo_target_version_id: None,
                undo_target_resource_id: None,
                undo_decision_id: None,
                undo_return_decision_id: None,
            })
            .unwrap();
        files
            .advance_action(&ActionProgressUpdate {
                id: "act-owned".into(),
                stage: ActionStage::Staging,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(5),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 11,
            })
            .unwrap();

        // 2. Unowned file with mismatched identity -> MUST NOT be deleted; enters ConflictPaused.
        let unowned_name = kernel_staging_file_name("act-unowned").unwrap();
        let unowned_path = staging_dir.join(&unowned_name);
        std::fs::write(&unowned_path, b"user-important-file").unwrap();
        files
            .plan_action(&NewActionPlan {
                id: "act-unowned".into(),
                batch_id: "b1".into(),
                intake_item_id: None,
                intent: ActionIntent::CopyArchive,
                source_ref: canonical_local_uri(&src_file).unwrap(),
                source_identity: None,
                expected_byte_len: Some(19),
                staging_uri: Some(canonical_local_uri(&unowned_path).unwrap()),
                target_uri: canonical_local_uri(&archive_dir.join("b.dwg")).unwrap(),
                resource_id: None,
                version_id: None,
                replica_id: None,
                compensates_action_id: None,
                created_at: 12,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-unowned".into(),
                approved_staging_root: Some(canonical_local_uri(&canon_root).unwrap()),
                staging_file_name: Some(unowned_name),
                staging_identity: Some("win:deadbeef:0000000000000001".into()),
                source_mtime_token: None,
                target_identity: None,
                intended_resource_id: None,
                intended_version_id: None,
                intended_replica_id: None,
                intended_decision_id: None,
                intended_project_id: None,
                intended_canonical_name: None,
                intended_category: None,
                intended_sensitivity: None,
                intended_parent_version_id: None,
                intended_version_label: None,
                intended_artifact_version_ref: None,
                undo_target_replica_id: None,
                undo_target_version_id: None,
                undo_target_resource_id: None,
                undo_decision_id: None,
                undo_return_decision_id: None,
            })
            .unwrap();
        files
            .advance_action(&ActionProgressUpdate {
                id: "act-unowned".into(),
                stage: ActionStage::Staging,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(5),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 13,
            })
            .unwrap();

        let rec = files.reconcile_incomplete_actions(20).unwrap();
        assert_eq!(rec.failed_uncommitted, 1);
        assert_eq!(rec.conflict_paused, 1);
        assert!(!owned_path.exists());
        assert!(unowned_path.exists());
        assert_eq!(
            files.get_action("act-unowned").unwrap().unwrap().stage,
            ActionStage::ConflictPaused
        );
    }

    #[test]
    fn p1_01_02_03_crash_after_rename_preserves_restricted_metadata_and_resumes_undo() {
        let (tmp, mut files) = setup_intake();
        let staging_dir = tmp.path().join("staging");
        let archive_dir = tmp.path().join("archive");
        let src_dir = tmp.path().join("src");
        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();

        // Seed parent resource + v1.
        files
            .create_resource(&NewResource {
                id: "res-priv".into(),
                project_id: Some("proj-north".into()),
                canonical_name: "合同_V1.pdf".into(),
                category: "private".into(),
                sensitivity: SensitivityClass::LocalRestricted,
                created_at: 1,
            })
            .unwrap();
        files
            .record_version(&NewResourceVersion {
                id: "ver-priv-1".into(),
                resource_id: "res-priv".into(),
                parent_version_id: None,
                version_label: Some("V1".into()),
                content_sha256: digest(b"v1-bytes"),
                byte_len: 8,
                artifact_version_ref: None,
                created_at: 2,
            })
            .unwrap();

        // Simulate crash in Committing right after rename of V2 (staging absent, target matches identity).
        let target_v2 = archive_dir.join("合同_V2.pdf");
        let v2_bytes = b"restricted-contract-v2";
        std::fs::write(&target_v2, v2_bytes).unwrap();
        let v2_snap = inspect_source_file(&target_v2).unwrap();
        let v2_sha = digest(v2_bytes);
        let stage_v2 = staging_dir.join(kernel_staging_file_name("act-crash-v2").unwrap());
        let src_v2 = src_dir.join("合同_V2.pdf");
        std::fs::write(&src_v2, v2_bytes).unwrap();

        files
            .record(&IntakeItem {
                id: "item-v2".into(),
                batch_id: "b-v2".into(),
                source_ref: canonical_local_uri(&src_v2).unwrap(),
                file_name: "合同_V2.pdf".into(),
                content_sha256: v2_sha.clone(),
                byte_len: v2_bytes.len() as i64,
                received_at: 5,
                project: ProjectChoice::Manual("proj-north".into()),
            })
            .unwrap();
        files
            .plan_action(&NewActionPlan {
                id: "act-crash-v2".into(),
                batch_id: "b-v2".into(),
                intake_item_id: Some("item-v2".into()),
                intent: ActionIntent::CopyArchive,
                source_ref: canonical_local_uri(&src_v2).unwrap(),
                source_identity: None,
                expected_byte_len: Some(v2_bytes.len() as i64),
                staging_uri: Some(canonical_local_uri(&stage_v2).unwrap()),
                target_uri: canonical_local_uri(&target_v2).unwrap(),
                resource_id: None,
                version_id: None,
                replica_id: None,
                compensates_action_id: None,
                created_at: 6,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-crash-v2".into(),
                approved_staging_root: Some(
                    canonical_local_uri(&std::fs::canonicalize(&staging_dir).unwrap()).unwrap(),
                ),
                staging_file_name: Some(kernel_staging_file_name("act-crash-v2").unwrap()),
                staging_identity: Some(v2_snap.identity.clone()),
                source_mtime_token: None,
                target_identity: None,
                intended_resource_id: Some("res-priv".into()),
                intended_version_id: Some("ver-priv-2".into()),
                intended_replica_id: Some("rep-priv-2".into()),
                intended_decision_id: Some("dec-priv-2".into()),
                intended_project_id: Some("proj-north".into()),
                intended_canonical_name: Some("合同_V1.pdf".into()),
                intended_category: Some("private".into()),
                intended_sensitivity: Some(SensitivityClass::LocalRestricted),
                intended_parent_version_id: Some("ver-priv-1".into()),
                intended_version_label: Some("V2".into()),
                intended_artifact_version_ref: Some("artifact://priv/v2".into()),
                undo_target_replica_id: None,
                undo_target_version_id: None,
                undo_target_resource_id: None,
                undo_decision_id: None,
                undo_return_decision_id: None,
            })
            .unwrap();
        for stg in [
            ActionStage::Staging,
            ActionStage::Verifying,
            ActionStage::Committing,
        ] {
            files
                .advance_action(&ActionProgressUpdate {
                    id: "act-crash-v2".into(),
                    stage: stg,
                    staging_uri: None,
                    final_sha256: if stg == ActionStage::Verifying {
                        Some(v2_sha.clone())
                    } else {
                        None
                    },
                    bytes_copied: Some(v2_bytes.len() as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: None,
                    updated_at: 7,
                })
                .unwrap();
        }

        // Also create an interrupted UndoMoveArchive in Committing (origin absent, restored matches).
        let restored_move = src_dir.join("restored_move.dwg");
        let move_bytes = b"moved-undo-bytes";
        std::fs::write(&restored_move, move_bytes).unwrap();
        let move_snap = inspect_source_file(&restored_move).unwrap();
        let move_sha = digest(move_bytes);
        let moved_target = archive_dir.join("archived_move.dwg");
        std::fs::write(&moved_target, move_bytes).unwrap();
        files
            .record(&IntakeItem {
                id: "item-mv".into(),
                batch_id: "b-mv".into(),
                source_ref: canonical_local_uri(&moved_target).unwrap(),
                file_name: "archived_move.dwg".into(),
                content_sha256: move_sha.clone(),
                byte_len: move_bytes.len() as i64,
                received_at: 8,
                project: ProjectChoice::Manual("proj-north".into()),
            })
            .unwrap();
        let move_out = files
            .fast_move_archive_file(&FastMoveArchiveRequest {
                action_id: "act-mv-base".into(),
                batch_id: "b-mv".into(),
                intake_item_id: Some("item-mv".into()),
                managed_unsorted_root: Some(archive_dir.clone()),
                source_path: moved_target.clone(),
                target_path: archive_dir.join("archived_mv_final.dwg"),
                project_id: Some("proj-north".into()),
                resource_id: "res-mv".into(),
                version_id: "ver-mv".into(),
                replica_id: "rep-mv".into(),
                decision_id: "dec-mv".into(),
                canonical_name: "archived_move.dwg".into(),
                category: "cad".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: None,
                version_label: None,
                artifact_version_ref: None,
                timestamp: 9,
            })
            .unwrap();
        let _ = std::fs::remove_file(archive_dir.join("archived_mv_final.dwg"));
        files
            .plan_action(&NewActionPlan {
                id: "act-undo-crash".into(),
                batch_id: "b-undo".into(),
                intake_item_id: Some("item-mv".into()),
                intent: ActionIntent::UndoMoveArchive,
                source_ref: move_out.replica.location_uri.clone(),
                source_identity: Some(move_snap.identity.clone()),
                expected_byte_len: Some(move_bytes.len() as i64),
                staging_uri: None,
                target_uri: canonical_local_uri(&restored_move).unwrap(),
                resource_id: Some("res-mv".into()),
                version_id: Some("ver-mv".into()),
                replica_id: Some("rep-mv".into()),
                compensates_action_id: Some("act-mv-base".into()),
                created_at: 10,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-undo-crash".into(),
                approved_staging_root: None,
                staging_file_name: None,
                staging_identity: None,
                source_mtime_token: Some(move_snap.mtime_token as i64),
                target_identity: None,
                intended_resource_id: None,
                intended_version_id: None,
                intended_replica_id: None,
                intended_decision_id: None,
                intended_project_id: None,
                intended_canonical_name: None,
                intended_category: None,
                intended_sensitivity: None,
                intended_parent_version_id: None,
                intended_version_label: None,
                intended_artifact_version_ref: None,
                undo_target_replica_id: Some("rep-mv".into()),
                undo_target_version_id: Some("ver-mv".into()),
                undo_target_resource_id: Some("res-mv".into()),
                undo_decision_id: Some("dec-undo-resumed".into()),
                undo_return_decision_id: Some("dec-pend-resumed".into()),
            })
            .unwrap();
        for (stg, sha_opt) in [
            (ActionStage::Verifying, Some(move_sha)),
            (ActionStage::Committing, None),
        ] {
            files
                .advance_action(&ActionProgressUpdate {
                    id: "act-undo-crash".into(),
                    stage: stg,
                    staging_uri: None,
                    final_sha256: sha_opt,
                    bytes_copied: Some(move_bytes.len() as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: None,
                    updated_at: 11,
                })
                .unwrap();
        }

        let rec = files.reconcile_incomplete_actions(30).unwrap();
        assert_eq!(rec.backfilled_committed, 2);

        // Verify exact restricted sensitivity, project, and lineage preserved!
        let rec_res = files.get_resource("res-priv").unwrap().unwrap();
        assert_eq!(rec_res.sensitivity, SensitivityClass::LocalRestricted);
        assert_eq!(rec_res.project_id.as_deref(), Some("proj-north"));
        let rec_ver = files.get_version("ver-priv-2").unwrap().unwrap();
        assert_eq!(rec_ver.parent_version_id.as_deref(), Some("ver-priv-1"));
        assert_eq!(
            rec_ver.artifact_version_ref.as_deref(),
            Some("artifact://priv/v2")
        );

        // Verify undo resumed cleanly (replica Revoked, Undone appended, NOT Filed!).
        assert_eq!(
            files.get_replica("rep-mv").unwrap().unwrap().availability,
            ReplicaAvailability::Revoked
        );
        let decs = files.list_decisions_for_item("item-mv").unwrap();
        assert!(decs
            .iter()
            .any(|d| d.id == "dec-undo-resumed" && d.decision_kind == DecisionKind::Undone));
        assert!(decs.iter().any(
            |d| d.id == "dec-pend-resumed" && d.decision_kind == DecisionKind::ReturnedPending
        ));
    }

    #[test]
    fn p1_03_06_dual_state_pauses_and_replay_mismatch_conflicts() {
        let (tmp, mut files) = setup_intake();
        let staging_dir = tmp.path().join("staging");
        let archive_dir = tmp.path().join("archive");
        let src_dir = tmp.path().join("src");
        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();

        let bytes = b"identical-content";
        let sha = digest(bytes);
        let src = src_dir.join("dup.dwg");
        let target = archive_dir.join("dup.dwg");
        std::fs::write(&src, bytes).unwrap();
        std::fs::write(&target, bytes).unwrap();
        let stg_name = kernel_staging_file_name("act-dual").unwrap();
        let stage = staging_dir.join(&stg_name);
        std::fs::write(&stage, bytes).unwrap();
        let stg_snap = inspect_source_file(&stage).unwrap();

        files
            .plan_action(&NewActionPlan {
                id: "act-dual".into(),
                batch_id: "b-dual".into(),
                intake_item_id: None,
                intent: ActionIntent::CopyArchive,
                source_ref: canonical_local_uri(&src).unwrap(),
                source_identity: None,
                expected_byte_len: Some(bytes.len() as i64),
                staging_uri: Some(canonical_local_uri(&stage).unwrap()),
                target_uri: canonical_local_uri(&target).unwrap(),
                resource_id: None,
                version_id: None,
                replica_id: None,
                compensates_action_id: None,
                created_at: 1,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-dual".into(),
                approved_staging_root: Some(
                    canonical_local_uri(&std::fs::canonicalize(&staging_dir).unwrap()).unwrap(),
                ),
                staging_file_name: Some(stg_name),
                staging_identity: Some(stg_snap.identity),
                source_mtime_token: None,
                target_identity: None,
                intended_resource_id: Some("r-dual".into()),
                intended_version_id: Some("v-dual".into()),
                intended_replica_id: Some("rep-dual".into()),
                intended_decision_id: Some("dec-dual".into()),
                intended_project_id: Some("p1".into()),
                intended_canonical_name: Some("dup.dwg".into()),
                intended_category: Some("cad".into()),
                intended_sensitivity: Some(SensitivityClass::LocalStandard),
                intended_parent_version_id: None,
                intended_version_label: None,
                intended_artifact_version_ref: None,
                undo_target_replica_id: None,
                undo_target_version_id: None,
                undo_target_resource_id: None,
                undo_decision_id: None,
                undo_return_decision_id: None,
            })
            .unwrap();
        for stg in [
            ActionStage::Staging,
            ActionStage::Verifying,
            ActionStage::Committing,
        ] {
            files
                .advance_action(&ActionProgressUpdate {
                    id: "act-dual".into(),
                    stage: stg,
                    staging_uri: None,
                    final_sha256: if stg == ActionStage::Verifying {
                        Some(sha.clone())
                    } else {
                        None
                    },
                    bytes_copied: Some(bytes.len() as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: None,
                    updated_at: 2,
                })
                .unwrap();
        }

        let rec = files.reconcile_incomplete_actions(5).unwrap();
        assert_eq!(rec.conflict_paused, 1);
        assert_eq!(rec.backfilled_committed, 0);
        let act = files.get_action("act-dual").unwrap().unwrap();
        assert_eq!(act.stage, ActionStage::ConflictPaused);
        assert_eq!(act.failure_code.as_deref(), Some("AMBIGUOUS_DUAL_STATE"));
    }

    #[test]
    fn round2_handle_delete_refusal_missing_mtime_undo_preflight_and_undo_copy_recovery() {
        let (tmp, mut files) = setup_intake();
        let staging_dir = tmp.path().join("staging");
        let archive_dir = tmp.path().join("archive");
        let src_dir = tmp.path().join("src");
        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();

        // 1. P0-01 handle-bound remove refuses when file identity differs, keeping replacement intact.
        let orig = staging_dir.join("handle_target.part");
        std::fs::write(&orig, b"first").unwrap();
        let orig_snap = inspect_source_file(&orig).unwrap();
        std::fs::remove_file(&orig).unwrap();
        std::fs::write(&orig, b"replacement-payload").unwrap();
        let _rep_snap = inspect_source_file(&orig).unwrap();
        assert_eq!(
            fs_ops::remove_verified_owned_file(&orig, &orig_snap.identity),
            Err(IntakeError::Conflict)
        );
        assert_eq!(std::fs::read(&orig).unwrap(), b"replacement-payload");

        // 2. P1-02 undo decision collision fails BEFORE touching archived file.
        let mv_src = archive_dir.join("mv_preflight.dwg");
        let mv_bytes = b"mv-preflight-bytes";
        std::fs::write(&mv_src, mv_bytes).unwrap();
        let mv_dest = archive_dir.join("mv_preflight_archived.dwg");
        files
            .record(&IntakeItem {
                id: "it-mvp".into(),
                batch_id: "b-mvp".into(),
                source_ref: canonical_local_uri(&mv_src).unwrap(),
                file_name: "mv_preflight.dwg".into(),
                content_sha256: digest(mv_bytes),
                byte_len: mv_bytes.len() as i64,
                received_at: 1,
                project: ProjectChoice::Manual("proj-n".into()),
            })
            .unwrap();
        let mv_out = files
            .fast_move_archive_file(&FastMoveArchiveRequest {
                action_id: "act-mvp".into(),
                batch_id: "b-mvp".into(),
                intake_item_id: Some("it-mvp".into()),
                managed_unsorted_root: Some(archive_dir.clone()),
                source_path: mv_src.clone(),
                target_path: mv_dest.clone(),
                project_id: Some("proj-n".into()),
                resource_id: "res-mvp".into(),
                version_id: "ver-mvp".into(),
                replica_id: "rep-mvp".into(),
                decision_id: "dec-mvp".into(),
                canonical_name: "mv_preflight.dwg".into(),
                category: "cad".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: None,
                version_label: None,
                artifact_version_ref: None,
                timestamp: 2,
            })
            .unwrap();
        assert!(mv_dest.exists());
        assert!(!mv_src.exists());
        // Identical decision_id & return_pending_decision_id rejected BEFORE rename!
        let err_dup_dec = files
            .undo_archive_action(&UndoArchiveRequest {
                undo_action_id: "undo-dup-dec".into(),
                batch_id: "ub".into(),
                target_action_id: mv_out.journal.id.clone(),
                decision_id: "same-dec".into(),
                return_pending_decision_id: Some("same-dec".into()),
                restore_to_alternate_path: None,
                timestamp: 3,
            })
            .err();
        assert_eq!(err_dup_dec, Some(IntakeError::Conflict));
        assert!(mv_dest.exists());
        assert!(!mv_src.exists());

        // Pre-existing decision_id rejected BEFORE rename!
        let err_occupied_dec = files
            .undo_archive_action(&UndoArchiveRequest {
                undo_action_id: "undo-occ-dec".into(),
                batch_id: "ub".into(),
                target_action_id: mv_out.journal.id,
                decision_id: "dec-mvp".into(),
                return_pending_decision_id: None,
                restore_to_alternate_path: None,
                timestamp: 4,
            })
            .err();
        assert_eq!(err_occupied_dec, Some(IntakeError::Conflict));
        assert!(mv_dest.exists());

        // 3. Fast-move recovery missing source_mtime_token pauses as MISSING_ARCHIVE_INTENT,
        //    AND a subsequent interrupted UndoCopyArchive still completes in the same run!
        let nomtime_src = src_dir.join("nomtime_src.dat");
        let nomtime_dst = archive_dir.join("nomtime_dst.dat");
        let nm_bytes = b"nomtime-move-bytes";
        std::fs::write(&nomtime_dst, nm_bytes).unwrap();
        let nm_snap = inspect_source_file(&nomtime_dst).unwrap();
        let nm_sha = digest(nm_bytes);
        files
            .plan_action(&NewActionPlan {
                id: "act-no-mtime".into(),
                batch_id: "b-rec2".into(),
                intake_item_id: None,
                intent: ActionIntent::FastMoveArchive,
                source_ref: canonical_local_uri(&nomtime_src).unwrap(),
                source_identity: Some(nm_snap.identity),
                expected_byte_len: Some(nm_bytes.len() as i64),
                staging_uri: None,
                target_uri: canonical_local_uri(&nomtime_dst).unwrap(),
                resource_id: None,
                version_id: None,
                replica_id: None,
                compensates_action_id: None,
                created_at: 10,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-no-mtime".into(),
                approved_staging_root: None,
                staging_file_name: None,
                staging_identity: None,
                source_mtime_token: None, // missing mtime!
                target_identity: None,
                intended_resource_id: Some("r-nm".into()),
                intended_version_id: Some("v-nm".into()),
                intended_replica_id: Some("rep-nm".into()),
                intended_decision_id: Some("dec-nm".into()),
                intended_project_id: Some("proj-n".into()),
                intended_canonical_name: Some("nomtime_dst.dat".into()),
                intended_category: Some("cad".into()),
                intended_sensitivity: Some(SensitivityClass::LocalStandard),
                intended_parent_version_id: None,
                intended_version_label: None,
                intended_artifact_version_ref: None,
                undo_target_replica_id: None,
                undo_target_version_id: None,
                undo_target_resource_id: None,
                undo_decision_id: None,
                undo_return_decision_id: None,
            })
            .unwrap();
        for (stg, s) in [
            (ActionStage::Verifying, Some(nm_sha)),
            (ActionStage::Committing, None),
        ] {
            files
                .advance_action(&ActionProgressUpdate {
                    id: "act-no-mtime".into(),
                    stage: stg,
                    staging_uri: None,
                    final_sha256: s,
                    bytes_copied: Some(nm_bytes.len() as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: None,
                    updated_at: 11,
                })
                .unwrap();
        }

        // Seed an interrupted UndoCopyArchive in Committing that CAN finish cleanly.
        let copy_src = src_dir.join("copy_src.dat");
        let copy_dst = archive_dir.join("copy_dst.dat");
        std::fs::write(&copy_src, b"copy-undo-data").unwrap();
        files
            .record(&IntakeItem {
                id: "it-cp".into(),
                batch_id: "b-cp".into(),
                source_ref: canonical_local_uri(&copy_src).unwrap(),
                file_name: "copy_src.dat".into(),
                content_sha256: digest(b"copy-undo-data"),
                byte_len: 14,
                received_at: 11,
                project: ProjectChoice::Manual("proj-n".into()),
            })
            .unwrap();
        let cp_out = files
            .copy_archive_file(
                &CopyArchiveRequest {
                    action_id: "act-cp-base".into(),
                    batch_id: "b-cp".into(),
                    intake_item_id: Some("it-cp".into()),
                    source_path: copy_src.clone(),
                    staging_dir: staging_dir.clone(),
                    target_path: copy_dst,
                    project_id: Some("proj-n".into()),
                    resource_id: "res-cp".into(),
                    version_id: "ver-cp".into(),
                    replica_id: "rep-cp".into(),
                    decision_id: "dec-cp".into(),
                    canonical_name: "copy_src.dat".into(),
                    category: "other".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 12,
                    available_space_override: None,
                },
                None,
                |_| {},
            )
            .unwrap();
        files
            .plan_action(&NewActionPlan {
                id: "act-undo-cp-crash".into(),
                batch_id: "b-ucp".into(),
                intake_item_id: Some("it-cp".into()),
                intent: ActionIntent::UndoCopyArchive,
                source_ref: cp_out.replica.location_uri.clone(),
                source_identity: None,
                expected_byte_len: Some(14),
                staging_uri: None,
                target_uri: canonical_local_uri(&copy_src).unwrap(),
                resource_id: Some("res-cp".into()),
                version_id: Some("ver-cp".into()),
                replica_id: Some("rep-cp".into()),
                compensates_action_id: Some("act-cp-base".into()),
                created_at: 13,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-undo-cp-crash".into(),
                approved_staging_root: None,
                staging_file_name: None,
                staging_identity: None,
                source_mtime_token: None,
                target_identity: None,
                intended_resource_id: None,
                intended_version_id: None,
                intended_replica_id: None,
                intended_decision_id: None,
                intended_project_id: None,
                intended_canonical_name: None,
                intended_category: None,
                intended_sensitivity: None,
                intended_parent_version_id: None,
                intended_version_label: None,
                intended_artifact_version_ref: None,
                undo_target_replica_id: Some("rep-cp".into()),
                undo_target_version_id: Some("ver-cp".into()),
                undo_target_resource_id: Some("res-cp".into()),
                undo_decision_id: Some("dec-ucp-resumed".into()),
                undo_return_decision_id: None,
            })
            .unwrap();
        for (stg, s) in [
            (ActionStage::Verifying, cp_out.journal.final_sha256.clone()),
            (ActionStage::Committing, None),
        ] {
            files
                .advance_action(&ActionProgressUpdate {
                    id: "act-undo-cp-crash".into(),
                    stage: stg,
                    staging_uri: None,
                    final_sha256: s,
                    bytes_copied: Some(14),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: None,
                    updated_at: 14,
                })
                .unwrap();
        }

        let rec = files.reconcile_incomplete_actions(20).unwrap();
        assert_eq!(rec.conflict_paused, 1);
        assert_eq!(rec.backfilled_committed, 1);
        assert_eq!(
            files
                .get_action("act-no-mtime")
                .unwrap()
                .unwrap()
                .failure_code
                .as_deref(),
            Some("MISSING_ARCHIVE_INTENT")
        );
        assert_eq!(
            files.get_replica("rep-cp").unwrap().unwrap().availability,
            ReplicaAvailability::Revoked
        );
        assert_eq!(
            files
                .get_action("act-undo-cp-crash")
                .unwrap()
                .unwrap()
                .stage,
            ActionStage::Committed
        );
    }

    #[test]
    fn round3_mtime_undo_guard_double_undo_cancel_item_binding_and_persistent_undo() {
        use std::sync::atomic::AtomicBool;
        let (tmp, mut files) = setup_intake();
        let staging_dir = tmp.path().join("staging");
        let archive_dir = tmp.path().join("archive");
        let src_dir = tmp.path().join("src");
        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::create_dir_all(&archive_dir).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();

        // 1. Copy archive + persistent undo listing + double-undo rejection.
        let copy_src = src_dir.join("L711_facade.dwg");
        let copy_bytes = b"facade-copy-payload";
        std::fs::write(&copy_src, copy_bytes).unwrap();
        let copy_sha = digest(copy_bytes);
        files
            .record(&IntakeItem {
                id: "item-cp-1".into(),
                batch_id: "b-r3".into(),
                source_ref: canonical_local_uri(&copy_src).unwrap(),
                file_name: "L711_facade.dwg".into(),
                content_sha256: copy_sha.clone(),
                byte_len: copy_bytes.len() as i64,
                received_at: 1,
                project: ProjectChoice::Manual("proj-north".into()),
            })
            .unwrap();
        let cp_out = files
            .copy_archive_file(
                &CopyArchiveRequest {
                    action_id: "act-r3-cp".into(),
                    batch_id: "b-r3".into(),
                    intake_item_id: Some("item-cp-1".into()),
                    source_path: copy_src.clone(),
                    staging_dir: staging_dir.clone(),
                    target_path: archive_dir.join("L711_facade.dwg"),
                    project_id: Some("proj-north".into()),
                    resource_id: "res-r3-cp".into(),
                    version_id: "ver-r3-cp".into(),
                    replica_id: "rep-r3-cp".into(),
                    decision_id: "dec-r3-cp".into(),
                    canonical_name: "L711_facade.dwg".into(),
                    category: "cad".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 2,
                    available_space_override: None,
                },
                None,
                |_| {},
            )
            .unwrap();
        assert_eq!(cp_out.replica.availability, ReplicaAvailability::Available);

        // Search hit & persisted recent list expose act-r3-cp after reopen.
        let undoable_before = files
            .list_recent_undoable_actions(&["proj-north".into()], 10)
            .unwrap();
        assert_eq!(undoable_before.len(), 1);
        assert_eq!(undoable_before[0].action_id, "act-r3-cp");
        let search_before = files
            .search_resources(&ResourceSearchQuery {
                query: "L711_facade".into(),
                authorized_projects: vec!["proj-north".into()],
                limit: 10,
            })
            .unwrap();
        assert_eq!(
            search_before.hits[0].archive_action_id.as_deref(),
            Some("act-r3-cp")
        );

        // Undo once -> succeeds and leaves undoable lists empty.
        files
            .undo_archive_action(&UndoArchiveRequest {
                undo_action_id: "undo-r3-1".into(),
                batch_id: "ub-r3".into(),
                target_action_id: "act-r3-cp".into(),
                decision_id: "dec-u1".into(),
                return_pending_decision_id: None,
                restore_to_alternate_path: None,
                timestamp: 3,
            })
            .unwrap();
        assert!(files
            .list_recent_undoable_actions(&["proj-north".into()], 10)
            .unwrap()
            .is_empty());
        let search_after = files
            .search_resources(&ResourceSearchQuery {
                query: "L711_facade".into(),
                authorized_projects: vec!["proj-north".into()],
                limit: 10,
            })
            .unwrap();
        assert!(search_after.hits[0].archive_action_id.is_none());

        // Second undo with fresh action & decision IDs MUST fail with Conflict and not append another decision.
        let dec_count_before: i64 = files
            .db
            .query_row(
                "SELECT COUNT(*) FROM intake_decisions WHERE intake_item_id='item-cp-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let dup_err = files
            .undo_archive_action(&UndoArchiveRequest {
                undo_action_id: "undo-r3-2".into(),
                batch_id: "ub-r3".into(),
                target_action_id: "act-r3-cp".into(),
                decision_id: "dec-u2".into(),
                return_pending_decision_id: None,
                restore_to_alternate_path: None,
                timestamp: 4,
            })
            .err();
        assert_eq!(dup_err, Some(IntakeError::Conflict));
        let dec_count_after: i64 = files
            .db
            .query_row(
                "SELECT COUNT(*) FROM intake_decisions WHERE intake_item_id='item-cp-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(dec_count_after, dec_count_before);

        // 2. Replacing staged source bytes before commit MUST fail with SourceChanged on Copy & FastMove.
        let tampered_src = archive_dir.join("tampered.dwg");
        let orig_bytes = b"original-10";
        std::fs::write(&tampered_src, orig_bytes).unwrap();
        files
            .record(&IntakeItem {
                id: "item-tamp".into(),
                batch_id: "b-tamp".into(),
                source_ref: canonical_local_uri(&tampered_src).unwrap(),
                file_name: "tampered.dwg".into(),
                content_sha256: digest(orig_bytes),
                byte_len: orig_bytes.len() as i64,
                received_at: 5,
                project: ProjectChoice::Manual("proj-north".into()),
            })
            .unwrap();
        std::fs::write(&tampered_src, b"modified-10").unwrap(); // Same length, different bytes!
        let err_copy_tamp = files
            .copy_archive_file(
                &CopyArchiveRequest {
                    action_id: "act-tamp-cp".into(),
                    batch_id: "b-tamp".into(),
                    intake_item_id: Some("item-tamp".into()),
                    source_path: tampered_src.clone(),
                    staging_dir: staging_dir.clone(),
                    target_path: archive_dir.join("tampered_dest.dwg"),
                    project_id: Some("proj-north".into()),
                    resource_id: "res-tamp".into(),
                    version_id: "ver-tamp".into(),
                    replica_id: "rep-tamp".into(),
                    decision_id: "dec-tamp".into(),
                    canonical_name: "tampered.dwg".into(),
                    category: "cad".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 6,
                    available_space_override: None,
                },
                None,
                |_| {},
            )
            .err();
        assert_eq!(err_copy_tamp, Some(IntakeError::SourceChanged));
        assert!(!archive_dir.join("tampered_dest.dwg").exists());

        // 3. Fast-move cancellation aborts before moving source.
        let fm_src = archive_dir.join("fm_cancel.dwg");
        let fm_bytes = b"fast-move-cancel-bytes";
        std::fs::write(&fm_src, fm_bytes).unwrap();
        let cancel = AtomicBool::new(true);
        let err_fm_cancel = files
            .fast_move_archive_file_cancellable(
                &FastMoveArchiveRequest {
                    action_id: "act-fm-cancel".into(),
                    batch_id: "b-fm-cancel".into(),
                    intake_item_id: None,
                    managed_unsorted_root: Some(archive_dir.clone()),
                    source_path: fm_src.clone(),
                    target_path: archive_dir.join("fm_cancel_dest.dwg"),
                    project_id: Some("proj-north".into()),
                    resource_id: "res-fmc".into(),
                    version_id: "ver-fmc".into(),
                    replica_id: "rep-fmc".into(),
                    decision_id: "dec-fmc".into(),
                    canonical_name: "fm_cancel.dwg".into(),
                    category: "cad".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 7,
                },
                Some(&cancel),
            )
            .err();
        assert_eq!(err_fm_cancel, Some(IntakeError::Cancelled));
        assert!(fm_src.exists());
        assert!(!archive_dir.join("fm_cancel_dest.dwg").exists());

        // 4. UndoMoveArchive Committing without source_mtime_token pauses cleanly.
        std::fs::write(&fm_src, fm_bytes).unwrap();
        let fm_out = files
            .fast_move_archive_file(&FastMoveArchiveRequest {
                action_id: "act-fm-ok".into(),
                batch_id: "b-fm-ok".into(),
                intake_item_id: None,
                managed_unsorted_root: Some(archive_dir.clone()),
                source_path: fm_src.clone(),
                target_path: archive_dir.join("fm_ok_dest.dwg"),
                project_id: Some("proj-north".into()),
                resource_id: "res-fmo".into(),
                version_id: "ver-fmo".into(),
                replica_id: "rep-fmo".into(),
                decision_id: "dec-fmo".into(),
                canonical_name: "fm_cancel.dwg".into(),
                category: "cad".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: None,
                version_label: None,
                artifact_version_ref: None,
                timestamp: 8,
            })
            .unwrap();
        // Simulate interrupted move-undo missing source_mtime_token in intent.
        std::fs::write(&fm_src, fm_bytes).unwrap();
        let restored_snap = inspect_source_file(&fm_src).unwrap();
        let _ = std::fs::remove_file(archive_dir.join("fm_ok_dest.dwg"));
        files
            .plan_action(&NewActionPlan {
                id: "act-undo-nomtime".into(),
                batch_id: "ub-nomtime".into(),
                intake_item_id: None,
                intent: ActionIntent::UndoMoveArchive,
                source_ref: fm_out.replica.location_uri.clone(),
                source_identity: Some(restored_snap.identity),
                expected_byte_len: Some(fm_bytes.len() as i64),
                staging_uri: None,
                target_uri: canonical_local_uri(&fm_src).unwrap(),
                resource_id: Some("res-fmo".into()),
                version_id: Some("ver-fmo".into()),
                replica_id: Some("rep-fmo".into()),
                compensates_action_id: Some("act-fm-ok".into()),
                created_at: 9,
            })
            .unwrap();
        files
            .write_test_intent(&ActionExecutionIntent {
                action_id: "act-undo-nomtime".into(),
                approved_staging_root: None,
                staging_file_name: None,
                staging_identity: None,
                source_mtime_token: None,
                target_identity: None,
                intended_resource_id: None,
                intended_version_id: None,
                intended_replica_id: None,
                intended_decision_id: None,
                intended_project_id: None,
                intended_canonical_name: None,
                intended_category: None,
                intended_sensitivity: None,
                intended_parent_version_id: None,
                intended_version_label: None,
                intended_artifact_version_ref: None,
                undo_target_replica_id: Some("rep-fmo".into()),
                undo_target_version_id: Some("ver-fmo".into()),
                undo_target_resource_id: Some("res-fmo".into()),
                undo_decision_id: Some("dec-u-nomtime".into()),
                undo_return_decision_id: None,
            })
            .unwrap();
        for (stg, s) in [
            (ActionStage::Verifying, Some(digest(fm_bytes))),
            (ActionStage::Committing, None),
        ] {
            files
                .advance_action(&ActionProgressUpdate {
                    id: "act-undo-nomtime".into(),
                    stage: stg,
                    staging_uri: None,
                    final_sha256: s,
                    bytes_copied: Some(fm_bytes.len() as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: None,
                    updated_at: 10,
                })
                .unwrap();
        }
        let rec = files.reconcile_incomplete_actions(11).unwrap();
        assert_eq!(rec.conflict_paused, 1);
        assert_eq!(
            files
                .get_action("act-undo-nomtime")
                .unwrap()
                .unwrap()
                .failure_code
                .as_deref(),
            Some("UNDO_MISSING_MTIME")
        );

        // 5. Unassigned archive stays visible in owner-local recent undo list, and paused undo cannot resume after another undo commits.
        let un_src = src_dir.join("unassigned_local.dwg");
        let un_bytes = b"unassigned-archive-bytes";
        std::fs::write(&un_src, un_bytes).unwrap();
        files
            .copy_archive_file(
                &CopyArchiveRequest {
                    action_id: "act-un-cp".into(),
                    batch_id: "b-un".into(),
                    intake_item_id: None,
                    source_path: un_src.clone(),
                    staging_dir: staging_dir.clone(),
                    target_path: archive_dir.join("unassigned_local.dwg"),
                    project_id: None,
                    resource_id: "res-un".into(),
                    version_id: "ver-un".into(),
                    replica_id: "rep-un".into(),
                    decision_id: "dec-un".into(),
                    canonical_name: "unassigned_local.dwg".into(),
                    category: "cad".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 12,
                    available_space_override: None,
                },
                None,
                |_| {},
            )
            .unwrap();
        let undoable_with_unassigned = files.list_recent_undoable_actions(&[], 10).unwrap();
        assert_eq!(undoable_with_unassigned.len(), 1);
        assert_eq!(undoable_with_unassigned[0].action_id, "act-un-cp");

        // Create a paused undo, then commit a second undo, then verify resuming the paused undo fails with Conflict.
        let paused_undo = files
            .plan_action(&NewActionPlan {
                id: "act-un-paused".into(),
                batch_id: "b-unp".into(),
                intake_item_id: None,
                intent: ActionIntent::UndoCopyArchive,
                source_ref: canonical_local_uri(&archive_dir.join("unassigned_local.dwg")).unwrap(),
                source_identity: None,
                expected_byte_len: Some(un_bytes.len() as i64),
                staging_uri: None,
                target_uri: canonical_local_uri(&un_src).unwrap(),
                resource_id: Some("res-un".into()),
                version_id: Some("ver-un".into()),
                replica_id: Some("rep-un".into()),
                compensates_action_id: Some("act-un-cp".into()),
                created_at: 13,
            })
            .unwrap();
        assert_eq!(paused_undo.id, "act-un-paused");
        files
            .advance_action(&ActionProgressUpdate {
                id: "act-un-paused".into(),
                stage: ActionStage::ConflictPaused,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("PAUSED".into()),
                updated_at: 14,
            })
            .unwrap();
        files
            .undo_archive_action(&UndoArchiveRequest {
                undo_action_id: "act-un-done".into(),
                batch_id: "b-und".into(),
                target_action_id: "act-un-cp".into(),
                decision_id: "dec-und".into(),
                return_pending_decision_id: None,
                restore_to_alternate_path: None,
                timestamp: 15,
            })
            .unwrap();
        let resume_err = files
            .advance_action(&ActionProgressUpdate {
                id: "act-un-paused".into(),
                stage: ActionStage::Verifying,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 16,
            })
            .err();
        assert_eq!(resume_err, Some(IntakeError::Conflict));
    }
}
