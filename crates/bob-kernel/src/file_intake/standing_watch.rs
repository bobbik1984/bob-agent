//! Standing delegation watches, incremental folder intake, and honest
//! coverage/gap reporting (`WP-P1.3`, `BOB-D-022` & `BOB-D-025`).
//!
//! All state lives strictly inside the isolated `file-intake.sqlite3` database
//! and never touches `kernel.sqlite` or `kb_fts`.

use super::fs_ops::{hash_open_file_cancellable, inspect_open_file, validate_local_managed_dir};
use super::search_and_undo;
use super::types::{require, valid_opt_str, valid_str};
use super::{FileIntake, IntakeError, Result, SensitivityClass};
use crate::outbox::digest;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

pub const DEFAULT_MAX_DEPTH: i64 = 4;
pub const DEFAULT_MAX_FILES_PER_SCAN: i64 = 500;

pub const WATCH_ACTION_NEW: &str = "new";
pub const WATCH_ACTION_UPDATED: &str = "updated";
pub const WATCH_ACTION_VERIFIED_UNCHANGED: &str = "verified_unchanged";

#[cfg(windows)]
const WIN_SYNC_PLACEHOLDER_ATTRS: u32 =
    0x0000_1000 | 0x0004_0000 | 0x0008_0000 | 0x0010_0000 | 0x0040_0000;

const SYNC_ROOT_MARKERS: &[&str] = &[
    ".stfolder",
    ".stignore",
    ".stversions",
    ".dropbox",
    ".dropbox.attr",
    ".849C9593-D756-4E56-8D6E-42412F2A707B",
    ".icloud",
    ".tmp.drivedownload",
    ".tmp.driveupload",
    "desktop.ini.tmp",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchState {
    Active,
    Paused,
    Revoked,
}

impl WatchState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Revoked => "revoked",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            "revoked" => Ok(Self::Revoked),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchScanStatus {
    Succeeded,
    Partial,
    Failed,
    SkippedPaused,
    SkippedRevoked,
    SkippedExpired,
}

impl WatchScanStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::SkippedPaused => "skipped_paused",
            Self::SkippedRevoked => "skipped_revoked",
            Self::SkippedExpired => "skipped_expired",
        }
    }

    pub(super) fn parse(raw: &str) -> rusqlite::Result<Self> {
        match raw {
            "succeeded" => Ok(Self::Succeeded),
            "partial" => Ok(Self::Partial),
            "failed" => Ok(Self::Failed),
            "skipped_paused" => Ok(Self::SkippedPaused),
            "skipped_revoked" => Ok(Self::SkippedRevoked),
            "skipped_expired" => Ok(Self::SkippedExpired),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }

    pub fn is_full_coverage(self) -> bool {
        matches!(self, Self::Succeeded)
    }

    pub fn is_partial_coverage(self) -> bool {
        matches!(self, Self::Partial)
    }

    pub fn has_observations(self) -> bool {
        matches!(self, Self::Succeeded | Self::Partial)
    }
}

/// Private registration input for a standing watch. Deliberately omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct NewStandingWatch {
    pub id: String,
    pub root_path: PathBuf,
    pub project_id: Option<String>,
    pub purpose: String,
    pub allow_cloud_llm: bool,
    pub max_depth: i64,
    pub max_files_per_scan: i64,
    pub expires_at: Option<i64>,
    pub created_at: i64,
}

/// Private standing watch record. Deliberately omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct StandingWatch {
    pub id: String,
    pub root_path: String,
    pub project_id: Option<String>,
    pub purpose: String,
    pub state: WatchState,
    pub allow_cloud_llm: bool,
    pub max_depth: i64,
    pub max_files_per_scan: i64,
    pub expires_at: Option<i64>,
    pub last_scan_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Scan run counters and status summary (contains no filenames, paths, or hashes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchScanSummary {
    pub run_id: String,
    pub watch_id: String,
    pub started_at: i64,
    pub finished_at: i64,
    pub day_key: String,
    pub status: WatchScanStatus,
    pub seen_count: i64,
    pub new_count: i64,
    pub updated_count: i64,
    pub skipped_count: i64,
    pub error_reason: Option<String>,
}

/// Observed file entry inside a coverage report. Deliberately omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct WatchObservedItem {
    pub rel_path: String,
    pub resource_id: String,
    pub version_id: String,
    pub content_sha256: String,
    pub last_seen_at: i64,
    /// `"new"`, `"updated"`, or `"verified_unchanged"`.
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingDayGap {
    pub day_key: String,
    pub reason: String,
}

/// Honest coverage and gap report for a standing watch. Deliberately omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct WatchCoverageReport {
    pub watch_id: String,
    pub root_path: String,
    pub state: WatchState,
    pub project_id: Option<String>,
    pub items_observed: Vec<WatchObservedItem>,
    /// Days with at least one full (`succeeded`) scan.
    pub covered_days: Vec<String>,
    /// Days with only `partial` scan coverage (e.g., `max_files_per_scan` cap or I/O skip).
    pub partial_days: Vec<String>,
    /// Days with neither full nor partial scan coverage.
    pub missing_days: Vec<MissingDayGap>,
    pub blind_spots: Vec<String>,
}

struct ScannedFile {
    rel_path: String,
    file_name: String,
    content_sha256: String,
    byte_len: i64,
    mtime_ms: i64,
}

struct WalkOutcome {
    files: Vec<ScannedFile>,
    skipped_count: i64,
    partial_reason: Option<&'static str>,
}

struct RunObservationRecord {
    rel_path: String,
    resource_id: String,
    version_id: String,
    content_sha256: String,
    action: &'static str,
}

fn strip_windows_verbatim(path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let raw = path.to_str().ok_or(IntakeError::Invalid)?;
        if raw.starts_with(r"\\?\UNC\") || raw.starts_with(r"\\.\") {
            return Err(IntakeError::Invalid);
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return Ok(PathBuf::from(rest));
        }
    }
    Ok(path.to_path_buf())
}

fn is_sync_root_segment(segment_lower: &str) -> bool {
    matches!(
        segment_lower,
        "onedrive"
            | "onedrivecommercial"
            | "onedriveconsumer"
            | "google drive"
            | "googledrive"
            | "my drive"
            | "mydrive"
            | "dropbox"
            | "iclouddrive"
            | "icloud drive"
            | "mobile documents"
            | "syncthing"
            | "box sync"
            | "nextcloud"
            | "owncloud"
    ) || segment_lower.starts_with("onedrive -")
        || segment_lower.starts_with("onedrive_")
        || segment_lower.starts_with("dropbox (")
}

fn check_no_sync_path_segments(path: &Path) -> Result<()> {
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            let low = seg.to_string_lossy().trim().to_ascii_lowercase();
            if is_sync_root_segment(&low) {
                return Err(IntakeError::SyncedOrCloudDirectory);
            }
        }
    }
    Ok(())
}

fn check_not_unc_or_relative(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(IntakeError::Invalid);
    }
    let raw = path.to_str().ok_or(IntakeError::Invalid)?;
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(IntakeError::Invalid);
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if raw.starts_with(r"\\?\UNC\") || raw.starts_with(r"\\.\") {
            return Err(IntakeError::Invalid);
        }
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            match prefix.kind() {
                Prefix::UNC(_, _)
                | Prefix::VerbatimUNC(_, _)
                | Prefix::DeviceNS(_) => return Err(IntakeError::Invalid),
                _ => {}
            }
        }
    }
    Ok(())
}

fn canonical_compare_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        raw.replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        let trimmed = raw.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        }
    }
}

fn path_is_same_or_ancestor(candidate: &Path, descendant: &Path) -> bool {
    let c = canonical_compare_key(candidate);
    let d = canonical_compare_key(descendant);
    if c == d {
        return true;
    }
    #[cfg(windows)]
    let sep = '\\';
    #[cfg(not(windows))]
    let sep = '/';

    if c.ends_with(sep) {
        d.starts_with(&c)
    } else {
        d.starts_with(&c) && d.as_bytes().get(c.len()) == Some(&(sep as u8))
    }
}

fn check_not_overly_broad_root(normalized: &Path) -> Result<()> {
    let normals: Vec<String> = normalized
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();

    // Reject filesystem / drive root (e.g., `/`, `C:\`, `D:\`).
    if normals.is_empty() {
        return Err(IntakeError::Invalid);
    }

    // Reject well-known overly broad OS/system/user roots.
    #[cfg(windows)]
    {
        if normals.len() == 1
            && matches!(
                normals[0].as_str(),
                "users"
                    | "windows"
                    | "program files"
                    | "program files (x86)"
                    | "programdata"
                    | "system volume information"
                    | "$recycle.bin"
            )
        {
            return Err(IntakeError::Invalid);
        }
    }

    #[cfg(not(windows))]
    {
        if normals.len() == 1
            && matches!(
                normals[0].as_str(),
                "home"
                    | "users"
                    | "root"
                    | "etc"
                    | "var"
                    | "usr"
                    | "bin"
                    | "sbin"
                    | "lib"
                    | "lib64"
                    | "opt"
                    | "proc"
                    | "sys"
                    | "dev"
                    | "tmp"
                    | "system"
                    | "library"
                    | "applications"
            )
        {
            return Err(IntakeError::Invalid);
        }
        if normals.len() == 2
            && normals[0] == "private"
            && matches!(normals[1].as_str(), "tmp" | "var")
        {
            return Err(IntakeError::Invalid);
        }
    }

    // Reject home root itself or any ancestor of home (e.g., `C:\Users`, `/home`, `~`).
    for var in ["USERPROFILE", "HOME"] {
        if let Some(home_raw) = std::env::var_os(var) {
            let home_path = PathBuf::from(home_raw);
            if home_path.is_absolute() {
                let norm_home = match fs::canonicalize(&home_path) {
                    Ok(c) => strip_windows_verbatim(&c).unwrap_or(home_path),
                    Err(_) => home_path,
                };
                if path_is_same_or_ancestor(normalized, &norm_home) {
                    return Err(IntakeError::Invalid);
                }
            }
        }
    }

    Ok(())
}

/// Validates and canonicalizes a local watch root directory (fail-closed).
pub fn validate_watch_root_path(root_path: &Path) -> Result<PathBuf> {
    check_not_unc_or_relative(root_path)?;

    let link_meta = fs::symlink_metadata(root_path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IntakeError::NotFound
        } else {
            IntakeError::Storage
        }
    })?;
    if link_meta.is_symlink() {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = link_meta.file_attributes();
        if attrs & 0x400 != 0 {
            return Err(IntakeError::ReparseOrLinkDirectory);
        }
        if attrs & WIN_SYNC_PLACEHOLDER_ATTRS != 0 {
            return Err(IntakeError::SyncedOrCloudDirectory);
        }
    }
    if !link_meta.is_dir() {
        return Err(IntakeError::Invalid);
    }

    check_no_sync_path_segments(root_path)?;
    validate_local_managed_dir(root_path)?;

    let canon = fs::canonicalize(root_path).map_err(|_| IntakeError::Storage)?;
    let normalized = strip_windows_verbatim(&canon)?;
    check_no_sync_path_segments(&normalized)?;
    check_not_overly_broad_root(&normalized)?;

    Ok(normalized)
}

fn dir_has_sync_markers(dir: &Path) -> bool {
    for marker in SYNC_ROOT_MARKERS {
        if fs::symlink_metadata(dir.join(marker)).is_ok() {
            return true;
        }
    }
    false
}

fn should_skip_entry_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('.') || name.starts_with("~$") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tmp") || lower.ends_with(".part")
}

fn meta_is_link_or_cloud(meta: &fs::Metadata) -> bool {
    if meta.is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = meta.file_attributes();
        if attrs & 0x400 != 0 || attrs & WIN_SYNC_PLACEHOLDER_ATTRS != 0 {
            return true;
        }
    }
    false
}

fn category_for_filename(name: &str) -> &'static str {
    let ext = match name.rsplit_once('.') {
        Some((_, e)) => e.trim().to_ascii_lowercase(),
        None => String::new(),
    };
    match ext.as_str() {
        "pdf" | "doc" | "docx" | "ppt" | "pptx" | "txt" | "md" => "doc",
        "xlsx" | "xlsm" | "xlsb" | "xls" | "csv" | "tsv" => "table",
        "dwg" | "dxf" | "dwt" | "dws" | "dgn" | "ctb" | "stb" | "shx" => "cad",
        "png" | "jpg" | "jpeg" | "webp" | "heic" | "tif" | "tiff" | "avif" | "bmp" => "image",
        "blend" | "skp" | "max" | "3dm" | "glb" | "fbx" | "obj" | "gltf" => "model",
        "zip" | "7z" | "rar" | "tar" | "gz" | "iso" => "package",
        _ => "other",
    }
}

fn validate_contained_subdir(dir: &Path, canonical_watch_root: &Path) -> Result<PathBuf> {
    let meta = fs::symlink_metadata(dir).map_err(|_| IntakeError::Storage)?;
    if meta_is_link_or_cloud(&meta) || !meta.is_dir() {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    if dir_has_sync_markers(dir) {
        return Err(IntakeError::SyncedOrCloudDirectory);
    }
    check_no_sync_path_segments(dir)?;
    validate_local_managed_dir(dir)?;

    let canon_subdir = fs::canonicalize(dir).map_err(|_| IntakeError::Storage)?;
    if !canon_subdir.starts_with(canonical_watch_root) {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    let norm_subdir = strip_windows_verbatim(&canon_subdir)?;
    check_no_sync_path_segments(&norm_subdir)?;
    Ok(canon_subdir)
}

fn validate_ancestor_chain(parent: &Path, canonical_watch_root: &Path) -> Result<()> {
    let mut cur = parent;
    loop {
        let canon_cur = validate_contained_subdir(cur, canonical_watch_root)?;
        if canon_cur == canonical_watch_root {
            return Ok(());
        }
        match cur.parent() {
            Some(next) if !next.as_os_str().is_empty() && next != cur => {
                cur = next;
            }
            _ => return Err(IntakeError::ReparseOrLinkDirectory),
        }
    }
}

fn hash_regular_watch_file(
    path: &Path,
    parent: &Path,
    canonical_watch_root: &Path,
) -> Result<(String, i64, i64)> {
    // Revalidate entire ancestor chain up to canonical_watch_root BEFORE opening file.
    validate_ancestor_chain(parent, canonical_watch_root)?;

    let meta = fs::symlink_metadata(path).map_err(|_| IntakeError::Storage)?;
    if meta_is_link_or_cloud(&meta) || !meta.is_file() {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    let canon_file = fs::canonicalize(path).map_err(|_| IntakeError::Storage)?;
    if !canon_file.starts_with(canonical_watch_root) {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    let norm_file = strip_windows_verbatim(&canon_file)?;
    check_no_sync_path_segments(&norm_file)?;

    let mut file = open_regular_nofollow(path)?;
    let snap = inspect_open_file(&file, parent)?;
    let (sha, read_len) = hash_open_file_cancellable(&mut file, None)?;
    let post_snap = inspect_open_file(&file, parent)?;
    if post_snap != snap || read_len != snap.byte_len {
        return Err(IntakeError::SourceChanged);
    }
    // Revalidate ancestor chain & canonical containment AFTER hashing to close TOCTOU swaps.
    validate_ancestor_chain(parent, canonical_watch_root)?;
    let post_meta = fs::symlink_metadata(path).map_err(|_| IntakeError::SourceChanged)?;
    if meta_is_link_or_cloud(&post_meta) || !post_meta.is_file() {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    let post_canon = fs::canonicalize(path).map_err(|_| IntakeError::SourceChanged)?;
    if post_canon != canon_file || !post_canon.starts_with(canonical_watch_root) {
        return Err(IntakeError::SourceChanged);
    }

    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    let byte_len = i64::try_from(snap.byte_len).map_err(|_| IntakeError::Invalid)?;
    Ok((sha, byte_len, mtime_ms))
}

fn open_regular_nofollow(path: &Path) -> Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| IntakeError::Storage)
    }
    #[cfg(all(not(windows), unix))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        let flags = 0o400000; // O_NOFOLLOW
        #[cfg(target_os = "macos")]
        let flags = 0x0100; // O_NOFOLLOW
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let flags = 0;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path)
            .map_err(|_| IntakeError::Storage)
    }
    #[cfg(not(any(windows, unix)))]
    {
        File::open(path).map_err(|_| IntakeError::Storage)
    }
}

fn walk_watch_directory(
    root: &Path,
    canonical_watch_root: &Path,
    max_depth: i64,
    max_files_per_scan: i64,
) -> Result<WalkOutcome> {
    let mut files = Vec::new();
    let mut skipped_count: i64 = 0;
    let mut partial_reason: Option<&'static str> = None;

    #[allow(clippy::too_many_arguments)]
    fn recurse(
        dir: &Path,
        canonical_watch_root: &Path,
        rel_prefix: &str,
        depth: i64,
        max_depth: i64,
        max_files_per_scan: i64,
        files: &mut Vec<ScannedFile>,
        skipped_count: &mut i64,
        partial_reason: &mut Option<&'static str>,
    ) -> Result<()> {
        let rd = fs::read_dir(dir).map_err(|_| IntakeError::Storage)?;
        let mut entries = Vec::new();
        for item in rd {
            match item {
                Ok(e) => entries.push(e),
                Err(_) => {
                    *skipped_count += 1;
                    if partial_reason.is_none() {
                        *partial_reason = Some("entry_read_error");
                    }
                }
            }
        }
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            let name_os = entry.file_name();
            let Some(name_str) = name_os.to_str() else {
                *skipped_count += 1;
                continue;
            };
            if should_skip_entry_name(name_str) || !valid_str(name_str) {
                *skipped_count += 1;
                continue;
            }
            if is_sync_root_segment(&name_str.trim().to_ascii_lowercase()) {
                *skipped_count += 1;
                continue;
            }

            let entry_path = entry.path();
            let meta = match fs::symlink_metadata(&entry_path) {
                Ok(m) => m,
                Err(_) => {
                    *skipped_count += 1;
                    if partial_reason.is_none() {
                        *partial_reason = Some("metadata_read_error");
                    }
                    continue;
                }
            };
            if meta_is_link_or_cloud(&meta) {
                *skipped_count += 1;
                continue;
            }

            let rel_path = if rel_prefix.is_empty() {
                name_str.to_string()
            } else {
                format!("{rel_prefix}/{name_str}")
            };

            if meta.is_dir() {
                // Validate EVERY nested subdirectory for sync roots, markers, reparse points, and containment.
                if validate_contained_subdir(&entry_path, canonical_watch_root).is_err() {
                    *skipped_count += 1;
                    continue;
                }
                if depth < max_depth {
                    if recurse(
                        &entry_path,
                        canonical_watch_root,
                        &rel_path,
                        depth + 1,
                        max_depth,
                        max_files_per_scan,
                        files,
                        skipped_count,
                        partial_reason,
                    )
                    .is_err()
                    {
                        *skipped_count += 1;
                        if partial_reason.is_none() {
                            *partial_reason = Some("subdir_read_error");
                        }
                    }
                } else {
                    *skipped_count += 1;
                }
            } else if meta.is_file() {
                if (files.len() as i64) >= max_files_per_scan {
                    *skipped_count += 1;
                    *partial_reason = Some("max_files_per_scan_reached");
                    continue;
                }
                match hash_regular_watch_file(&entry_path, dir, canonical_watch_root) {
                    Ok((content_sha256, byte_len, mtime_ms)) => {
                        files.push(ScannedFile {
                            rel_path,
                            file_name: name_str.to_string(),
                            content_sha256,
                            byte_len,
                            mtime_ms,
                        });
                    }
                    Err(IntakeError::ReparseOrLinkDirectory | IntakeError::SyncedOrCloudDirectory) => {
                        *skipped_count += 1;
                    }
                    Err(_) => {
                        *skipped_count += 1;
                        if partial_reason.is_none() {
                            *partial_reason = Some("file_read_or_changed_error");
                        }
                    }
                }
            } else {
                *skipped_count += 1;
            }
        }
        Ok(())
    }

    recurse(
        root,
        canonical_watch_root,
        "",
        0,
        max_depth,
        max_files_per_scan,
        &mut files,
        &mut skipped_count,
        &mut partial_reason,
    )?;

    Ok(WalkOutcome {
        files,
        skipped_count,
        partial_reason,
    })
}

fn error_reason_for_root_failure(err: &IntakeError) -> &'static str {
    match err {
        IntakeError::ReparseOrLinkDirectory => "root_reparse_or_symlink",
        IntakeError::SyncedOrCloudDirectory => "root_synced_or_cloud",
        IntakeError::NotFound => "root_missing",
        IntakeError::Invalid => "root_invalid",
        _ => "root_unreadable",
    }
}

fn watch_gate_status(watch: &StandingWatch, now_ms: i64) -> Option<(WatchScanStatus, &'static str)> {
    if watch.state == WatchState::Revoked {
        return Some((WatchScanStatus::SkippedRevoked, "watch_revoked"));
    }
    if watch.state == WatchState::Paused {
        return Some((WatchScanStatus::SkippedPaused, "watch_paused"));
    }
    if watch.expires_at.is_some_and(|e| now_ms >= e) {
        return Some((WatchScanStatus::SkippedExpired, "watch_expired"));
    }
    None
}

impl FileIntake {
    /// Registers a new explicitly authorized standing watch over a local directory.
    pub fn register_standing_watch(
        &mut self,
        input: &NewStandingWatch,
    ) -> Result<StandingWatch> {
        require(
            valid_str(&input.id)
                && valid_opt_str(&input.project_id)
                && valid_str(&input.purpose)
                && input.max_depth >= 0
                && input.max_files_per_scan >= 1
                && input.created_at >= 0
                && input.expires_at.is_none_or(|e| e >= 0),
        )?;

        let normalized = validate_watch_root_path(&input.root_path)?;
        let root_path_str = normalized
            .to_str()
            .ok_or(IntakeError::Invalid)?
            .to_string();
        require(valid_str(&root_path_str))?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM standing_watches WHERE id=?1)",
            [&input.id],
            |r| r.get(0),
        )?;
        if id_exists {
            return Err(IntakeError::Conflict);
        }

        // Prevent duplicate watches on the same root (case-insensitive on Windows).
        let candidate_key = canonical_compare_key(&normalized);
        let existing_roots: Vec<String> = {
            let mut stmt = tx.prepare("SELECT root_path FROM standing_watches")?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows
        };
        if existing_roots
            .iter()
            .any(|existing| canonical_compare_key(Path::new(existing)) == candidate_key)
        {
            return Err(IntakeError::Conflict);
        }

        tx.execute(
            "INSERT INTO standing_watches
                (id, root_path, project_id, purpose, state, allow_cloud_llm,
                 max_depth, max_files_per_scan, expires_at, last_scan_at,
                 created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7, ?8, NULL, ?9, ?9)",
            params![
                input.id,
                root_path_str,
                input.project_id,
                input.purpose,
                if input.allow_cloud_llm { 1_i64 } else { 0_i64 },
                input.max_depth,
                input.max_files_per_scan,
                input.expires_at,
                input.created_at,
            ],
        )?;
        let created = Self::read_standing_watch(&tx, &input.id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn get_standing_watch(&self, watch_id: &str) -> Result<Option<StandingWatch>> {
        require(valid_str(watch_id))?;
        Self::read_standing_watch(&self.db, watch_id)
    }

    pub fn list_standing_watches(&self) -> Result<Vec<StandingWatch>> {
        let mut stmt = self.db.prepare(
            "SELECT id, root_path, project_id, purpose, state, allow_cloud_llm,
                    max_depth, max_files_per_scan, expires_at, last_scan_at,
                    created_at, updated_at
             FROM standing_watches
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], Self::decode_standing_watch)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_watch_scan_runs(&self, watch_id: &str) -> Result<Vec<WatchScanSummary>> {
        require(valid_str(watch_id))?;
        let mut stmt = self.db.prepare(
            "SELECT id, watch_id, started_at, finished_at, day_key, status,
                    seen_count, new_count, updated_count, skipped_count, error_reason
             FROM watch_scan_runs
             WHERE watch_id=?1
             ORDER BY started_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([watch_id], Self::decode_scan_run)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Pauses an active watch without touching any user source files.
    pub fn pause_watch(&mut self, watch_id: &str, updated_at: i64) -> Result<StandingWatch> {
        require(valid_str(watch_id) && updated_at >= 0)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = Self::read_standing_watch(&tx, watch_id)?.ok_or(IntakeError::NotFound)?;
        if existing.state == WatchState::Revoked {
            return Err(IntakeError::InvalidTransition);
        }
        require(updated_at >= existing.updated_at)?;
        tx.execute(
            "UPDATE standing_watches SET state='paused', updated_at=?2 WHERE id=?1",
            params![watch_id, updated_at],
        )?;
        let updated = Self::read_standing_watch(&tx, watch_id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(updated)
    }

    /// Resumes a paused watch. Permanently revoked watches MUST return `InvalidTransition`.
    pub fn resume_watch(&mut self, watch_id: &str, updated_at: i64) -> Result<StandingWatch> {
        require(valid_str(watch_id) && updated_at >= 0)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = Self::read_standing_watch(&tx, watch_id)?.ok_or(IntakeError::NotFound)?;
        if existing.state == WatchState::Revoked {
            return Err(IntakeError::InvalidTransition);
        }
        require(updated_at >= existing.updated_at)?;
        tx.execute(
            "UPDATE standing_watches SET state='active', updated_at=?2 WHERE id=?1",
            params![watch_id, updated_at],
        )?;
        let updated = Self::read_standing_watch(&tx, watch_id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(updated)
    }

    /// Permanently revokes a watch without deleting or modifying any user source files.
    pub fn revoke_watch(&mut self, watch_id: &str, updated_at: i64) -> Result<StandingWatch> {
        require(valid_str(watch_id) && updated_at >= 0)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = Self::read_standing_watch(&tx, watch_id)?.ok_or(IntakeError::NotFound)?;
        require(updated_at >= existing.updated_at)?;
        tx.execute(
            "UPDATE standing_watches SET state='revoked', updated_at=?2 WHERE id=?1",
            params![watch_id, updated_at],
        )?;
        let updated = Self::read_standing_watch(&tx, watch_id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(updated)
    }

    /// Runs an incremental folder intake scan for a standing watch.
    pub fn scan_standing_watch(
        &mut self,
        watch_id: &str,
        now_ms: i64,
        day_key: &str,
    ) -> Result<WatchScanSummary> {
        let scan_started = Instant::now();
        require(valid_str(watch_id) && now_ms >= 0 && valid_str(day_key))?;
        let watch = Self::read_standing_watch(&self.db, watch_id)?.ok_or(IntakeError::NotFound)?;

        // Gate 1: paused / revoked / expired MUST short-circuit WITHOUT reading the directory.
        if let Some((status, reason)) = watch_gate_status(&watch, now_ms) {
            return self.record_short_circuit_run(watch_id, now_ms, day_key, status, Some(reason));
        }

        // Gate 2: re-verify root_path safety on every scan (in case replaced by symlink/junction).
        let stored_root = PathBuf::from(&watch.root_path);
        let validated_root = match validate_watch_root_path(&stored_root) {
            Ok(norm) => {
                if canonical_compare_key(&norm) != canonical_compare_key(&stored_root) {
                    return self.record_short_circuit_run(
                        watch_id,
                        now_ms,
                        day_key,
                        WatchScanStatus::Failed,
                        Some("root_path_target_changed"),
                    );
                }
                norm
            }
            Err(err) => {
                return self.record_short_circuit_run(
                    watch_id,
                    now_ms,
                    day_key,
                    WatchScanStatus::Failed,
                    Some(error_reason_for_root_failure(&err)),
                );
            }
        };
        let canonical_watch_root = match fs::canonicalize(&validated_root) {
            Ok(c) => c,
            Err(_) => {
                return self.record_short_circuit_run(
                    watch_id,
                    now_ms,
                    day_key,
                    WatchScanStatus::Failed,
                    Some("root_unreadable"),
                );
            }
        };

        // Walk filesystem safely before opening write transaction.
        let walk = match walk_watch_directory(
            &validated_root,
            &canonical_watch_root,
            watch.max_depth,
            watch.max_files_per_scan,
        ) {
            Ok(outcome) => outcome,
            Err(_) => {
                return self.record_short_circuit_run(
                    watch_id,
                    now_ms,
                    day_key,
                    WatchScanStatus::Failed,
                    Some("root_walk_io_error"),
                );
            }
        };

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Gate 3: re-check watch state & fresh elapsed expiration inside commit transaction
        // right before writing any rows.
        let elapsed_ms = i64::try_from(scan_started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let effective_now_ms = now_ms.saturating_add(elapsed_ms);
        let current_watch =
            Self::read_standing_watch(&tx, watch_id)?.ok_or(IntakeError::NotFound)?;
        if let Some((status, reason)) = watch_gate_status(&current_watch, effective_now_ms) {
            let summary = Self::insert_short_circuit_run_tx(
                &tx,
                watch_id,
                effective_now_ms,
                day_key,
                status,
                Some(reason),
            )?;
            tx.commit()?;
            return Ok(summary);
        }

        let mut new_count: i64 = 0;
        let mut updated_count: i64 = 0;
        let seen_count = walk.files.len() as i64;
        let mut run_observations: Vec<RunObservationRecord> = Vec::with_capacity(walk.files.len());

        for file in &walk.files {
            let existing_obs: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT content_sha256, resource_id, version_id
                     FROM watch_observations
                     WHERE watch_id=?1 AND rel_path=?2",
                    params![watch_id, &file.rel_path],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;

            match existing_obs {
                None => {
                    let res_id = Self::allocate_watch_resource_id(&tx, watch_id, &file.rel_path)?;
                    let ver_id = Self::allocate_watch_version_id(
                        &tx,
                        watch_id,
                        &file.rel_path,
                        1,
                        now_ms,
                        &file.content_sha256,
                    )?;
                    let category = category_for_filename(&file.file_name);
                    tx.execute(
                        "INSERT INTO resources
                            (id, owner_instance, revision, project_id, canonical_name, category,
                             sensitivity, created_at, updated_at)
                         VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?7)",
                        params![
                            &res_id,
                            &self.owner_id,
                            &current_watch.project_id,
                            &file.file_name,
                            category,
                            SensitivityClass::LocalStandard.as_str(),
                            now_ms,
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO resource_versions
                            (id, resource_id, parent_version_id, version_label, content_sha256,
                             byte_len, artifact_version_ref, created_at)
                         VALUES (?1, ?2, NULL, 'V1', ?3, ?4, NULL, ?5)",
                        params![
                            &ver_id,
                            &res_id,
                            &file.content_sha256,
                            file.byte_len,
                            now_ms,
                        ],
                    )?;
                    search_and_undo::refresh_search_doc_tx(&tx, &res_id, None, now_ms)?;
                    tx.execute(
                        "INSERT INTO watch_observations
                            (watch_id, rel_path, content_sha256, byte_len, mtime_ms,
                             resource_id, version_id, first_seen_at, last_seen_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                        params![
                            watch_id,
                            &file.rel_path,
                            &file.content_sha256,
                            file.byte_len,
                            file.mtime_ms,
                            &res_id,
                            &ver_id,
                            now_ms,
                        ],
                    )?;
                    run_observations.push(RunObservationRecord {
                        rel_path: file.rel_path.clone(),
                        resource_id: res_id,
                        version_id: ver_id,
                        content_sha256: file.content_sha256.clone(),
                        action: WATCH_ACTION_NEW,
                    });
                    new_count += 1;
                }
                Some((prev_sha, resource_id, prev_version_id)) => {
                    if prev_sha == file.content_sha256 {
                        tx.execute(
                            "UPDATE watch_observations
                             SET last_seen_at=?3, mtime_ms=?4
                             WHERE watch_id=?1 AND rel_path=?2",
                            params![watch_id, &file.rel_path, now_ms, file.mtime_ms],
                        )?;
                        run_observations.push(RunObservationRecord {
                            rel_path: file.rel_path.clone(),
                            resource_id,
                            version_id: prev_version_id,
                            content_sha256: file.content_sha256.clone(),
                            action: WATCH_ACTION_VERIFIED_UNCHANGED,
                        });
                    } else {
                        let existing_ver_count: i64 = tx.query_row(
                            "SELECT COUNT(*) FROM resource_versions WHERE resource_id=?1",
                            [&resource_id],
                            |r| r.get(0),
                        )?;
                        let next_num = existing_ver_count + 1;
                        let next_label = format!("V{next_num}");
                        let new_ver_id = Self::allocate_watch_version_id(
                            &tx,
                            watch_id,
                            &file.rel_path,
                            next_num,
                            now_ms,
                            &file.content_sha256,
                        )?;
                        tx.execute(
                            "INSERT INTO resource_versions
                                (id, resource_id, parent_version_id, version_label, content_sha256,
                                 byte_len, artifact_version_ref, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7)",
                            params![
                                &new_ver_id,
                                &resource_id,
                                &prev_version_id,
                                &next_label,
                                &file.content_sha256,
                                file.byte_len,
                                now_ms,
                            ],
                        )?;
                        tx.execute(
                            "UPDATE resources
                             SET revision = revision + 1, updated_at = MAX(updated_at, ?2)
                             WHERE id = ?1",
                            params![&resource_id, now_ms],
                        )?;
                        search_and_undo::refresh_search_doc_tx(&tx, &resource_id, None, now_ms)?;
                        tx.execute(
                            "UPDATE watch_observations
                             SET content_sha256=?3, byte_len=?4, mtime_ms=?5,
                                 version_id=?6, last_seen_at=?7
                             WHERE watch_id=?1 AND rel_path=?2",
                            params![
                                watch_id,
                                &file.rel_path,
                                &file.content_sha256,
                                file.byte_len,
                                file.mtime_ms,
                                &new_ver_id,
                                now_ms,
                            ],
                        )?;
                        run_observations.push(RunObservationRecord {
                            rel_path: file.rel_path.clone(),
                            resource_id,
                            version_id: new_ver_id,
                            content_sha256: file.content_sha256.clone(),
                            action: WATCH_ACTION_UPDATED,
                        });
                        updated_count += 1;
                    }
                }
            }
        }

        let status = if walk.partial_reason.is_some() {
            WatchScanStatus::Partial
        } else {
            WatchScanStatus::Succeeded
        };
        let error_reason = walk.partial_reason.map(|s| s.to_string());
        let run_id = Self::allocate_scan_run_id(&tx, watch_id, day_key, now_ms)?;

        tx.execute(
            "INSERT INTO watch_scan_runs
                (id, watch_id, started_at, finished_at, day_key, status,
                 seen_count, new_count, updated_count, skipped_count, error_reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                &run_id,
                watch_id,
                now_ms,
                effective_now_ms,
                day_key,
                status.as_str(),
                seen_count,
                new_count,
                updated_count,
                walk.skipped_count,
                &error_reason,
            ],
        )?;
        for obs in &run_observations {
            tx.execute(
                "INSERT INTO watch_run_observations
                    (run_id, rel_path, resource_id, version_id, content_sha256, action)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    &run_id,
                    &obs.rel_path,
                    &obs.resource_id,
                    &obs.version_id,
                    &obs.content_sha256,
                    obs.action,
                ],
            )?;
        }
        tx.execute(
            "UPDATE standing_watches
             SET last_scan_at = ?2, updated_at = MAX(updated_at, ?2)
             WHERE id = ?1",
            params![watch_id, effective_now_ms],
        )?;

        tx.commit()?;
        Ok(WatchScanSummary {
            run_id,
            watch_id: watch_id.to_string(),
            started_at: now_ms,
            finished_at: effective_now_ms,
            day_key: day_key.to_string(),
            status,
            seen_count,
            new_count,
            updated_count,
            skipped_count: walk.skipped_count,
            error_reason,
        })
    }

    /// Produces an honest coverage and gap report for a standing watch across `day_keys`.
    pub fn watch_coverage_report(
        &self,
        watch_id: &str,
        day_keys: &[String],
    ) -> Result<WatchCoverageReport> {
        require(valid_str(watch_id))?;
        for day in day_keys {
            require(valid_str(day))?;
        }
        let watch = Self::read_standing_watch(&self.db, watch_id)?.ok_or(IntakeError::NotFound)?;
        let all_runs = self.list_watch_scan_runs(watch_id)?;

        let mut runs_by_day: HashMap<&str, Vec<&WatchScanSummary>> = HashMap::new();
        for run in &all_runs {
            runs_by_day.entry(run.day_key.as_str()).or_default().push(run);
        }

        let mut seen_days = HashSet::new();
        let mut covered_days = Vec::new();
        let mut partial_days = Vec::new();
        let mut missing_days = Vec::new();
        let mut observation_run_ids: Vec<(String, i64)> = Vec::new();
        let mut partial_blind_spot_notes: Vec<String> = Vec::new();
        let mut total_skipped_in_range: i64 = 0;
        let mut any_partial_run = false;
        let mut any_file_cap_truncation = false;

        for day in day_keys {
            if !seen_days.insert(day.as_str()) {
                continue;
            }
            match runs_by_day.get(day.as_str()) {
                Some(day_runs) if day_runs.iter().any(|r| r.status.has_observations()) => {
                    let has_succeeded = day_runs.iter().any(|r| r.status.is_full_coverage());
                    let has_partial = day_runs.iter().any(|r| r.status.is_partial_coverage());
                    let latest_obs_is_partial = day_runs
                        .iter()
                        .rev()
                        .find(|r| r.status.has_observations())
                        .is_some_and(|r| r.status.is_partial_coverage());

                    let mut latest_partial_reason: Option<&str> = None;
                    for r in day_runs {
                        if r.status.has_observations() {
                            observation_run_ids.push((r.run_id.clone(), r.finished_at));
                            total_skipped_in_range += r.skipped_count;
                        }
                        if r.status.is_partial_coverage() {
                            any_partial_run = true;
                            if let Some(reason) = r.error_reason.as_deref() {
                                latest_partial_reason = Some(reason);
                                if reason.contains("max_files_per_scan") {
                                    any_file_cap_truncation = true;
                                }
                            }
                        }
                    }

                    // If the latest observation run on this day was partial/truncated, classify
                    // the day as partial_days rather than covered_days. And whenever ANY partial
                    // run occurred on the day (even if another run succeeded), surface it in
                    // blind_spots so truncation is never silently suppressed.
                    if has_succeeded && !latest_obs_is_partial {
                        covered_days.push(day.clone());
                    } else {
                        partial_days.push(day.clone());
                    }
                    if has_partial {
                        let reason_label = latest_partial_reason.unwrap_or("partial_scan");
                        partial_blind_spot_notes
                            .push(format!("partial_day:{day}: {reason_label}"));
                    }
                }
                Some(day_runs) => {
                    let latest = day_runs.last().expect("non-empty day_runs");
                    let reason = match latest.status {
                        WatchScanStatus::SkippedPaused => "watch_paused".to_string(),
                        WatchScanStatus::SkippedRevoked => "watch_revoked".to_string(),
                        WatchScanStatus::SkippedExpired => "watch_expired".to_string(),
                        WatchScanStatus::Failed => match &latest.error_reason {
                            Some(err) => format!("scan_failed: {err}"),
                            None => "scan_failed: unknown".to_string(),
                        },
                        WatchScanStatus::Succeeded | WatchScanStatus::Partial => {
                            unreachable!("handled above")
                        }
                    };
                    missing_days.push(MissingDayGap {
                        day_key: day.clone(),
                        reason,
                    });
                }
                None => {
                    missing_days.push(MissingDayGap {
                        day_key: day.clone(),
                        reason: "not_scanned_no_run_recorded".to_string(),
                    });
                }
            }
        }

        let mut items_observed = Vec::new();
        if !observation_run_ids.is_empty() {
            observation_run_ids.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            let mut stmt = self.db.prepare(
                "SELECT ro.rel_path, ro.resource_id, ro.version_id, ro.content_sha256,
                        ro.action, o.last_seen_at
                 FROM watch_run_observations ro
                 INNER JOIN watch_observations o
                     ON o.watch_id = ?1 AND o.rel_path = ro.rel_path
                 WHERE ro.run_id = ?2
                 ORDER BY ro.rel_path ASC",
            )?;

            let mut by_rel: BTreeMap<String, WatchObservedItem> = BTreeMap::new();
            for (run_id, _finished_at) in &observation_run_ids {
                let rows = stmt
                    .query_map(params![watch_id, run_id], |r| {
                        Ok(WatchObservedItem {
                            rel_path: r.get(0)?,
                            resource_id: r.get(1)?,
                            version_id: r.get(2)?,
                            content_sha256: r.get(3)?,
                            action: r.get(4)?,
                            last_seen_at: r.get(5)?,
                        })
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                for item in rows {
                    match by_rel.get_mut(&item.rel_path) {
                        None => {
                            by_rel.insert(item.rel_path.clone(), item);
                        }
                        Some(existing) => {
                            existing.resource_id = item.resource_id;
                            existing.version_id = item.version_id;
                            existing.content_sha256 = item.content_sha256;
                            existing.last_seen_at = item.last_seen_at;
                            // Preserve "new" or "updated" over subsequent "verified_unchanged"
                            // within a multi-day report range; single-day unchanged reports
                            // always emit "verified_unchanged".
                            if item.action == WATCH_ACTION_UPDATED
                                || (item.action == WATCH_ACTION_NEW
                                    && existing.action == WATCH_ACTION_VERIFIED_UNCHANGED)
                            {
                                existing.action = item.action;
                            }
                        }
                    }
                }
            }
            items_observed = by_rel.into_values().collect();
        }

        let mut blind_spots = vec![
            "unmonitored_directories: only authorized root_path within max_depth is scanned"
                .to_string(),
            "skipped_entries: symlinks, reparse_points, hidden_dotfiles, and temp_lock_files (~$*, *.tmp, *.part) are excluded"
                .to_string(),
            "private_comms: default_denied".to_string(),
        ];
        if !watch.allow_cloud_llm {
            blind_spots.push("cloud_llm: disabled_by_default".to_string());
        }
        if total_skipped_in_range > 0 {
            blind_spots.push(format!(
                "scan_skipped_items_total: {total_skipped_in_range}"
            ));
        }
        if any_partial_run {
            blind_spots.push(
                "partial_scan: incomplete coverage occurred (max_files_per_scan cap or I/O skip)"
                    .to_string(),
            );
            if any_file_cap_truncation {
                blind_spots.push("file_cap_truncation: max_files_per_scan_reached".to_string());
            }
            blind_spots.extend(partial_blind_spot_notes);
        }

        Ok(WatchCoverageReport {
            watch_id: watch.id,
            root_path: watch.root_path,
            state: watch.state,
            project_id: watch.project_id,
            items_observed,
            covered_days,
            partial_days,
            missing_days,
            blind_spots,
        })
    }

    fn insert_short_circuit_run_tx(
        tx: &Transaction<'_>,
        watch_id: &str,
        now_ms: i64,
        day_key: &str,
        status: WatchScanStatus,
        error_reason: Option<&str>,
    ) -> Result<WatchScanSummary> {
        let run_id = Self::allocate_scan_run_id(tx, watch_id, day_key, now_ms)?;
        let reason_owned = error_reason.map(|s| s.to_string());
        tx.execute(
            "INSERT INTO watch_scan_runs
                (id, watch_id, started_at, finished_at, day_key, status,
                 seen_count, new_count, updated_count, skipped_count, error_reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, 0, 0, ?7)",
            params![
                &run_id,
                watch_id,
                now_ms,
                now_ms,
                day_key,
                status.as_str(),
                &reason_owned,
            ],
        )?;
        Ok(WatchScanSummary {
            run_id,
            watch_id: watch_id.to_string(),
            started_at: now_ms,
            finished_at: now_ms,
            day_key: day_key.to_string(),
            status,
            seen_count: 0,
            new_count: 0,
            updated_count: 0,
            skipped_count: 0,
            error_reason: reason_owned,
        })
    }

    fn record_short_circuit_run(
        &mut self,
        watch_id: &str,
        now_ms: i64,
        day_key: &str,
        status: WatchScanStatus,
        error_reason: Option<&str>,
    ) -> Result<WatchScanSummary> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let summary =
            Self::insert_short_circuit_run_tx(&tx, watch_id, now_ms, day_key, status, error_reason)?;
        tx.commit()?;
        Ok(summary)
    }

    fn allocate_scan_run_id(
        conn: &Connection,
        watch_id: &str,
        day_key: &str,
        now_ms: i64,
    ) -> Result<String> {
        let mut seq: i64 = conn.query_row(
            "SELECT COUNT(*) + 1 FROM watch_scan_runs WHERE watch_id=?1",
            [watch_id],
            |r| r.get(0),
        )?;
        loop {
            let h = digest(format!("{watch_id}:{day_key}:{now_ms}:{seq}").as_bytes());
            let candidate = format!("wrun_{}_{}", &h[..20], seq);
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM watch_scan_runs WHERE id=?1)",
                [&candidate],
                |r| r.get(0),
            )?;
            if !exists {
                return Ok(candidate);
            }
            seq += 1;
        }
    }

    fn allocate_watch_resource_id(
        conn: &Connection,
        watch_id: &str,
        rel_path: &str,
    ) -> Result<String> {
        let mut salt: u64 = 0;
        loop {
            let input = if salt == 0 {
                format!("{watch_id}:{rel_path}")
            } else {
                format!("{watch_id}:{rel_path}:{salt}")
            };
            let h = digest(input.as_bytes());
            let candidate = format!("wres_{}", &h[..24]);
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM resources WHERE id=?1)",
                [&candidate],
                |r| r.get(0),
            )?;
            if !exists {
                return Ok(candidate);
            }
            salt += 1;
        }
    }

    fn allocate_watch_version_id(
        conn: &Connection,
        watch_id: &str,
        rel_path: &str,
        version_num: i64,
        now_ms: i64,
        sha256: &str,
    ) -> Result<String> {
        let mut salt: u64 = 0;
        loop {
            let input = if salt == 0 {
                format!("{watch_id}:{rel_path}:v{version_num}:{now_ms}:{sha256}")
            } else {
                format!("{watch_id}:{rel_path}:v{version_num}:{now_ms}:{sha256}:{salt}")
            };
            let h = digest(input.as_bytes());
            let candidate = format!("wver_{}", &h[..24]);
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM resource_versions WHERE id=?1)",
                [&candidate],
                |r| r.get(0),
            )?;
            if !exists {
                return Ok(candidate);
            }
            salt += 1;
        }
    }

    fn read_standing_watch(db: &Connection, watch_id: &str) -> Result<Option<StandingWatch>> {
        let found = db
            .query_row(
                "SELECT id, root_path, project_id, purpose, state, allow_cloud_llm,
                        max_depth, max_files_per_scan, expires_at, last_scan_at,
                        created_at, updated_at
                 FROM standing_watches
                 WHERE id=?1",
                [watch_id],
                Self::decode_standing_watch,
            )
            .optional()?;
        Ok(found)
    }

    fn decode_standing_watch(row: &rusqlite::Row<'_>) -> rusqlite::Result<StandingWatch> {
        let state = WatchState::parse(&row.get::<_, String>(4)?)?;
        let allow_cloud_llm: i64 = row.get(5)?;
        Ok(StandingWatch {
            id: row.get(0)?,
            root_path: row.get(1)?,
            project_id: row.get(2)?,
            purpose: row.get(3)?,
            state,
            allow_cloud_llm: allow_cloud_llm == 1,
            max_depth: row.get(6)?,
            max_files_per_scan: row.get(7)?,
            expires_at: row.get(8)?,
            last_scan_at: row.get(9)?,
            created_at: row.get(10)?,
            updated_at: row.get(11)?,
        })
    }

    fn decode_scan_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<WatchScanSummary> {
        let status = WatchScanStatus::parse(&row.get::<_, String>(5)?)?;
        Ok(WatchScanSummary {
            run_id: row.get(0)?,
            watch_id: row.get(1)?,
            started_at: row.get(2)?,
            finished_at: row.get(3)?,
            day_key: row.get(4)?,
            status,
            seen_count: row.get(6)?,
            new_count: row.get(7)?,
            updated_count: row.get(8)?,
            skipped_count: row.get(9)?,
            error_reason: row.get(10)?,
        })
    }
}
