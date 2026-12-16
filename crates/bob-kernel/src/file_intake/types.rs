//! Private file-intake data types and validators.
//! Metadata structs deliberately omit `Debug` and `Serialize` to prevent
//! accidental exposure via logs, telemetry, or sync payloads.

use super::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastMoveIneligibleReason {
    NotConfigured,
    OutsideManagedUnsorted,
    CrossVolume,
    HardLinkOrReparse,
    SyncedOrCloudDirectory,
    SourceChanged,
    TargetExists,
    UnsupportedPlatform,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum IntakeError {
    #[error("private intake storage unavailable")]
    Storage,
    #[error("private intake directory or database is a symlink or reparse point")]
    ReparseOrLinkDirectory,
    #[error("source or target directory is managed by sync or cloud placeholder")]
    SyncedOrCloudDirectory,
    #[error("private intake identity or schema mismatch")]
    WrongDatabase,
    #[error("private intake database version is unsupported by this client")]
    UnsupportedVersion,
    #[error("invalid intake metadata")]
    Invalid,
    #[error("intake identity reused with different metadata")]
    Conflict,
    #[error("intake record not found")]
    NotFound,
    #[error("invalid intake action state transition")]
    InvalidTransition,
    #[error("target file already exists; overwrite refused")]
    TargetExists,
    #[error("insufficient free disk space for file operation")]
    InsufficientSpace,
    #[error("source file changed before commit")]
    SourceChanged,
    #[error("file operation cancelled by user")]
    Cancelled,
    #[error("file checksum verification failed")]
    ChecksumMismatch,
    #[error("fast move ineligible: {0:?}")]
    FastMoveIneligible(FastMoveIneligibleReason),
}

impl From<rusqlite::Error> for IntakeError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

/// Project selection never grants read, export, inference or file-move rights.
#[derive(Clone, PartialEq, Eq)]
pub enum ProjectChoice {
    Unassigned,
    Conflict,
    Manual(String),
}

/// Trusted local metadata only. Never derive Serialize or Debug for this type.
#[derive(Clone, PartialEq, Eq)]
pub struct IntakeItem {
    pub id: String,
    pub batch_id: String,
    pub source_ref: String,
    pub file_name: String,
    pub content_sha256: String,
    pub byte_len: i64,
    pub received_at: i64,
    pub project: ProjectChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receipt {
    Recorded,
    Replay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensitivityClass {
    Unclassified,
    LocalRestricted,
    LocalStandard,
    ConfirmedTable,
}

impl SensitivityClass {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Unclassified => "unclassified",
            Self::LocalRestricted => "local_restricted",
            Self::LocalStandard => "local_standard",
            Self::ConfirmedTable => "confirmed_table",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "unclassified" => Ok(Self::Unclassified),
            "local_restricted" => Ok(Self::LocalRestricted),
            "local_standard" => Ok(Self::LocalStandard),
            "confirmed_table" => Ok(Self::ConfirmedTable),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewResource {
    pub id: String,
    pub project_id: Option<String>,
    pub canonical_name: String,
    pub category: String,
    pub sensitivity: SensitivityClass,
    pub created_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ResourceRecord {
    pub id: String,
    pub owner_instance: String,
    pub revision: i64,
    pub project_id: Option<String>,
    pub canonical_name: String,
    pub category: String,
    pub sensitivity: SensitivityClass,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewResourceVersion {
    pub id: String,
    pub resource_id: String,
    pub parent_version_id: Option<String>,
    pub version_label: Option<String>,
    pub content_sha256: String,
    pub byte_len: i64,
    pub artifact_version_ref: Option<String>,
    pub created_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ResourceVersion {
    pub id: String,
    pub resource_id: String,
    pub parent_version_id: Option<String>,
    pub version_label: Option<String>,
    pub content_sha256: String,
    pub byte_len: i64,
    pub artifact_version_ref: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaAdapter {
    LocalFs,
    ManagedUnsorted,
}

impl ReplicaAdapter {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::LocalFs => "local_fs",
            Self::ManagedUnsorted => "managed_unsorted",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "local_fs" => Ok(Self::LocalFs),
            "managed_unsorted" => Ok(Self::ManagedUnsorted),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaKind {
    Exact,
    DerivedPreview,
    DerivedSanitized,
}

impl ReplicaKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::DerivedPreview => "derived_preview",
            Self::DerivedSanitized => "derived_sanitized",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "exact" => Ok(Self::Exact),
            "derived_preview" => Ok(Self::DerivedPreview),
            "derived_sanitized" => Ok(Self::DerivedSanitized),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaAvailability {
    Available,
    Pending,
    Missing,
    Revoked,
    Conflict,
}

impl ReplicaAvailability {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Pending => "pending",
            Self::Missing => "missing",
            Self::Revoked => "revoked",
            Self::Conflict => "conflict",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "available" => Ok(Self::Available),
            "pending" => Ok(Self::Pending),
            "missing" => Ok(Self::Missing),
            "revoked" => Ok(Self::Revoked),
            "conflict" => Ok(Self::Conflict),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMethod {
    StreamSha256,
    RehashFull,
    StatAndHash,
}

impl VerifyMethod {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::StreamSha256 => "stream_sha256",
            Self::RehashFull => "rehash_full",
            Self::StatAndHash => "stat_and_hash",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "stream_sha256" => Ok(Self::StreamSha256),
            "rehash_full" => Ok(Self::RehashFull),
            "stat_and_hash" => Ok(Self::StatAndHash),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewVersionReplica {
    pub id: String,
    pub version_id: String,
    pub adapter: ReplicaAdapter,
    pub location_uri: String,
    pub replica_kind: ReplicaKind,
    pub derived_from_replica_id: Option<String>,
    pub availability: ReplicaAvailability,
    pub verified_sha256: Option<String>,
    pub verify_method: Option<VerifyMethod>,
    pub verified_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct VersionReplica {
    pub id: String,
    pub version_id: String,
    pub adapter: ReplicaAdapter,
    pub location_uri: String,
    pub replica_kind: ReplicaKind,
    pub derived_from_replica_id: Option<String>,
    pub availability: ReplicaAvailability,
    pub verified_sha256: Option<String>,
    pub verify_method: Option<VerifyMethod>,
    pub verified_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionKind {
    AssignProject,
    BindVersion,
    Filed,
    ReturnedPending,
    Undone,
}

impl DecisionKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::AssignProject => "assign_project",
            Self::BindVersion => "bind_version",
            Self::Filed => "filed",
            Self::ReturnedPending => "returned_pending",
            Self::Undone => "undone",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "assign_project" => Ok(Self::AssignProject),
            "bind_version" => Ok(Self::BindVersion),
            "filed" => Ok(Self::Filed),
            "returned_pending" => Ok(Self::ReturnedPending),
            "undone" => Ok(Self::Undone),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewIntakeDecision {
    pub id: String,
    pub intake_item_id: String,
    pub decision_kind: DecisionKind,
    pub project_id: Option<String>,
    pub resource_id: Option<String>,
    pub version_id: Option<String>,
    pub replica_id: Option<String>,
    pub journal_id: Option<String>,
    pub decided_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct IntakeDecision {
    pub id: String,
    pub intake_item_id: String,
    pub seq: i64,
    pub decision_kind: DecisionKind,
    pub project_id: Option<String>,
    pub resource_id: Option<String>,
    pub version_id: Option<String>,
    pub replica_id: Option<String>,
    pub journal_id: Option<String>,
    pub decided_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionIntent {
    CopyArchive,
    FastMoveArchive,
    UndoCopyArchive,
    UndoMoveArchive,
}

impl ActionIntent {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::CopyArchive => "copy_archive",
            Self::FastMoveArchive => "fast_move_archive",
            Self::UndoCopyArchive => "undo_copy_archive",
            Self::UndoMoveArchive => "undo_move_archive",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "copy_archive" => Ok(Self::CopyArchive),
            "fast_move_archive" => Ok(Self::FastMoveArchive),
            "undo_copy_archive" => Ok(Self::UndoCopyArchive),
            "undo_move_archive" => Ok(Self::UndoMoveArchive),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }

    pub(super) fn is_undo(self) -> bool {
        matches!(self, Self::UndoCopyArchive | Self::UndoMoveArchive)
    }

    pub(super) fn compensated_target_intent(self) -> Option<Self> {
        match self {
            Self::UndoCopyArchive => Some(Self::CopyArchive),
            Self::UndoMoveArchive => Some(Self::FastMoveArchive),
            Self::CopyArchive | Self::FastMoveArchive => None,
        }
    }

    pub(super) fn can_transition(self, from: ActionStage, to: ActionStage) -> bool {
        match from {
            ActionStage::Committed | ActionStage::Cancelled | ActionStage::Failed => false,
            ActionStage::Planned => match self {
                Self::CopyArchive => matches!(
                    to,
                    ActionStage::Staging
                        | ActionStage::ConflictPaused
                        | ActionStage::Cancelled
                        | ActionStage::Failed
                ),
                Self::FastMoveArchive | Self::UndoCopyArchive | Self::UndoMoveArchive => {
                    matches!(
                        to,
                        ActionStage::Verifying
                            | ActionStage::ConflictPaused
                            | ActionStage::Cancelled
                            | ActionStage::Failed
                    )
                }
            },
            ActionStage::Staging => match self {
                Self::CopyArchive => matches!(
                    to,
                    ActionStage::Staging
                        | ActionStage::Verifying
                        | ActionStage::ConflictPaused
                        | ActionStage::Cancelled
                        | ActionStage::Failed
                ),
                _ => false,
            },
            ActionStage::Verifying => matches!(
                to,
                ActionStage::Verifying
                    | ActionStage::Committing
                    | ActionStage::ConflictPaused
                    | ActionStage::Cancelled
                    | ActionStage::Failed
            ),
            ActionStage::Committing => matches!(
                to,
                ActionStage::Committed | ActionStage::ConflictPaused | ActionStage::Failed
            ),
            ActionStage::ConflictPaused => match self {
                Self::CopyArchive => matches!(
                    to,
                    ActionStage::Staging
                        | ActionStage::Verifying
                        | ActionStage::Cancelled
                        | ActionStage::Failed
                ),
                _ => matches!(
                    to,
                    ActionStage::Verifying | ActionStage::Cancelled | ActionStage::Failed
                ),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionStage {
    Planned,
    Staging,
    Verifying,
    Committing,
    Committed,
    Cancelled,
    Failed,
    ConflictPaused,
}

impl ActionStage {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Staging => "staging",
            Self::Verifying => "verifying",
            Self::Committing => "committing",
            Self::Committed => "committed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::ConflictPaused => "conflict_paused",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "planned" => Ok(Self::Planned),
            "staging" => Ok(Self::Staging),
            "verifying" => Ok(Self::Verifying),
            "committing" => Ok(Self::Committing),
            "committed" => Ok(Self::Committed),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            "conflict_paused" => Ok(Self::ConflictPaused),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewActionPlan {
    pub id: String,
    pub batch_id: String,
    pub intake_item_id: Option<String>,
    pub intent: ActionIntent,
    pub source_ref: String,
    pub source_identity: Option<String>,
    pub expected_byte_len: Option<i64>,
    pub staging_uri: Option<String>,
    pub target_uri: String,
    pub resource_id: Option<String>,
    pub version_id: Option<String>,
    pub replica_id: Option<String>,
    pub compensates_action_id: Option<String>,
    pub created_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ActionProgressUpdate {
    pub id: String,
    pub stage: ActionStage,
    pub staging_uri: Option<String>,
    pub final_sha256: Option<String>,
    pub bytes_copied: Option<i64>,
    pub resource_id: Option<String>,
    pub version_id: Option<String>,
    pub replica_id: Option<String>,
    pub failure_code: Option<String>,
    pub updated_at: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ActionJournalEntry {
    pub id: String,
    pub batch_id: String,
    pub intake_item_id: Option<String>,
    pub intent: ActionIntent,
    pub stage: ActionStage,
    pub source_ref: String,
    pub source_identity: Option<String>,
    pub expected_byte_len: Option<i64>,
    pub staging_uri: Option<String>,
    pub target_uri: String,
    pub no_overwrite: bool,
    pub final_sha256: Option<String>,
    pub bytes_copied: i64,
    pub resource_id: Option<String>,
    pub version_id: Option<String>,
    pub replica_id: Option<String>,
    pub compensates_action_id: Option<String>,
    pub failure_code: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleScope {
    User,
    Project,
}

impl RuleScope {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "user" => Ok(Self::User),
            "project" => Ok(Self::Project),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct NewTriageRule {
    pub id: String,
    pub scope: RuleScope,
    pub keyword: String,
    pub project_id: String,
    pub category: String,
    pub suggested_subpath: Option<String>,
    pub hit_count: i64,
    pub timestamp: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TriageRule {
    pub id: String,
    pub scope: RuleScope,
    pub keyword: String,
    pub project_id: String,
    pub category: String,
    pub suggested_subpath: Option<String>,
    pub hit_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

pub(super) fn valid_str(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains('\0')
}

pub(super) fn valid_opt_str(opt: &Option<String>) -> bool {
    opt.as_ref().is_none_or(|s| valid_str(s))
}

pub(super) fn valid_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn valid_opt_sha256(opt: &Option<String>) -> bool {
    opt.as_ref().is_none_or(|s| valid_sha256(s))
}

pub(super) fn require(cond: bool) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(IntakeError::Invalid)
    }
}
