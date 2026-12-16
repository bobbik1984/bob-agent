//! Opt-in, local-only receipt metadata, incremental resource/version/replica
//! catalog, and pre-copy crash-safe action journal. No general Store
//! connection, model, network, file reader, or serialization boundary.

mod migrations;
mod types;

use crate::app::LocalApp;
use crate::outbox::{reject_link, Error as OutboxError};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use std::path::Path;

pub use types::{
    ActionIntent, ActionJournalEntry, ActionProgressUpdate, ActionStage, DecisionKind,
    IntakeDecision, IntakeError, IntakeItem, NewActionPlan, NewIntakeDecision, NewResource,
    NewResourceVersion, NewTriageRule, NewVersionReplica, ProjectChoice, Receipt, ReplicaAdapter,
    ReplicaAvailability, ReplicaKind, ResourceRecord, ResourceVersion, RuleScope, SensitivityClass,
    TriageRule, VerifyMethod, VersionReplica,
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
        let created = Self::read_version(&tx, &input.id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn get_version(&self, id: &str) -> Result<Option<ResourceVersion>> {
        Self::read_version(&self.db, id)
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
            if let (Some(a), Some(b)) = (&input.replica_id, &comp.replica_id) {
                require(a == b)?;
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
