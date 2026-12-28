//! Desktop-only Tauri commands for opt-in `Unsorted` private file intake (`WP-U1-B3`).
//! Strictly isolated from `app_bootstrap`, `attachment-upload.mjs`, and `remote-home`.

use crate::portable::BobPortablePath;
use bob_kernel::file_intake::{
    canonical_local_uri, hash_file_streaming, inspect_source_file, local_path_from_uri,
    validate_local_managed_dir, ActionIntent, ActionStage, CopyArchiveRequest,
    FastMoveArchiveRequest, FastMoveIneligibleReason, FileIntake, IntakeError, IntakeItem,
    LocalClassifyInput, NewTriageRule, ProjectChoice, ReconcileReport, ReplicaAvailability,
    ResourceSearchQuery, RuleScope, SensitivityClass, TransferProgress, UndoArchiveRequest,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{Emitter, State};

const PRIVATE_DIR_NAME: &str = "private-file-intake";
const CONFIG_FILE_NAME: &str = "local-config.json";
const ARCHIVE_STAGING_DIR_NAME: &str = ".bob-staging";

static NEXT_ID_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct IntakeCoordinatorState {
    active_batches: HashMap<String, Arc<AtomicBool>>,
    reconciling: bool,
}

#[derive(Default)]
pub struct FileIntakeState {
    coordinator: Arc<Mutex<IntakeCoordinatorState>>,
}

struct BatchCancelGuard {
    batch_id: String,
    token: Arc<AtomicBool>,
    registry: Arc<Mutex<IntakeCoordinatorState>>,
}

impl Drop for BatchCancelGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.registry.lock() {
            if guard
                .active_batches
                .get(&self.batch_id)
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.token))
            {
                guard.active_batches.remove(&self.batch_id);
            }
        }
    }
}

struct ReconcileGuard {
    registry: Arc<Mutex<IntakeCoordinatorState>>,
}

impl Drop for ReconcileGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.registry.lock() {
            guard.reconciling = false;
        }
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct LocalIntakeConfig {
    archive_root_dir: Option<String>,
    managed_unsorted_dir: Option<String>,
}

#[derive(Serialize)]
pub struct UndoableArchiveDto {
    pub action_id: String,
    pub intent: String,
    pub canonical_name: String,
    pub project_id: Option<String>,
    pub target_path: Option<String>,
    pub updated_at: i64,
}

#[derive(Serialize)]
pub struct FileIntakeStatusDto {
    pub desktop_supported: bool,
    pub configured: bool,
    pub archive_root_dir: Option<String>,
    pub managed_unsorted_dir: Option<String>,
    pub schema_version: Option<i64>,
    pub incomplete_count: usize,
    pub staging_occupied_bytes: u64,
    pub verified_archive_bytes: u64,
    pub recent_undoable_actions: Vec<UndoableArchiveDto>,
}

#[derive(Serialize)]
pub struct StagedFileCandidateDto {
    pub ok: bool,
    pub error_code: Option<String>,
    pub source_path: String,
    pub file_name: String,
    pub intake_item_id: Option<String>,
    pub content_sha256: Option<String>,
    pub byte_len: u64,
    pub project_state: String,
    pub project_id: Option<String>,
    pub category: String,
    pub sensitivity: String,
    pub version_label: Option<String>,
    pub exact_duplicate_version_ids: Vec<String>,
    pub exact_duplicate_project_ids: Vec<String>,
    pub same_name_different_content: bool,
    pub same_name_conflict_project_ids: Vec<String>,
    pub matched_keywords: Vec<String>,
    pub reason_code: String,
    pub fast_move_eligible: bool,
    pub fast_move_ineligible_reason: Option<String>,
}

#[derive(Serialize)]
pub struct StageBatchResultDto {
    pub batch_id: String,
    pub items: Vec<StagedFileCandidateDto>,
    pub estimated_additional_bytes: u64,
    pub staging_occupied_bytes: u64,
    pub verified_archive_bytes: u64,
}

#[derive(Clone, Serialize)]
pub struct ProgressEventDto {
    pub batch_id: String,
    pub action_id: String,
    pub action_seq: usize,
    pub bytes_copied: u64,
    pub total_bytes: u64,
}

#[derive(Deserialize)]
pub struct CommitIntakeItemDto {
    pub intake_item_id: String,
    pub source_path: String,
    pub file_name: String,
    pub project_id: Option<String>,
    pub category: String,
    pub sensitivity: String,
    pub version_label: Option<String>,
    pub target_subpath: Option<String>,
    #[serde(default)]
    pub target_file_name: Option<String>,
    pub use_fast_move: bool,
}

#[derive(Serialize)]
pub struct CommitItemOutcomeDto {
    pub intake_item_id: String,
    pub action_id: String,
    pub ok: bool,
    pub error_code: Option<String>,
    pub resource_id: Option<String>,
    pub version_id: Option<String>,
    pub replica_id: Option<String>,
    pub target_path: Option<String>,
}

#[derive(Serialize)]
pub struct CommitBatchOutcomeDto {
    pub batch_id: String,
    pub outcomes: Vec<CommitItemOutcomeDto>,
    pub staging_occupied_bytes: u64,
    pub verified_archive_bytes: u64,
    pub usage_error: Option<String>,
}

#[derive(Serialize)]
pub struct SearchHitDto {
    pub resource_id: String,
    pub version_id: String,
    pub project_id: Option<String>,
    pub canonical_name: String,
    pub category: String,
    pub sensitivity: String,
    pub version_label: Option<String>,
    pub content_sha256: String,
    pub byte_len: i64,
    pub replica_id: Option<String>,
    pub availability: Option<String>,
    pub location_path: Option<String>,
    pub unavailable_reason: Option<String>,
    pub archive_action_id: Option<String>,
    pub intake_count: usize,
    pub intake_sources: Vec<String>,
    pub score: i64,
}

#[derive(Serialize)]
pub struct SearchResponseDto {
    pub hits: Vec<SearchHitDto>,
    pub total_count: usize,
}

#[derive(Serialize)]
pub struct UndoOutcomeDto {
    pub undo_action_id: String,
    pub stage: String,
    pub failure_code: Option<String>,
    pub restored_path: Option<String>,
}

#[derive(Serialize)]
pub struct ReconcileReportDto {
    pub failed_uncommitted: usize,
    pub backfilled_committed: usize,
    pub conflict_paused: usize,
}

#[derive(Serialize)]
pub struct TriageRuleDto {
    pub id: String,
    pub scope: String,
    pub keyword: String,
    pub project_id: String,
    pub category: String,
    pub suggested_subpath: Option<String>,
    pub hit_count: i64,
}

fn desktop_only() -> Result<(), &'static str> {
    #[cfg(target_os = "android")]
    {
        return Err("FILE_INTAKE_DESKTOP_ONLY");
    }
    #[cfg(not(target_os = "android"))]
    Ok(())
}

fn unix_ms() -> Result<i64, &'static str> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "CLOCK_UNAVAILABLE")?
        .as_millis();
    i64::try_from(ms).map_err(|_| "CLOCK_UNAVAILABLE")
}

fn fresh_id(prefix: &str) -> String {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = NEXT_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}_{ns}_{seq}")
}

fn create_dir_incremental_safe(target: &Path) -> Result<(), &'static str> {
    if !target.is_absolute()
        || target
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("FILE_INTAKE_INVALID");
    }

    let mut cur = PathBuf::new();
    let mut comps = target.components().peekable();
    while let Some(comp) = comps.next() {
        cur.push(comp.as_os_str());
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            if comps
                .peek()
                .is_some_and(|c| matches!(c, Component::RootDir))
            {
                continue;
            }
            continue;
        }
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if !meta.is_dir() {
                    return Err("FILE_INTAKE_INVALID");
                }
                validate_local_managed_dir(&cur).map_err(map_intake_err)?;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                // Validate immediate parent before creating child directory.
                if let Some(parent) = cur.parent() {
                    validate_local_managed_dir(parent).map_err(map_intake_err)?;
                }
                fs::create_dir(&cur).map_err(|e| {
                    if e.kind() == ErrorKind::AlreadyExists {
                        "FILE_INTAKE_CONFLICT"
                    } else {
                        "FILE_INTAKE_STORAGE_UNAVAILABLE"
                    }
                })?;
                validate_local_managed_dir(&cur).map_err(map_intake_err)?;
            }
            Err(_) => return Err("FILE_INTAKE_STORAGE_UNAVAILABLE"),
        }
    }
    validate_local_managed_dir(target).map_err(map_intake_err)?;
    Ok(())
}

fn private_root_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, &'static str> {
    let dir = app
        .bob_data_dir()
        .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
        .join(PRIVATE_DIR_NAME);
    create_dir_incremental_safe(&dir)?;
    Ok(dir)
}

fn archive_staging_dir(archive_root: &Path) -> Result<PathBuf, &'static str> {
    validate_local_managed_dir(archive_root).map_err(map_intake_err)?;
    let canon_root =
        fs::canonicalize(archive_root).map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
    let staging = archive_root.join(ARCHIVE_STAGING_DIR_NAME);
    match fs::symlink_metadata(&staging) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err("FILE_INTAKE_INVALID");
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&staging, fs::Permissions::from_mode(0o700))
                    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&staging)
                    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
            }
            #[cfg(not(unix))]
            {
                fs::create_dir(&staging).map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
            }
        }
        Err(_) => return Err("FILE_INTAKE_STORAGE_UNAVAILABLE"),
    }
    validate_local_managed_dir(&staging).map_err(map_intake_err)?;
    let canon_staging =
        fs::canonicalize(&staging).map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
    if !canon_staging.starts_with(&canon_root) {
        return Err("FILE_INTAKE_REPARSE_OR_LINK_BLOCKED");
    }
    Ok(staging)
}

fn load_config(private_dir: &Path) -> Result<LocalIntakeConfig, &'static str> {
    let cfg_path = private_dir.join(CONFIG_FILE_NAME);
    match fs::read_to_string(&cfg_path) {
        Ok(raw) => serde_json::from_str(&raw).map_err(|_| "FILE_INTAKE_CONFIG_CORRUPT"),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(LocalIntakeConfig::default()),
        Err(_) => Err("FILE_INTAKE_CONFIG_CORRUPT"),
    }
}

fn save_config(private_dir: &Path, cfg: &LocalIntakeConfig) -> Result<(), &'static str> {
    let cfg_path = private_dir.join(CONFIG_FILE_NAME);
    let data = serde_json::to_string_pretty(cfg).map_err(|_| "FILE_INTAKE_INVALID")?;
    fs::write(cfg_path, data.as_bytes()).map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")
}

fn map_intake_err(err: IntakeError) -> &'static str {
    match err {
        IntakeError::ReparseOrLinkDirectory => "FILE_INTAKE_REPARSE_OR_LINK_BLOCKED",
        IntakeError::SyncedOrCloudDirectory => "FILE_INTAKE_SYNCED_DIR_BLOCKED",
        IntakeError::WrongDatabase => "FILE_INTAKE_WRONG_DATABASE",
        IntakeError::UnsupportedVersion => "FILE_INTAKE_UNSUPPORTED_VERSION",
        IntakeError::Invalid => "FILE_INTAKE_INVALID",
        IntakeError::Conflict => "FILE_INTAKE_CONFLICT",
        IntakeError::NotFound => "FILE_INTAKE_NOT_FOUND",
        IntakeError::InvalidTransition => "FILE_INTAKE_INVALID_TRANSITION",
        IntakeError::TargetExists => "FILE_INTAKE_TARGET_EXISTS",
        IntakeError::InsufficientSpace => "FILE_INTAKE_INSUFFICIENT_SPACE",
        IntakeError::SourceChanged => "FILE_INTAKE_SOURCE_CHANGED",
        IntakeError::Cancelled => "FILE_INTAKE_CANCELLED",
        IntakeError::ChecksumMismatch => "FILE_INTAKE_CHECKSUM_MISMATCH",
        IntakeError::FastMoveIneligible(_) => "FILE_INTAKE_FAST_MOVE_INELIGIBLE",
        IntakeError::Storage => "FILE_INTAKE_STORAGE_UNAVAILABLE",
    }
}

fn ineligible_code(reason: FastMoveIneligibleReason) -> &'static str {
    match reason {
        FastMoveIneligibleReason::NotConfigured => "NOT_CONFIGURED",
        FastMoveIneligibleReason::OutsideManagedUnsorted => "OUTSIDE_MANAGED_UNSORTED",
        FastMoveIneligibleReason::CrossVolume => "CROSS_VOLUME",
        FastMoveIneligibleReason::HardLinkOrReparse => "HARD_LINK_OR_REPARSE",
        FastMoveIneligibleReason::SyncedOrCloudDirectory => "SYNCED_OR_CLOUD_DIR",
        FastMoveIneligibleReason::SourceChanged => "SOURCE_CHANGED",
        FastMoveIneligibleReason::TargetExists => "TARGET_EXISTS",
        FastMoveIneligibleReason::UnsupportedPlatform => "UNSUPPORTED_PLATFORM",
    }
}

fn open_intake_from_arc(
    state: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    private_dir: &Path,
) -> Result<FileIntake, &'static str> {
    let guard = state.lock().map_err(|_| "LOCAL_STORE_UNAVAILABLE")?;
    let local = guard.as_ref().ok_or("LOCAL_STORE_UNAVAILABLE")?;
    local.open_file_intake(private_dir).map_err(map_intake_err)
}

fn open_intake_and_trusted_projects(
    state: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    private_dir: &Path,
) -> Result<(FileIntake, Vec<String>), &'static str> {
    let guard = state.lock().map_err(|_| "LOCAL_STORE_UNAVAILABLE")?;
    let local = guard.as_ref().ok_or("LOCAL_STORE_UNAVAILABLE")?;
    let files = local
        .open_file_intake(private_dir)
        .map_err(map_intake_err)?;
    let snap = local
        .catalog_snapshot()
        .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
    let trusted: Vec<String> = snap
        .projects
        .into_iter()
        .filter(|p| p.status != "archived" && p.id != "proj-default")
        .map(|p| p.id)
        .collect();
    Ok((files, trusted))
}

fn open_intake_with_trusted_projects(
    state: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    private_dir: &Path,
    requested: &[String],
) -> Result<(FileIntake, Vec<String>), &'static str> {
    let (files, trusted_list) = open_intake_and_trusted_projects(state, private_dir)?;
    let trusted: HashSet<String> = trusted_list.into_iter().collect();
    let mut intersected = Vec::new();
    for raw in requested {
        let trimmed = raw.trim();
        if !trimmed.is_empty()
            && trusted.contains(trimmed)
            && !intersected.iter().any(|x| x == trimmed)
        {
            intersected.push(trimmed.to_string());
        }
    }
    Ok((files, intersected))
}

fn parse_sensitivity(raw: &str) -> Result<SensitivityClass, &'static str> {
    match raw {
        "unclassified" => Ok(SensitivityClass::Unclassified),
        "local_restricted" => Ok(SensitivityClass::LocalRestricted),
        "local_standard" => Ok(SensitivityClass::LocalStandard),
        "confirmed_table" => Ok(SensitivityClass::ConfirmedTable),
        _ => Err("FILE_INTAKE_INVALID"),
    }
}

fn sensitivity_str(s: SensitivityClass) -> &'static str {
    match s {
        SensitivityClass::Unclassified => "unclassified",
        SensitivityClass::LocalRestricted => "local_restricted",
        SensitivityClass::LocalStandard => "local_standard",
        SensitivityClass::ConfirmedTable => "confirmed_table",
    }
}

fn sanitize_rel_segment(seg: &str) -> Result<String, &'static str> {
    let cleaned: String = seg
        .trim()
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return Err("FILE_INTAKE_INVALID");
    }
    Ok(cleaned)
}

fn resolve_target_path(
    archive_root: &Path,
    project_id: Option<&str>,
    category: &str,
    subpath: Option<&str>,
    file_name: &str,
) -> Result<PathBuf, &'static str> {
    let safe_name = sanitize_rel_segment(file_name)?;
    let proj_seg = sanitize_rel_segment(project_id.unwrap_or("unassigned"))?;
    let cat_seg = sanitize_rel_segment(category)?;

    let mut segments = vec![proj_seg, cat_seg];
    if let Some(sub) = subpath {
        let p = Path::new(sub);
        for comp in p.components() {
            match comp {
                Component::Normal(s) => {
                    let seg = sanitize_rel_segment(&s.to_string_lossy())?;
                    segments.push(seg);
                }
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err("FILE_INTAKE_INVALID");
                }
            }
        }
    }

    validate_local_managed_dir(archive_root).map_err(map_intake_err)?;
    let canon_root =
        fs::canonicalize(archive_root).map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;

    let mut dir = archive_root.to_path_buf();
    for seg in segments {
        dir.push(seg);
        match fs::symlink_metadata(&dir) {
            Ok(meta) => {
                if !meta.is_dir() {
                    return Err("FILE_INTAKE_INVALID");
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                fs::create_dir(&dir).map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
            }
            Err(_) => return Err("FILE_INTAKE_STORAGE_UNAVAILABLE"),
        }
        validate_local_managed_dir(&dir).map_err(map_intake_err)?;
        let canon_dir = fs::canonicalize(&dir).map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
        if !canon_dir.starts_with(&canon_root) {
            return Err("FILE_INTAKE_REPARSE_OR_LINK_BLOCKED");
        }
    }

    Ok(dir.join(safe_name))
}

fn status_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
) -> Result<FileIntakeStatusDto, &'static str> {
    let private_dir = private_root_dir(app)?;
    let cfg = load_config(&private_dir)?;
    let Some(ref raw_root) = cfg.archive_root_dir else {
        return Ok(FileIntakeStatusDto {
            desktop_supported: true,
            configured: false,
            archive_root_dir: None,
            managed_unsorted_dir: cfg.managed_unsorted_dir,
            schema_version: None,
            incomplete_count: 0,
            staging_occupied_bytes: 0,
            verified_archive_bytes: 0,
            recent_undoable_actions: Vec::new(),
        });
    };
    let archive_root = PathBuf::from(raw_root);
    let staging_dir = archive_staging_dir(&archive_root)?;
    let (files, trusted_projects) = open_intake_and_trusted_projects(app_arc, &private_dir)?;
    let schema_version = files.schema_version().map_err(map_intake_err)?;
    let incomplete_count = files
        .list_incomplete_actions()
        .map_err(map_intake_err)?
        .len();
    let usage = files
        .compute_disk_usage(&staging_dir, 0)
        .map_err(map_intake_err)?;
    let recent_undoable_actions = files
        .list_recent_undoable_actions(&trusted_projects, 20)
        .map_err(map_intake_err)?
        .into_iter()
        .map(|item| {
            let intent_str = match item.intent {
                ActionIntent::CopyArchive => "copy_archive",
                ActionIntent::FastMoveArchive => "fast_move_archive",
                ActionIntent::UndoCopyArchive => "undo_copy_archive",
                ActionIntent::UndoMoveArchive => "undo_move_archive",
            };
            UndoableArchiveDto {
                action_id: item.action_id,
                intent: intent_str.to_string(),
                canonical_name: item.canonical_name,
                project_id: item.project_id,
                target_path: local_path_from_uri(&item.target_uri)
                    .ok()
                    .map(|p| p.to_string_lossy().to_string()),
                updated_at: item.updated_at,
            }
        })
        .collect();
    Ok(FileIntakeStatusDto {
        desktop_supported: true,
        configured: true,
        archive_root_dir: cfg.archive_root_dir,
        managed_unsorted_dir: cfg.managed_unsorted_dir,
        schema_version: Some(schema_version),
        incomplete_count,
        staging_occupied_bytes: usage.staging_occupied_bytes,
        verified_archive_bytes: usage.verified_archive_bytes,
        recent_undoable_actions,
    })
}

#[tauri::command]
pub async fn app_file_intake_status<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
) -> Result<FileIntakeStatusDto, &'static str> {
    if desktop_only().is_err() {
        return Ok(FileIntakeStatusDto {
            desktop_supported: false,
            configured: false,
            archive_root_dir: None,
            managed_unsorted_dir: None,
            schema_version: None,
            incomplete_count: 0,
            staging_occupied_bytes: 0,
            verified_archive_bytes: 0,
            recent_undoable_actions: Vec::new(),
        });
    }
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || status_blocking(&app, &app_arc))
        .await
        .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

fn configure_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    archive_root_dir: String,
    managed_unsorted_dir: Option<String>,
) -> Result<FileIntakeStatusDto, &'static str> {
    let private_dir = private_root_dir(app)?;
    let trimmed_root = archive_root_dir.trim();
    if trimmed_root.is_empty() {
        return Err("FILE_INTAKE_INVALID");
    }
    let archive_path = PathBuf::from(trimmed_root);
    create_dir_incremental_safe(&archive_path)?;
    let _ = archive_staging_dir(&archive_path)?;

    let clean_unsorted = match managed_unsorted_dir {
        Some(raw) if !raw.trim().is_empty() => {
            let p = PathBuf::from(raw.trim());
            create_dir_incremental_safe(&p)?;
            Some(p.to_string_lossy().to_string())
        }
        _ => None,
    };

    let cfg = LocalIntakeConfig {
        archive_root_dir: Some(archive_path.to_string_lossy().to_string()),
        managed_unsorted_dir: clean_unsorted,
    };
    save_config(&private_dir, &cfg)?;
    let _ = open_intake_from_arc(app_arc, &private_dir)?;
    status_blocking(app, app_arc)
}

#[tauri::command]
pub async fn app_file_intake_configure<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    archive_root_dir: String,
    managed_unsorted_dir: Option<String>,
) -> Result<FileIntakeStatusDto, &'static str> {
    desktop_only()?;
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        configure_blocking(&app, &app_arc, archive_root_dir, managed_unsorted_dir)
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

#[tauri::command]
pub async fn app_file_intake_stage_paths<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    batch_id: Option<String>,
    paths: Vec<String>,
    project_presets: Option<Vec<(String, String)>>,
) -> Result<StageBatchResultDto, &'static str> {
    desktop_only()?;
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        stage_paths_blocking(&app, &app_arc, batch_id, paths, project_presets)
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

fn stage_paths_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    batch_id: Option<String>,
    paths: Vec<String>,
    project_presets: Option<Vec<(String, String)>>,
) -> Result<StageBatchResultDto, &'static str> {
    let private_dir = private_root_dir(app)?;
    let cfg = load_config(&private_dir)?;
    let archive_root = cfg
        .archive_root_dir
        .as_ref()
        .map(PathBuf::from)
        .ok_or("FILE_INTAKE_NOT_CONFIGURED")?;
    let staging_dir = archive_staging_dir(&archive_root)?;

    let batch_id = batch_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fresh_id("batch"));
    let presets = project_presets.unwrap_or_default();
    let ts = unix_ms()?;
    let (mut files, trusted_projects) = open_intake_and_trusted_projects(app_arc, &private_dir)?;
    let managed_root = cfg.managed_unsorted_dir.as_ref().map(PathBuf::from);
    let mut items = Vec::with_capacity(paths.len());
    let mut total_pending_bytes: u64 = 0;

    for (idx, raw_path) in paths.iter().enumerate() {
        let p = PathBuf::from(raw_path.trim());
        let file_name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "unnamed".to_string());

        let snap = match inspect_source_file(&p) {
            Ok(s) => s,
            Err(err) => {
                items.push(StagedFileCandidateDto {
                    ok: false,
                    error_code: Some(map_intake_err(err).to_string()),
                    source_path: raw_path.clone(),
                    file_name,
                    intake_item_id: None,
                    content_sha256: None,
                    byte_len: 0,
                    project_state: "unassigned".into(),
                    project_id: None,
                    category: "other".into(),
                    sensitivity: "local_restricted".into(),
                    version_label: None,
                    exact_duplicate_version_ids: vec![],
                    exact_duplicate_project_ids: vec![],
                    same_name_different_content: false,
                    same_name_conflict_project_ids: vec![],
                    matched_keywords: vec![],
                    reason_code: "INSPECT_FAILED".into(),
                    fast_move_eligible: false,
                    fast_move_ineligible_reason: Some("SOURCE_UNAVAILABLE".into()),
                });
                continue;
            }
        };

        let source_ref = match canonical_local_uri(&p) {
            Ok(uri) => uri,
            Err(err) => {
                items.push(StagedFileCandidateDto {
                    ok: false,
                    error_code: Some(map_intake_err(err).to_string()),
                    source_path: raw_path.clone(),
                    file_name,
                    intake_item_id: None,
                    content_sha256: None,
                    byte_len: snap.byte_len,
                    project_state: "unassigned".into(),
                    project_id: None,
                    category: "other".into(),
                    sensitivity: "local_restricted".into(),
                    version_label: None,
                    exact_duplicate_version_ids: vec![],
                    exact_duplicate_project_ids: vec![],
                    same_name_different_content: false,
                    same_name_conflict_project_ids: vec![],
                    matched_keywords: vec![],
                    reason_code: "INVALID_PATH".into(),
                    fast_move_eligible: false,
                    fast_move_ineligible_reason: Some("INVALID_PATH".into()),
                });
                continue;
            }
        };

        let (sha, actual_len) = match hash_file_streaming(&p) {
            Ok(res) => res,
            Err(err) => {
                items.push(StagedFileCandidateDto {
                    ok: false,
                    error_code: Some(map_intake_err(err).to_string()),
                    source_path: raw_path.clone(),
                    file_name,
                    intake_item_id: None,
                    content_sha256: None,
                    byte_len: snap.byte_len,
                    project_state: "unassigned".into(),
                    project_id: None,
                    category: "other".into(),
                    sensitivity: "local_restricted".into(),
                    version_label: None,
                    exact_duplicate_version_ids: vec![],
                    exact_duplicate_project_ids: vec![],
                    same_name_different_content: false,
                    same_name_conflict_project_ids: vec![],
                    matched_keywords: vec![],
                    reason_code: "HASH_FAILED".into(),
                    fast_move_eligible: false,
                    fast_move_ineligible_reason: Some("HASH_FAILED".into()),
                });
                continue;
            }
        };

        let item_id = fresh_id(&format!("item_{idx}"));
        let cls = files
            .classify_local_candidate(&LocalClassifyInput {
                file_name: file_name.clone(),
                content_sha256: Some(sha.clone()),
                byte_len: actual_len,
                project_presets: presets.clone(),
            })
            .map_err(map_intake_err)?;
        let (exact_duplicate_project_ids, same_name_conflict_project_ids) = files
            .find_duplicate_projects_for_candidate(&file_name, &sha, &trusted_projects)
            .map_err(map_intake_err)?;

        let record_res = files.record(&IntakeItem {
            id: item_id.clone(),
            batch_id: batch_id.clone(),
            source_ref,
            file_name: file_name.clone(),
            content_sha256: sha.clone(),
            byte_len: i64::try_from(actual_len).map_err(|_| "FILE_INTAKE_INVALID")?,
            received_at: ts + idx as i64,
            project: cls.project.clone(),
        });
        if let Err(err) = record_res {
            items.push(StagedFileCandidateDto {
                ok: false,
                error_code: Some(map_intake_err(err).to_string()),
                source_path: raw_path.clone(),
                file_name,
                intake_item_id: None,
                content_sha256: None,
                byte_len: actual_len,
                project_state: "unassigned".into(),
                project_id: None,
                category: cls.category,
                sensitivity: sensitivity_str(cls.sensitivity).to_string(),
                version_label: cls.version_label,
                exact_duplicate_version_ids: vec![],
                exact_duplicate_project_ids: vec![],
                same_name_different_content: false,
                same_name_conflict_project_ids: vec![],
                matched_keywords: cls.matched_keywords,
                reason_code: cls.reason_code.into(),
                fast_move_eligible: false,
                fast_move_ineligible_reason: Some("RECORD_FAILED".into()),
            });
            continue;
        }

        let probe_target = archive_root.join(&file_name);
        let (fast_move_eligible, fast_move_ineligible_reason) =
            match files.check_fast_move_eligibility(managed_root.as_deref(), &p, &probe_target) {
                Ok(_) => (true, None),
                Err(IntakeError::FastMoveIneligible(r)) => {
                    (false, Some(ineligible_code(r).to_string()))
                }
                Err(err) => (false, Some(map_intake_err(err).to_string())),
            };

        let (project_state, project_id) = match cls.project {
            ProjectChoice::Unassigned => ("unassigned".into(), None),
            ProjectChoice::Conflict => ("conflict".into(), None),
            ProjectChoice::Manual(id) => ("manual".into(), Some(id)),
        };

        total_pending_bytes = total_pending_bytes.saturating_add(actual_len);
        items.push(StagedFileCandidateDto {
            ok: true,
            error_code: None,
            source_path: p.to_string_lossy().to_string(),
            file_name,
            intake_item_id: Some(item_id),
            content_sha256: Some(sha),
            byte_len: actual_len,
            project_state,
            project_id,
            category: cls.category,
            sensitivity: sensitivity_str(cls.sensitivity).to_string(),
            version_label: cls.version_label,
            exact_duplicate_version_ids: cls.exact_duplicate_version_ids,
            exact_duplicate_project_ids,
            same_name_different_content: cls.same_name_different_content,
            same_name_conflict_project_ids,
            matched_keywords: cls.matched_keywords,
            reason_code: cls.reason_code.into(),
            fast_move_eligible,
            fast_move_ineligible_reason,
        });
    }

    let disk = files
        .compute_disk_usage(&staging_dir, total_pending_bytes)
        .map_err(map_intake_err)?;
    Ok(StageBatchResultDto {
        batch_id,
        items,
        estimated_additional_bytes: disk.estimated_additional_bytes,
        staging_occupied_bytes: disk.staging_occupied_bytes,
        verified_archive_bytes: disk.verified_archive_bytes,
    })
}

#[tauri::command]
pub async fn app_file_intake_commit_batch<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    intake_state: State<'_, FileIntakeState>,
    batch_id: String,
    items: Vec<CommitIntakeItemDto>,
) -> Result<CommitBatchOutcomeDto, &'static str> {
    desktop_only()?;
    if batch_id.trim().is_empty() {
        return Err("FILE_INTAKE_INVALID");
    }

    let cancel_flag = Arc::new(AtomicBool::new(false));
    {
        let mut guard = intake_state
            .coordinator
            .lock()
            .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
        if guard.reconciling || guard.active_batches.contains_key(&batch_id) {
            return Err("FILE_INTAKE_CONFLICT");
        }
        guard
            .active_batches
            .insert(batch_id.clone(), cancel_flag.clone());
    }
    let cancel_guard = BatchCancelGuard {
        batch_id: batch_id.clone(),
        token: cancel_flag.clone(),
        registry: intake_state.coordinator.clone(),
    };

    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = cancel_guard;
        commit_batch_blocking(&app, &app_arc, &cancel_flag, batch_id, items)
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

fn commit_batch_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    cancel_flag: &Arc<AtomicBool>,
    batch_id: String,
    items: Vec<CommitIntakeItemDto>,
) -> Result<CommitBatchOutcomeDto, &'static str> {
    let private_dir = private_root_dir(app)?;
    let cfg = load_config(&private_dir)?;
    let archive_root = cfg
        .archive_root_dir
        .as_ref()
        .map(PathBuf::from)
        .ok_or("FILE_INTAKE_NOT_CONFIGURED")?;
    let managed_root = cfg.managed_unsorted_dir.as_ref().map(PathBuf::from);
    let staging_dir = archive_staging_dir(&archive_root)?;

    let mut files = open_intake_from_arc(app_arc, &private_dir)?;
    let ts = unix_ms()?;
    let mut outcomes = Vec::with_capacity(items.len());

    for (idx, item) in items.iter().enumerate() {
        let action_id = fresh_id(&format!("act_{idx}"));
        if cancel_flag.load(Ordering::Relaxed) {
            outcomes.push(CommitItemOutcomeDto {
                intake_item_id: item.intake_item_id.clone(),
                action_id,
                ok: false,
                error_code: Some("FILE_INTAKE_CANCELLED".into()),
                resource_id: None,
                version_id: None,
                replica_id: None,
                target_path: None,
            });
            continue;
        }

        let res_id = fresh_id(&format!("res_{idx}"));
        let ver_id = fresh_id(&format!("ver_{idx}"));
        let rep_id = fresh_id(&format!("rep_{idx}"));
        let dec_id = fresh_id(&format!("dec_{idx}"));
        let item_ts = ts + idx as i64;

        let sensitivity = match parse_sensitivity(&item.sensitivity) {
            Ok(s) => s,
            Err(code) => {
                outcomes.push(CommitItemOutcomeDto {
                    intake_item_id: item.intake_item_id.clone(),
                    action_id,
                    ok: false,
                    error_code: Some(code.into()),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    target_path: None,
                });
                continue;
            }
        };

        let target_file_name = item
            .target_file_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(item.file_name.as_str());
        if cancel_flag.load(Ordering::Relaxed) {
            outcomes.push(CommitItemOutcomeDto {
                intake_item_id: item.intake_item_id.clone(),
                action_id,
                ok: false,
                error_code: Some("FILE_INTAKE_CANCELLED".into()),
                resource_id: None,
                version_id: None,
                replica_id: None,
                target_path: None,
            });
            continue;
        }
        let target_path = match resolve_target_path(
            &archive_root,
            item.project_id.as_deref(),
            &item.category,
            item.target_subpath.as_deref(),
            target_file_name,
        ) {
            Ok(p) => p,
            Err(code) => {
                outcomes.push(CommitItemOutcomeDto {
                    intake_item_id: item.intake_item_id.clone(),
                    action_id,
                    ok: false,
                    error_code: Some(code.into()),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    target_path: None,
                });
                continue;
            }
        };

        if cancel_flag.load(Ordering::Relaxed) {
            outcomes.push(CommitItemOutcomeDto {
                intake_item_id: item.intake_item_id.clone(),
                action_id,
                ok: false,
                error_code: Some("FILE_INTAKE_CANCELLED".into()),
                resource_id: None,
                version_id: None,
                replica_id: None,
                target_path: None,
            });
            continue;
        }

        let source_path = PathBuf::from(&item.source_path);
        let result = if item.use_fast_move {
            files.fast_move_archive_file_cancellable(
                &FastMoveArchiveRequest {
                    action_id: action_id.clone(),
                    batch_id: batch_id.clone(),
                    intake_item_id: Some(item.intake_item_id.clone()),
                    managed_unsorted_root: managed_root.clone(),
                    source_path,
                    target_path: target_path.clone(),
                    project_id: item.project_id.clone(),
                    resource_id: res_id,
                    version_id: ver_id,
                    replica_id: rep_id,
                    decision_id: dec_id,
                    canonical_name: item.file_name.clone(),
                    category: item.category.clone(),
                    sensitivity,
                    parent_version_id: None,
                    version_label: item.version_label.clone(),
                    artifact_version_ref: None,
                    timestamp: item_ts,
                },
                Some(cancel_flag),
            )
        } else {
            let emit_app = app.clone();
            let emit_batch = batch_id.clone();
            let emit_act = action_id.clone();
            files.copy_archive_file(
                &CopyArchiveRequest {
                    action_id: action_id.clone(),
                    batch_id: batch_id.clone(),
                    intake_item_id: Some(item.intake_item_id.clone()),
                    source_path,
                    staging_dir: staging_dir.clone(),
                    target_path: target_path.clone(),
                    project_id: item.project_id.clone(),
                    resource_id: res_id,
                    version_id: ver_id,
                    replica_id: rep_id,
                    decision_id: dec_id,
                    canonical_name: item.file_name.clone(),
                    category: item.category.clone(),
                    sensitivity,
                    parent_version_id: None,
                    version_label: item.version_label.clone(),
                    artifact_version_ref: None,
                    timestamp: item_ts,
                    available_space_override: None,
                },
                Some(cancel_flag),
                |prog: TransferProgress| {
                    let _ = emit_app.emit(
                        "file-intake-progress",
                        ProgressEventDto {
                            batch_id: emit_batch.clone(),
                            action_id: emit_act.clone(),
                            action_seq: idx,
                            bytes_copied: prog.bytes_copied,
                            total_bytes: prog.total_bytes,
                        },
                    );
                },
            )
        };

        match result {
            Ok(out) => outcomes.push(CommitItemOutcomeDto {
                intake_item_id: item.intake_item_id.clone(),
                action_id,
                ok: true,
                error_code: None,
                resource_id: Some(out.resource.id),
                version_id: Some(out.version.id),
                replica_id: Some(out.replica.id),
                target_path: Some(target_path.to_string_lossy().to_string()),
            }),
            Err(err) => outcomes.push(CommitItemOutcomeDto {
                intake_item_id: item.intake_item_id.clone(),
                action_id,
                ok: false,
                error_code: Some(map_intake_err(err).into()),
                resource_id: None,
                version_id: None,
                replica_id: None,
                target_path: None,
            }),
        }
    }

    match files.compute_disk_usage(&staging_dir, 0) {
        Ok(disk) => Ok(CommitBatchOutcomeDto {
            batch_id,
            outcomes,
            staging_occupied_bytes: disk.staging_occupied_bytes,
            verified_archive_bytes: disk.verified_archive_bytes,
            usage_error: None,
        }),
        Err(err) => Ok(CommitBatchOutcomeDto {
            batch_id,
            outcomes,
            staging_occupied_bytes: 0,
            verified_archive_bytes: 0,
            usage_error: Some(map_intake_err(err).to_string()),
        }),
    }
}

#[tauri::command]
pub async fn app_file_intake_cancel(
    intake_state: State<'_, FileIntakeState>,
    batch_id: String,
) -> Result<bool, &'static str> {
    desktop_only()?;
    let guard = intake_state
        .coordinator
        .lock()
        .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
    if let Some(flag) = guard.active_batches.get(&batch_id) {
        flag.store(true, Ordering::Relaxed);
        Ok(true)
    } else {
        Ok(false)
    }
}

fn search_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    query: String,
    authorized_projects: Vec<String>,
    limit: Option<usize>,
) -> Result<SearchResponseDto, &'static str> {
    let private_dir = private_root_dir(app)?;
    let (files, trusted_projects) =
        open_intake_with_trusted_projects(app_arc, &private_dir, &authorized_projects)?;
    if trusted_projects.is_empty() {
        return Ok(SearchResponseDto {
            hits: Vec::new(),
            total_count: 0,
        });
    }
    let resp = files
        .search_resources(&ResourceSearchQuery {
            query,
            authorized_projects: trusted_projects,
            limit: limit.unwrap_or(50),
        })
        .map_err(map_intake_err)?;

    let hits = resp
        .hits
        .into_iter()
        .map(|hit| {
            let (replica_id, availability, location_path) = match hit.best_replica {
                Some(rep) => {
                    let loc = local_path_from_uri(&rep.location_uri)
                        .ok()
                        .map(|p| p.to_string_lossy().to_string());
                    let av = match rep.availability {
                        ReplicaAvailability::Available => "available",
                        ReplicaAvailability::Pending => "pending",
                        ReplicaAvailability::Missing => "missing",
                        ReplicaAvailability::Revoked => "revoked",
                        ReplicaAvailability::Conflict => "conflict",
                    };
                    (Some(rep.id), Some(av.to_string()), loc)
                }
                None => (None, None, None),
            };
            SearchHitDto {
                resource_id: hit.resource.id,
                version_id: hit.version.id,
                project_id: hit.resource.project_id,
                canonical_name: hit.resource.canonical_name,
                category: hit.resource.category,
                sensitivity: sensitivity_str(hit.resource.sensitivity).to_string(),
                version_label: hit.version.version_label,
                content_sha256: hit.version.content_sha256,
                byte_len: hit.version.byte_len,
                replica_id,
                availability,
                location_path,
                unavailable_reason: hit.unavailable_reason.map(|s| s.to_string()),
                archive_action_id: hit.archive_action_id,
                intake_count: hit.intake_count,
                intake_sources: hit.intake_sources,
                score: hit.score,
            }
        })
        .collect();
    Ok(SearchResponseDto {
        hits,
        total_count: resp.total_count,
    })
}

#[tauri::command]
pub async fn app_file_intake_search<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    query: String,
    authorized_projects: Vec<String>,
    limit: Option<usize>,
) -> Result<SearchResponseDto, &'static str> {
    desktop_only()?;
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        search_blocking(&app, &app_arc, query, authorized_projects, limit)
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

#[cfg(windows)]
fn open_path_in_os(path: &Path) -> Result<(), &'static str> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }
    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }
    let op = wide(OsStr::new("open"));
    let file = wide(path.as_os_str());
    let rc = unsafe {
        ShellExecuteW(
            core::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            1,
        )
    };
    if rc > 32 {
        Ok(())
    } else {
        Err("FILE_INTAKE_OPEN_FAILED")
    }
}

#[cfg(not(windows))]
fn open_path_in_os(path: &Path) -> Result<(), &'static str> {
    #[cfg(target_os = "macos")]
    let prog = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let prog = "xdg-open";
    #[cfg(not(unix))]
    return Err("FILE_INTAKE_DESKTOP_ONLY");

    #[cfg(unix)]
    std::process::Command::new(prog)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|_| "FILE_INTAKE_OPEN_FAILED")
}

fn open_replica_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    replica_id: String,
    authorized_projects: Vec<String>,
) -> Result<(), &'static str> {
    let private_dir = private_root_dir(app)?;
    let (files, trusted_projects) =
        open_intake_with_trusted_projects(app_arc, &private_dir, &authorized_projects)?;
    if trusted_projects.is_empty() {
        return Err("FILE_INTAKE_UNAUTHORIZED");
    }

    let replica = files
        .get_replica(&replica_id)
        .map_err(map_intake_err)?
        .ok_or("FILE_INTAKE_NOT_FOUND")?;
    let ver = files
        .get_version(&replica.version_id)
        .map_err(map_intake_err)?
        .ok_or("FILE_INTAKE_NOT_FOUND")?;
    let res = files
        .get_resource(&ver.resource_id)
        .map_err(map_intake_err)?
        .ok_or("FILE_INTAKE_NOT_FOUND")?;
    let is_allowed = res
        .project_id
        .as_deref()
        .is_some_and(|p| trusted_projects.iter().any(|a| a == p));
    if !is_allowed {
        return Err("FILE_INTAKE_UNAUTHORIZED");
    }
    if replica.availability != ReplicaAvailability::Available {
        return Err("FILE_INTAKE_REPLICA_UNAVAILABLE");
    }
    let path = local_path_from_uri(&replica.location_uri).map_err(map_intake_err)?;
    inspect_source_file(&path).map_err(map_intake_err)?;
    open_path_in_os(&path)
}

#[tauri::command]
pub async fn app_file_intake_open_replica<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    replica_id: String,
    authorized_projects: Vec<String>,
) -> Result<(), &'static str> {
    desktop_only()?;
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        open_replica_blocking(&app, &app_arc, replica_id, authorized_projects)
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

fn undo_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    target_action_id: String,
    restore_to_alternate_path: Option<String>,
) -> Result<UndoOutcomeDto, &'static str> {
    let private_dir = private_root_dir(app)?;
    let mut files = open_intake_from_arc(app_arc, &private_dir)?;
    let ts = unix_ms()?;
    let undo_id = fresh_id("undo");
    let dec_id = fresh_id("udec");
    let pend_id = fresh_id("upend");
    let alt = restore_to_alternate_path
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    match files.undo_archive_action(&UndoArchiveRequest {
        undo_action_id: undo_id.clone(),
        batch_id: fresh_id("ubatch"),
        target_action_id,
        decision_id: dec_id,
        return_pending_decision_id: Some(pend_id),
        restore_to_alternate_path: alt,
        timestamp: ts,
    }) {
        Ok(out) => {
            let stage = match out.undo_journal.stage {
                ActionStage::Committed => "committed",
                ActionStage::ConflictPaused => "conflict_paused",
                ActionStage::Failed => "failed",
                _ => "pending",
            };
            Ok(UndoOutcomeDto {
                undo_action_id: out.undo_journal.id,
                stage: stage.into(),
                failure_code: out.undo_journal.failure_code,
                restored_path: out
                    .restored_uri
                    .and_then(|u| local_path_from_uri(&u).ok())
                    .map(|p| p.to_string_lossy().to_string()),
            })
        }
        Err(err) => {
            if let Ok(Some(act)) = files.get_action(&undo_id) {
                if act.stage == ActionStage::ConflictPaused {
                    return Ok(UndoOutcomeDto {
                        undo_action_id: act.id,
                        stage: "conflict_paused".into(),
                        failure_code: act.failure_code,
                        restored_path: None,
                    });
                }
            }
            Err(map_intake_err(err))
        }
    }
}

#[tauri::command]
pub async fn app_file_intake_undo<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    target_action_id: String,
    restore_to_alternate_path: Option<String>,
) -> Result<UndoOutcomeDto, &'static str> {
    desktop_only()?;
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        undo_blocking(&app, &app_arc, target_action_id, restore_to_alternate_path)
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

fn reconcile_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
) -> Result<ReconcileReportDto, &'static str> {
    let private_dir = private_root_dir(app)?;
    let mut files = open_intake_from_arc(app_arc, &private_dir)?;
    let report: ReconcileReport = files
        .reconcile_incomplete_actions(unix_ms()?)
        .map_err(map_intake_err)?;
    Ok(ReconcileReportDto {
        failed_uncommitted: report.failed_uncommitted,
        backfilled_committed: report.backfilled_committed,
        conflict_paused: report.conflict_paused,
    })
}

#[tauri::command]
pub async fn app_file_intake_reconcile<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    intake_state: State<'_, FileIntakeState>,
) -> Result<ReconcileReportDto, &'static str> {
    desktop_only()?;
    {
        let mut guard = intake_state
            .coordinator
            .lock()
            .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?;
        if guard.reconciling || !guard.active_batches.is_empty() {
            return Err("FILE_INTAKE_CONFLICT");
        }
        guard.reconciling = true;
    }
    let rec_guard = ReconcileGuard {
        registry: intake_state.coordinator.clone(),
    };
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = rec_guard;
        reconcile_blocking(&app, &app_arc)
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}

fn remember_rule_blocking<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    app_arc: &Arc<Mutex<Option<bob_kernel::app::LocalApp>>>,
    scope: String,
    keyword: String,
    project_id: String,
    category: String,
    suggested_subpath: Option<String>,
) -> Result<TriageRuleDto, &'static str> {
    let parsed_scope = match scope.as_str() {
        "project" => RuleScope::Project,
        _ => RuleScope::User,
    };
    let private_dir = private_root_dir(app)?;
    let mut files = open_intake_from_arc(app_arc, &private_dir)?;
    let rule = files
        .upsert_triage_rule(&NewTriageRule {
            id: fresh_id("rule"),
            scope: parsed_scope,
            keyword,
            project_id,
            category,
            suggested_subpath: suggested_subpath.filter(|s| !s.trim().is_empty()),
            hit_count: 1,
            timestamp: unix_ms()?,
        })
        .map_err(map_intake_err)?;
    Ok(TriageRuleDto {
        id: rule.id,
        scope: match rule.scope {
            RuleScope::User => "user".into(),
            RuleScope::Project => "project".into(),
        },
        keyword: rule.keyword,
        project_id: rule.project_id,
        category: rule.category,
        suggested_subpath: rule.suggested_subpath,
        hit_count: rule.hit_count,
    })
}

#[tauri::command]
pub async fn app_file_intake_remember_rule<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    app_state: State<'_, crate::AppState>,
    scope: String,
    keyword: String,
    project_id: String,
    category: String,
    suggested_subpath: Option<String>,
) -> Result<TriageRuleDto, &'static str> {
    desktop_only()?;
    let app_arc = app_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        remember_rule_blocking(
            &app,
            &app_arc,
            scope,
            keyword,
            project_id,
            category,
            suggested_subpath,
        )
    })
    .await
    .map_err(|_| "FILE_INTAKE_STORAGE_UNAVAILABLE")?
}
