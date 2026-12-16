//! Real local filesystem operations for `WP-U1-B2` (streaming chunked copy,
//! SHA-256 verification, cancellation cleanup) and `WP-U1-B4` (managed same-volume
//! atomic no-overwrite fast move, sync/cloud rejection, disk usage reporting).
//! Never calls `std::fs::rename` directly.

use super::{
    ActionIntent, ActionJournalEntry, ActionProgressUpdate, ActionStage, DecisionKind, FileIntake,
    IntakeError, NewActionPlan, ReplicaAdapter, ReplicaAvailability, ReplicaKind, ResourceRecord,
    ResourceVersion, Result, SensitivityClass, VerifyMethod, VersionReplica,
};
use crate::file_intake::types::{valid_opt_str, valid_str, FastMoveIneligibleReason};
use crate::outbox::digest;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

const COPY_CHUNK_BYTES: usize = 256 * 1024;
const PROGRESS_PERSIST_INTERVAL_BYTES: i64 = 4 * 1024 * 1024;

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

static ACTIVE_ACTIONS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn active_actions_map() -> &'static Mutex<HashSet<String>> {
    ACTIVE_ACTIONS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub(super) struct ActiveActionGuard {
    id: String,
}

impl Drop for ActiveActionGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = active_actions_map().lock() {
            guard.remove(&self.id);
        }
    }
}

pub(super) fn acquire_active_action(id: &str) -> Result<ActiveActionGuard> {
    if !valid_str(id) {
        return Err(IntakeError::Invalid);
    }
    let mut guard = active_actions_map()
        .lock()
        .map_err(|_| IntakeError::Storage)?;
    if !guard.insert(id.to_string()) {
        return Err(IntakeError::Conflict);
    }
    Ok(ActiveActionGuard { id: id.to_string() })
}

pub(super) fn is_action_active(id: &str) -> bool {
    active_actions_map()
        .lock()
        .map(|g| g.contains(id))
        .unwrap_or(true)
}

#[cfg(windows)]
mod win_api {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    pub type Handle = *mut core::ffi::c_void;

    #[repr(C)]
    pub struct FileTime {
        pub dw_low_date_time: u32,
        pub dw_high_date_time: u32,
    }

    #[repr(C)]
    pub struct ByHandleFileInformation {
        pub dw_file_attributes: u32,
        pub ft_creation_time: FileTime,
        pub ft_last_access_time: FileTime,
        pub ft_last_write_time: FileTime,
        pub dw_volume_serial_number: u32,
        pub n_file_size_high: u32,
        pub n_file_size_low: u32,
        pub n_number_of_links: u32,
        pub n_file_index_high: u32,
        pub n_file_index_low: u32,
    }

    #[repr(C)]
    pub struct FileDispositionInfo {
        pub delete_file: u8,
    }

    #[repr(C)]
    pub struct FileRenameInfo {
        pub replace_if_exists: u8,
        pub root_directory: Handle,
        pub file_name_length: u32,
        pub file_name: [u16; 1],
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn MoveFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            dw_flags: u32,
        ) -> i32;
        pub fn GetFileInformationByHandle(
            h_file: Handle,
            lp_file_information: *mut ByHandleFileInformation,
        ) -> i32;
        pub fn SetFileInformationByHandle(
            h_file: Handle,
            file_information_class: i32,
            lp_file_information: *const core::ffi::c_void,
            dw_buffer_size: u32,
        ) -> i32;
        pub fn GetVolumePathNameW(
            lpsz_file_name: *const u16,
            lpsz_volume_path_name: *mut u16,
            cch_buffer_length: u32,
        ) -> i32;
        pub fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }

    pub fn to_wide(path: &Path) -> Vec<u16> {
        let os: &OsStr = path.as_os_str();
        os.encode_wide().chain(std::iter::once(0)).collect()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct FileSnapshot {
    pub identity: String,
    pub byte_len: u64,
    pub nlink: u32,
    pub mtime_token: u64,
    pub volume_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TransferProgress {
    pub bytes_copied: u64,
    pub total_bytes: u64,
}

/// Private copy request. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone)]
pub struct CopyArchiveRequest {
    pub action_id: String,
    pub batch_id: String,
    pub intake_item_id: Option<String>,
    pub source_path: PathBuf,
    pub staging_dir: PathBuf,
    pub target_path: PathBuf,
    pub project_id: Option<String>,
    pub resource_id: String,
    pub version_id: String,
    pub replica_id: String,
    pub decision_id: String,
    pub canonical_name: String,
    pub category: String,
    pub sensitivity: SensitivityClass,
    pub parent_version_id: Option<String>,
    pub version_label: Option<String>,
    pub artifact_version_ref: Option<String>,
    pub timestamp: i64,
    pub available_space_override: Option<u64>,
}

/// Private fast-move request. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone)]
pub struct FastMoveArchiveRequest {
    pub action_id: String,
    pub batch_id: String,
    pub intake_item_id: Option<String>,
    pub managed_unsorted_root: Option<PathBuf>,
    pub source_path: PathBuf,
    pub target_path: PathBuf,
    pub project_id: Option<String>,
    pub resource_id: String,
    pub version_id: String,
    pub replica_id: String,
    pub decision_id: String,
    pub canonical_name: String,
    pub category: String,
    pub sensitivity: SensitivityClass,
    pub parent_version_id: Option<String>,
    pub version_label: Option<String>,
    pub artifact_version_ref: Option<String>,
    pub timestamp: i64,
}

/// Private archive outcome. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone)]
pub struct ArchiveOutcome {
    pub resource: ResourceRecord,
    pub version: ResourceVersion,
    pub replica: VersionReplica,
    pub journal: ActionJournalEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsageReport {
    pub estimated_additional_bytes: u64,
    pub staging_occupied_bytes: u64,
    pub verified_archive_bytes: u64,
}

/// Private durable intent persisted prior to filesystem mutation.
#[derive(Clone)]
pub(super) struct ActionExecutionIntent {
    pub action_id: String,
    pub approved_staging_root: Option<String>,
    pub staging_file_name: Option<String>,
    pub staging_identity: Option<String>,
    pub source_mtime_token: Option<i64>,
    pub target_identity: Option<String>,
    pub intended_resource_id: Option<String>,
    pub intended_version_id: Option<String>,
    pub intended_replica_id: Option<String>,
    pub intended_decision_id: Option<String>,
    pub intended_project_id: Option<String>,
    pub intended_canonical_name: Option<String>,
    pub intended_category: Option<String>,
    pub intended_sensitivity: Option<SensitivityClass>,
    pub intended_parent_version_id: Option<String>,
    pub intended_version_label: Option<String>,
    pub intended_artifact_version_ref: Option<String>,
    pub undo_target_replica_id: Option<String>,
    pub undo_target_version_id: Option<String>,
    pub undo_target_resource_id: Option<String>,
    pub undo_decision_id: Option<String>,
    pub undo_return_decision_id: Option<String>,
}

struct OwnedStagingGuard {
    path: PathBuf,
    expected_identity: String,
    disarmed: bool,
}

impl OwnedStagingGuard {
    fn new(path: PathBuf, expected_identity: String) -> Self {
        Self {
            path,
            expected_identity,
            disarmed: false,
        }
    }

    fn set_identity(&mut self, identity: String) {
        self.expected_identity = identity;
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }

    fn cleanup_verified(&mut self) -> Result<()> {
        if self.disarmed {
            return Ok(());
        }
        self.disarmed = true;
        if self.expected_identity.is_empty() {
            return Ok(());
        }
        remove_verified_owned_file(&self.path, &self.expected_identity)
    }
}

impl Drop for OwnedStagingGuard {
    fn drop(&mut self) {
        if !self.disarmed && !self.expected_identity.is_empty() {
            let _ = remove_verified_owned_file(&self.path, &self.expected_identity);
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_trusted_unix_dir(dir: &Path) -> Result<(File, std::os::unix::io::RawFd)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::{FromRawFd, RawFd};

    extern "C" {
        fn open(path: *const core::ffi::c_char, oflag: core::ffi::c_int, ...) -> core::ffi::c_int;
        fn geteuid() -> u32;
    }
    #[cfg(target_os = "linux")]
    const FLAGS_DIR: core::ffi::c_int = 0o200000 | 0o400000; // O_DIRECTORY | O_NOFOLLOW
    #[cfg(target_os = "macos")]
    const FLAGS_DIR: core::ffi::c_int = 0x10_0000 | 0x0100; // O_DIRECTORY | O_NOFOLLOW

    let c_dir = CString::new(dir.as_os_str().as_bytes()).map_err(|_| IntakeError::Invalid)?;
    let dir_fd: RawFd = unsafe { open(c_dir.as_ptr(), FLAGS_DIR) };
    if dir_fd < 0 {
        return Err(IntakeError::Conflict);
    }
    let dir_file = unsafe { File::from_raw_fd(dir_fd) };
    let dir_meta = dir_file.metadata().map_err(|_| IntakeError::Conflict)?;
    let link_meta = fs::symlink_metadata(dir).map_err(|_| IntakeError::Conflict)?;
    if dir_meta.dev() != link_meta.dev() || dir_meta.ino() != link_meta.ino() {
        return Err(IntakeError::Conflict);
    }
    let euid = unsafe { geteuid() };
    if dir_meta.uid() != euid || (dir_meta.mode() & 0o002) != 0 || (dir_meta.mode() & 0o1000) != 0 {
        return Err(IntakeError::Conflict);
    }
    Ok((dir_file, dir_fd))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_unix_child_nofollow(
    dir_fd: std::os::unix::io::RawFd,
    name_cstr: &std::ffi::CStr,
) -> Result<File> {
    use std::os::unix::io::{FromRawFd, RawFd};
    extern "C" {
        fn openat(
            dirfd: core::ffi::c_int,
            pathname: *const core::ffi::c_char,
            flags: core::ffi::c_int,
            ...
        ) -> core::ffi::c_int;
    }
    #[cfg(target_os = "linux")]
    const FLAG_NOFOLLOW: core::ffi::c_int = 0o400000;
    #[cfg(target_os = "macos")]
    const FLAG_NOFOLLOW: core::ffi::c_int = 0x0100;

    let target_fd: RawFd = unsafe { openat(dir_fd, name_cstr.as_ptr(), FLAG_NOFOLLOW) };
    if target_fd < 0 {
        let err = std::io::Error::last_os_error();
        return if err.kind() == std::io::ErrorKind::NotFound {
            Err(IntakeError::NotFound)
        } else {
            Err(IntakeError::Conflict)
        };
    }
    Ok(unsafe { File::from_raw_fd(target_fd) })
}

pub(super) fn remove_verified_owned_file(path: &Path, expected_identity: &str) -> Result<()> {
    reject_path_traversal(path)?;
    let parent = path.parent().ok_or(IntakeError::Invalid)?;
    validate_local_managed_dir(parent)?;

    let link_meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(IntakeError::Storage),
    };
    check_meta_not_link_or_cloud(&link_meta)?;
    if !link_meta.is_file() {
        return Err(IntakeError::Conflict);
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        const GENERIC_READ: u32 = 0x8000_0000;
        const DELETE: u32 = 0x0001_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let file = match OpenOptions::new()
            .read(true)
            .access_mode(GENERIC_READ | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(IntakeError::Conflict),
        };
        let snap = inspect_open_file(&file, parent)?;
        if snap.nlink != 1 || snap.identity != expected_identity {
            return Err(IntakeError::Conflict);
        }
        let info = win_api::FileDispositionInfo { delete_file: 1 };
        let ok = unsafe {
            win_api::SetFileInformationByHandle(
                file.as_raw_handle() as win_api::Handle,
                4, // FileDispositionInfo
                &info as *const win_api::FileDispositionInfo as *const core::ffi::c_void,
                core::mem::size_of::<win_api::FileDispositionInfo>() as u32,
            )
        };
        if ok == 0 {
            return Err(IntakeError::Storage);
        }
        drop(file);
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        extern "C" {
            fn unlinkat(
                dirfd: core::ffi::c_int,
                pathname: *const core::ffi::c_char,
                flags: core::ffi::c_int,
            ) -> core::ffi::c_int;
        }

        let file_name = path.file_name().ok_or(IntakeError::Invalid)?.as_bytes();
        let c_name = CString::new(file_name).map_err(|_| IntakeError::Invalid)?;
        let (dir_file, dir_fd) = open_trusted_unix_dir(parent)?;
        let target_file = match open_unix_child_nofollow(dir_fd, &c_name) {
            Ok(f) => f,
            Err(IntakeError::NotFound) => return Ok(()),
            Err(err) => return Err(err),
        };
        let snap = inspect_open_file(&target_file, parent)?;
        if snap.nlink != 1 || snap.identity != expected_identity {
            return Err(IntakeError::Conflict);
        }
        let rc = unsafe { unlinkat(dir_fd, c_name.as_ptr(), 0) };
        drop(target_file);
        drop(dir_file);
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(IntakeError::Storage)
            }
        } else {
            Ok(())
        }
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = expected_identity;
        Err(IntakeError::Conflict)
    }
}

pub(super) fn kernel_staging_file_name(action_id: &str) -> Result<String> {
    if !valid_str(action_id) {
        return Err(IntakeError::Invalid);
    }
    let clean: String = action_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(36)
        .collect();
    let hash_hex = digest(action_id.as_bytes());
    let short_hash = &hash_hex[..16];
    let name = if clean.is_empty() {
        format!("bob_stage_{short_hash}.part")
    } else {
        format!("bob_stage_{clean}_{short_hash}.part")
    };
    Ok(name)
}

fn reject_path_traversal(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(IntakeError::Invalid);
    }
    Ok(())
}

fn blocked_sync_roots() -> Result<Vec<PathBuf>> {
    let mut explicit_candidates: Vec<PathBuf> = Vec::new();
    for var in [
        "OneDrive",
        "OneDriveCommercial",
        "OneDriveConsumer",
        "GOOGLE_DRIVE_ROOT",
    ] {
        if let Some(val) = std::env::var_os(var) {
            let s = val.to_string_lossy();
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                explicit_candidates.push(PathBuf::from(trimmed));
            }
        }
    }
    if let Some(extra) = std::env::var_os("BOB_FILE_INTAKE_BLOCKED_SYNC_ROOTS") {
        for part in extra.to_string_lossy().split([';', ',']) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                explicit_candidates.push(PathBuf::from(trimmed));
            }
        }
    }

    let mut optional_candidates: Vec<PathBuf> = Vec::new();
    let home_dir = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    if let Some(home) = home_dir {
        for sub in [
            "OneDrive",
            "OneDrive - Personal",
            "Google Drive",
            "My Drive",
            "Dropbox",
            "iCloudDrive",
            "Syncthing",
        ] {
            optional_candidates.push(home.join(sub));
        }
        match fs::symlink_metadata(&home) {
            Ok(_) => {
                let entries =
                    fs::read_dir(&home).map_err(|_| IntakeError::SyncedOrCloudDirectory)?;
                for entry in entries {
                    let entry = entry.map_err(|_| IntakeError::SyncedOrCloudDirectory)?;
                    let name = entry.file_name();
                    let low = name.to_string_lossy().to_ascii_lowercase();
                    if low.starts_with("onedrive") {
                        optional_candidates.push(entry.path());
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(IntakeError::SyncedOrCloudDirectory),
        }
    }

    let mut out = Vec::new();
    for c in explicit_candidates {
        if !c.is_absolute() {
            return Err(IntakeError::SyncedOrCloudDirectory);
        }
        match fs::symlink_metadata(&c) {
            Ok(_) => {
                let canon =
                    fs::canonicalize(&c).map_err(|_| IntakeError::SyncedOrCloudDirectory)?;
                if !out.contains(&canon) {
                    out.push(canon);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
            Err(_) => return Err(IntakeError::SyncedOrCloudDirectory),
        }
    }
    for c in optional_candidates {
        if !c.is_absolute() {
            continue;
        }
        match fs::symlink_metadata(&c) {
            Ok(_) => {
                let canon =
                    fs::canonicalize(&c).map_err(|_| IntakeError::SyncedOrCloudDirectory)?;
                if !out.contains(&canon) {
                    out.push(canon);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(IntakeError::SyncedOrCloudDirectory),
        }
    }
    Ok(out)
}

fn check_no_sync_markers(dir: &Path) -> Result<()> {
    for marker in SYNC_ROOT_MARKERS {
        let candidate = dir.join(marker);
        match fs::symlink_metadata(&candidate) {
            Ok(_) => return Err(IntakeError::SyncedOrCloudDirectory),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(IntakeError::Storage),
        }
    }
    Ok(())
}

fn check_meta_not_link_or_cloud(meta: &fs::Metadata) -> Result<()> {
    if meta.is_symlink() {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = meta.file_attributes();
        if attrs & 0x400 != 0 {
            return Err(IntakeError::ReparseOrLinkDirectory);
        }
        if attrs & WIN_SYNC_PLACEHOLDER_ATTRS != 0 {
            return Err(IntakeError::SyncedOrCloudDirectory);
        }
    }
    Ok(())
}

pub fn validate_local_managed_dir(dir: &Path) -> Result<()> {
    reject_path_traversal(dir)?;
    let link_meta = fs::symlink_metadata(dir).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IntakeError::Storage
        } else {
            IntakeError::Storage
        }
    })?;
    check_meta_not_link_or_cloud(&link_meta)?;
    if !link_meta.is_dir() {
        return Err(IntakeError::Storage);
    }

    let blocked_roots = blocked_sync_roots()?;
    let canon_dir = fs::canonicalize(dir).map_err(|_| IntakeError::SyncedOrCloudDirectory)?;
    for root in &blocked_roots {
        if canon_dir.starts_with(root) {
            return Err(IntakeError::SyncedOrCloudDirectory);
        }
    }

    for ancestor in dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        let meta = fs::symlink_metadata(ancestor).map_err(|_| IntakeError::Storage)?;
        check_meta_not_link_or_cloud(&meta)?;
        if meta.is_dir() {
            check_no_sync_markers(ancestor)?;
        }
        let canon_anc =
            fs::canonicalize(ancestor).map_err(|_| IntakeError::SyncedOrCloudDirectory)?;
        for root in &blocked_roots {
            if canon_anc.starts_with(root) {
                return Err(IntakeError::SyncedOrCloudDirectory);
            }
        }
    }
    Ok(())
}

fn percent_encode_uri_path(raw: &str, escape_backslash: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let escape = ch == '%'
            || ch == '?'
            || ch == '#'
            || (ch as u32) < 0x20
            || (ch as u32) == 0x7f
            || (escape_backslash && ch == '\\');
        if escape {
            let b = ch as u8;
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        } else {
            out.push(ch);
        }
    }
    out
}

fn percent_decode_uri_path(raw: &str) -> Result<String> {
    let bytes = raw.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(IntakeError::Invalid);
            }
            let hex_str =
                std::str::from_utf8(&bytes[i + 1..i + 3]).map_err(|_| IntakeError::Invalid)?;
            let val = u8::from_str_radix(hex_str, 16).map_err(|_| IntakeError::Invalid)?;
            if val == 0 {
                return Err(IntakeError::Invalid);
            }
            decoded.push(val);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| IntakeError::Invalid)
}

pub fn canonical_local_uri(path: &Path) -> Result<String> {
    reject_path_traversal(path)?;
    let raw_str = path.to_str().ok_or(IntakeError::Invalid)?;
    if raw_str.trim().is_empty() || raw_str.contains('\0') {
        return Err(IntakeError::Invalid);
    }

    #[cfg(windows)]
    let (normalized_expected, encoded_body) = {
        if raw_str.starts_with(r"\\?\UNC\") || raw_str.starts_with(r"\\.\") {
            return Err(IntakeError::Invalid);
        }
        let stripped = if let Some(rest) = raw_str.strip_prefix(r"\\?\") {
            let has_trailing_ws_or_dot = rest.split(['\\', '/']).any(|seg| {
                !seg.is_empty()
                    && (seg.ends_with(' ') || (seg != "." && seg != ".." && seg.ends_with('.')))
            });
            if has_trailing_ws_or_dot {
                return Err(IntakeError::Invalid);
            }
            rest
        } else {
            raw_str
        };
        if stripped.trim().is_empty() {
            return Err(IntakeError::Invalid);
        }
        let slash_norm = stripped.replace('\\', "/");
        let enc = percent_encode_uri_path(&slash_norm, false);
        let uri = if enc.starts_with('/') {
            format!("file://{enc}")
        } else {
            format!("file:///{enc}")
        };
        (PathBuf::from(stripped), uri)
    };

    #[cfg(not(windows))]
    let (normalized_expected, encoded_body) = {
        let enc = percent_encode_uri_path(raw_str, true);
        let uri = if enc.starts_with('/') {
            format!("file://{enc}")
        } else {
            format!("file:///{enc}")
        };
        (PathBuf::from(raw_str), uri)
    };

    let roundtrip = local_path_from_uri_inner(&encoded_body)?;
    if roundtrip != normalized_expected {
        return Err(IntakeError::Invalid);
    }
    Ok(encoded_body)
}

fn local_path_from_uri_inner(uri: &str) -> Result<PathBuf> {
    if uri.trim().is_empty() || uri.contains('\0') {
        return Err(IntakeError::Invalid);
    }
    let rest = uri.strip_prefix("file://").ok_or(IntakeError::Invalid)?;
    let decoded = percent_decode_uri_path(rest)?;
    #[cfg(windows)]
    let normalized = {
        let trimmed = decoded.strip_prefix('/').unwrap_or(&decoded);
        trimmed.replace('/', "\\")
    };
    #[cfg(not(windows))]
    let normalized = decoded;
    let p = PathBuf::from(normalized);
    reject_path_traversal(&p)?;
    Ok(p)
}

pub fn local_path_from_uri(uri: &str) -> Result<PathBuf> {
    local_path_from_uri_inner(uri)
}

#[cfg(windows)]
fn volume_id_for_existing_dir(dir: &Path) -> Result<String> {
    let wide = win_api::to_wide(dir);
    let mut buf = vec![0u16; 1024];
    let ok =
        unsafe { win_api::GetVolumePathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if ok == 0 {
        return Err(IntakeError::Storage);
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let vol = String::from_utf16_lossy(&buf[..end]).to_ascii_lowercase();
    Ok(vol)
}

#[cfg(not(windows))]
fn volume_id_for_existing_dir(dir: &Path) -> Result<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(dir).map_err(|_| IntakeError::Storage)?;
        Ok(format!("unix-dev:{}", meta.dev()))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Err(IntakeError::FastMoveIneligible(
            FastMoveIneligibleReason::UnsupportedPlatform,
        ))
    }
}

pub(super) fn inspect_open_file(file: &File, parent_dir: &Path) -> Result<FileSnapshot> {
    let vol = volume_id_for_existing_dir(parent_dir)?;

    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        let mut info = win_api::ByHandleFileInformation {
            dw_file_attributes: 0,
            ft_creation_time: win_api::FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            ft_last_access_time: win_api::FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            ft_last_write_time: win_api::FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            dw_volume_serial_number: 0,
            n_file_size_high: 0,
            n_file_size_low: 0,
            n_number_of_links: 0,
            n_file_index_high: 0,
            n_file_index_low: 0,
        };
        let ok = unsafe {
            win_api::GetFileInformationByHandle(file.as_raw_handle() as win_api::Handle, &mut info)
        };
        if ok == 0 {
            return Err(IntakeError::Storage);
        }
        if info.dw_file_attributes & 0x400 != 0 {
            return Err(IntakeError::ReparseOrLinkDirectory);
        }
        if info.dw_file_attributes & WIN_SYNC_PLACEHOLDER_ATTRS != 0 {
            return Err(IntakeError::SyncedOrCloudDirectory);
        }
        if info.dw_file_attributes & 0x10 != 0 {
            return Err(IntakeError::Invalid);
        }
        let file_index = ((info.n_file_index_high as u64) << 32) | (info.n_file_index_low as u64);
        let byte_len = ((info.n_file_size_high as u64) << 32) | (info.n_file_size_low as u64);
        let mtime_token = ((info.ft_last_write_time.dw_high_date_time as u64) << 32)
            | (info.ft_last_write_time.dw_low_date_time as u64);
        Ok(FileSnapshot {
            identity: format!(
                "win:{:08x}:{:016x}",
                info.dw_volume_serial_number, file_index
            ),
            byte_len,
            nlink: info.n_number_of_links,
            mtime_token,
            volume_id: vol,
        })
    }

    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata().map_err(|_| IntakeError::Storage)?;
            if !meta.is_file() {
                return Err(IntakeError::Invalid);
            }
            let mtime_token = ((meta.mtime() as u64) << 32) ^ (meta.mtime_nsec() as u64);
            Ok(FileSnapshot {
                identity: format!("unix:{}:{}", meta.dev(), meta.ino()),
                byte_len: meta.size(),
                nlink: u32::try_from(meta.nlink()).unwrap_or(u32::MAX),
                mtime_token,
                volume_id: vol,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Err(IntakeError::Storage)
        }
    }
}

pub fn inspect_source_file(path: &Path) -> Result<FileSnapshot> {
    reject_path_traversal(path)?;
    let parent = path.parent().ok_or(IntakeError::Invalid)?;
    validate_local_managed_dir(parent)?;

    let link_meta = fs::symlink_metadata(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IntakeError::NotFound
        } else {
            IntakeError::Storage
        }
    })?;
    check_meta_not_link_or_cloud(&link_meta)?;
    if !link_meta.is_file() {
        return Err(IntakeError::Invalid);
    }

    let file = File::open(path).map_err(|_| IntakeError::Storage)?;
    inspect_open_file(&file, parent)
}

#[cfg(unix)]
fn unix_available_space_bytes(dir: &Path) -> Result<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    #[repr(C)]
    struct StatVfs {
        f_bsize: core::ffi::c_ulong,
        f_frsize: core::ffi::c_ulong,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: core::ffi::c_ulong,
        f_flag: core::ffi::c_ulong,
        f_namemax: core::ffi::c_ulong,
        __f_spare: [core::ffi::c_int; 6],
    }

    #[cfg(all(target_os = "linux", target_pointer_width = "32"))]
    #[repr(C)]
    struct StatVfs {
        f_bsize: core::ffi::c_ulong,
        f_frsize: core::ffi::c_ulong,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: core::ffi::c_ulong,
        __f_unused: core::ffi::c_int,
        f_flag: core::ffi::c_ulong,
        f_namemax: core::ffi::c_ulong,
        __f_spare: [core::ffi::c_int; 6],
    }

    #[cfg(target_os = "macos")]
    #[repr(C)]
    struct StatVfs {
        f_bsize: core::ffi::c_ulong,
        f_frsize: core::ffi::c_ulong,
        f_blocks: u32,
        f_bfree: u32,
        f_bavail: u32,
        f_files: u32,
        f_ffree: u32,
        f_favail: u32,
        f_fsid: core::ffi::c_ulong,
        f_flag: core::ffi::c_ulong,
        f_namemax: core::ffi::c_ulong,
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        extern "C" {
            #[cfg_attr(
                all(target_os = "linux", target_pointer_width = "32"),
                link_name = "statvfs64"
            )]
            fn statvfs(path: *const core::ffi::c_char, buf: *mut StatVfs) -> core::ffi::c_int;
        }
        let c_dir = CString::new(dir.as_os_str().as_bytes()).map_err(|_| IntakeError::Invalid)?;
        let mut buf: StatVfs = unsafe { core::mem::zeroed() };
        let rc = unsafe { statvfs(c_dir.as_ptr(), &mut buf) };
        if rc != 0 {
            return Err(IntakeError::Storage);
        }
        let unit = if buf.f_frsize > 0 {
            buf.f_frsize as u64
        } else {
            buf.f_bsize as u64
        };
        Ok(unit.saturating_mul(buf.f_bavail as u64))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = dir;
        Err(IntakeError::Storage)
    }
}

pub fn available_space_bytes(dir: &Path) -> Result<u64> {
    validate_local_managed_dir(dir)?;
    #[cfg(windows)]
    {
        let wide = win_api::to_wide(dir);
        let mut free_caller: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            win_api::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_caller,
                &mut total_bytes,
                &mut total_free,
            )
        };
        if ok == 0 {
            return Err(IntakeError::Storage);
        }
        Ok(free_caller)
    }
    #[cfg(all(not(windows), unix))]
    {
        unix_available_space_bytes(dir)
    }
    #[cfg(all(not(windows), not(unix)))]
    {
        let _ = dir;
        Err(IntakeError::Storage)
    }
}

/// Atomic rename that NEVER overwrites an existing target and NEVER falls back
/// to cross-volume copy-then-delete.
pub fn atomic_rename_no_replace(src: &Path, dst: &Path) -> Result<()> {
    reject_path_traversal(src)?;
    reject_path_traversal(dst)?;

    #[cfg(windows)]
    {
        let src_w = win_api::to_wide(src);
        let dst_w = win_api::to_wide(dst);
        // dwFlags = 0: forbids MOVEFILE_REPLACE_EXISTING (0x1) and MOVEFILE_COPY_ALLOWED (0x2).
        let ok = unsafe { win_api::MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), 0) };
        if ok != 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(80) | Some(183) => Err(IntakeError::TargetExists),
            Some(17) => Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::CrossVolume,
            )),
            Some(2) | Some(3) => Err(IntakeError::NotFound),
            _ => Err(IntakeError::Storage),
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        extern "C" {
            fn syscall(num: core::ffi::c_long, ...) -> core::ffi::c_long;
        }
        #[cfg(target_arch = "x86_64")]
        const SYS_RENAMEAT2: core::ffi::c_long = 316;
        #[cfg(target_arch = "aarch64")]
        const SYS_RENAMEAT2: core::ffi::c_long = 276;
        #[cfg(target_arch = "riscv64")]
        const SYS_RENAMEAT2: core::ffi::c_long = 276;
        #[cfg(target_arch = "x86")]
        const SYS_RENAMEAT2: core::ffi::c_long = 353;
        #[cfg(target_arch = "arm")]
        const SYS_RENAMEAT2: core::ffi::c_long = 382;
        #[cfg(not(any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64",
            target_arch = "x86",
            target_arch = "arm"
        )))]
        const SYS_RENAMEAT2: core::ffi::c_long = -1;
        const AT_FDCWD: core::ffi::c_int = -100;
        const RENAME_NOREPLACE: core::ffi::c_uint = 1;

        if SYS_RENAMEAT2 < 0 {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::UnsupportedPlatform,
            ));
        }

        let src_c = CString::new(src.as_os_str().as_bytes()).map_err(|_| IntakeError::Invalid)?;
        let dst_c = CString::new(dst.as_os_str().as_bytes()).map_err(|_| IntakeError::Invalid)?;
        let rc = unsafe {
            syscall(
                SYS_RENAMEAT2,
                AT_FDCWD,
                src_c.as_ptr(),
                AT_FDCWD,
                dst_c.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(17) => Err(IntakeError::TargetExists), // EEXIST
            Some(18) => Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::CrossVolume,
            )), // EXDEV
            Some(2) => Err(IntakeError::NotFound),      // ENOENT
            Some(38) | Some(95) | Some(22) => Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::UnsupportedPlatform,
            )), // ENOSYS, EOPNOTSUPP, EINVAL
            _ => Err(IntakeError::Storage),
        }
    }

    #[cfg(all(not(windows), not(target_os = "linux")))]
    {
        let _ = (src, dst);
        Err(IntakeError::FastMoveIneligible(
            FastMoveIneligibleReason::UnsupportedPlatform,
        ))
    }
}

pub(super) fn open_exclusive_for_rename(path: &Path) -> Result<File> {
    reject_path_traversal(path)?;
    let parent = path.parent().ok_or(IntakeError::Invalid)?;
    validate_local_managed_dir(parent)?;

    let link_meta = fs::symlink_metadata(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IntakeError::NotFound
        } else {
            IntakeError::Storage
        }
    })?;
    check_meta_not_link_or_cloud(&link_meta)?;
    if !link_meta.is_file() {
        return Err(IntakeError::Invalid);
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const GENERIC_READ: u32 = 0x8000_0000;
        const DELETE: u32 = 0x0001_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        OpenOptions::new()
            .read(true)
            .access_mode(GENERIC_READ | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => IntakeError::NotFound,
                _ => IntakeError::Conflict,
            })
    }

    #[cfg(not(windows))]
    {
        #[cfg(target_os = "linux")]
        let flags = 0o400000; // O_NOFOLLOW
        #[cfg(target_os = "macos")]
        let flags = 0x0100; // O_NOFOLLOW
        #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
        let flags = 0;

        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .read(true)
                .custom_flags(flags)
                .open(path)
                .map_err(|err| match err.kind() {
                    std::io::ErrorKind::NotFound => IntakeError::NotFound,
                    _ => IntakeError::Conflict,
                })
        }
        #[cfg(not(unix))]
        {
            let _ = flags;
            Err(IntakeError::Storage)
        }
    }
}

pub(super) fn atomic_rename_open_handle_no_replace(
    file: &File,
    src: &Path,
    dst: &Path,
) -> Result<()> {
    reject_path_traversal(src)?;
    reject_path_traversal(dst)?;

    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::io::AsRawHandle;
        let _ = src;
        let dst_wide: Vec<u16> = OsStr::new(dst).encode_wide().collect();
        if dst_wide.is_empty() {
            return Err(IntakeError::Invalid);
        }
        let name_len_bytes = u32::try_from(dst_wide.len() * 2).map_err(|_| IntakeError::Invalid)?;
        let name_offset = core::mem::offset_of!(win_api::FileRenameInfo, file_name);
        let total_bytes = name_offset + (dst_wide.len() + 1) * 2;
        let word_len = total_bytes.div_ceil(core::mem::size_of::<usize>());
        let mut buf = vec![0usize; word_len];
        let base = buf.as_mut_ptr() as *mut u8;
        unsafe {
            let header = base as *mut win_api::FileRenameInfo;
            (*header).replace_if_exists = 0;
            (*header).root_directory = core::ptr::null_mut();
            (*header).file_name_length = name_len_bytes;
            let name_ptr = base.add(name_offset) as *mut u16;
            core::ptr::copy_nonoverlapping(dst_wide.as_ptr(), name_ptr, dst_wide.len());
            *name_ptr.add(dst_wide.len()) = 0;
        }
        let buf_len_u32 = u32::try_from(total_bytes).map_err(|_| IntakeError::Invalid)?;
        let ok = unsafe {
            win_api::SetFileInformationByHandle(
                file.as_raw_handle() as win_api::Handle,
                3, // FileRenameInfo
                buf.as_ptr() as *const core::ffi::c_void,
                buf_len_u32,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(80) | Some(183) => Err(IntakeError::TargetExists),
            Some(17) => Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::CrossVolume,
            )),
            Some(2) | Some(3) => Err(IntakeError::NotFound),
            _ => Err(IntakeError::Storage),
        }
    }

    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        extern "C" {
            fn syscall(num: core::ffi::c_long, ...) -> core::ffi::c_long;
        }
        #[cfg(target_arch = "x86_64")]
        const SYS_RENAMEAT2: core::ffi::c_long = 316;
        #[cfg(target_arch = "aarch64")]
        const SYS_RENAMEAT2: core::ffi::c_long = 276;
        #[cfg(target_arch = "riscv64")]
        const SYS_RENAMEAT2: core::ffi::c_long = 276;
        #[cfg(target_arch = "x86")]
        const SYS_RENAMEAT2: core::ffi::c_long = 353;
        #[cfg(target_arch = "arm")]
        const SYS_RENAMEAT2: core::ffi::c_long = 382;
        #[cfg(not(any(
            target_arch = "x86_64",
            target_arch = "aarch64",
            target_arch = "riscv64",
            target_arch = "x86",
            target_arch = "arm"
        )))]
        const SYS_RENAMEAT2: core::ffi::c_long = -1;
        const RENAME_NOREPLACE: core::ffi::c_uint = 1;

        if SYS_RENAMEAT2 < 0 {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::UnsupportedPlatform,
            ));
        }

        let src_parent = src.parent().ok_or(IntakeError::Invalid)?;
        let dst_parent = dst.parent().ok_or(IntakeError::Invalid)?;
        validate_local_managed_dir(src_parent)?;
        validate_local_managed_dir(dst_parent)?;
        let src_name = src.file_name().ok_or(IntakeError::Invalid)?.as_bytes();
        let dst_name = dst.file_name().ok_or(IntakeError::Invalid)?.as_bytes();
        let c_src = CString::new(src_name).map_err(|_| IntakeError::Invalid)?;
        let c_dst = CString::new(dst_name).map_err(|_| IntakeError::Invalid)?;

        let (src_dir_file, src_dir_fd) = open_trusted_unix_dir(src_parent)?;
        let (dst_dir_file, dst_dir_fd) = open_trusted_unix_dir(dst_parent)?;
        let verified_snap = inspect_open_file(file, src_parent)?;
        let named_file = open_unix_child_nofollow(src_dir_fd, &c_src)?;
        let named_snap = inspect_open_file(&named_file, src_parent)?;
        drop(named_file);
        if named_snap != verified_snap || named_snap.nlink != 1 {
            return Err(IntakeError::SourceChanged);
        }

        let rc = unsafe {
            syscall(
                SYS_RENAMEAT2,
                src_dir_fd,
                c_src.as_ptr(),
                dst_dir_fd,
                c_dst.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        drop(dst_dir_file);
        drop(src_dir_file);
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(17) => Err(IntakeError::TargetExists), // EEXIST
            Some(18) => Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::CrossVolume,
            )), // EXDEV
            Some(2) => Err(IntakeError::NotFound),      // ENOENT
            Some(38) | Some(95) | Some(22) => Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::UnsupportedPlatform,
            )), // ENOSYS, EOPNOTSUPP, EINVAL
            _ => Err(IntakeError::Storage),
        }
    }

    #[cfg(all(not(windows), not(target_os = "linux")))]
    {
        let _ = file;
        atomic_rename_no_replace(src, dst)
    }
}

pub(super) fn hash_verified_open_file(
    path: &Path,
    expected_identity: Option<&str>,
    reject_multi_hardlink: bool,
    cancel_flag: Option<&AtomicBool>,
) -> Result<(String, FileSnapshot)> {
    reject_path_traversal(path)?;
    let parent = path.parent().ok_or(IntakeError::Invalid)?;
    validate_local_managed_dir(parent)?;

    let link_meta = fs::symlink_metadata(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IntakeError::NotFound
        } else {
            IntakeError::Storage
        }
    })?;
    check_meta_not_link_or_cloud(&link_meta)?;
    if !link_meta.is_file() {
        return Err(IntakeError::Invalid);
    }

    let mut file = File::open(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            IntakeError::NotFound
        } else {
            IntakeError::Storage
        }
    })?;
    let snap = inspect_open_file(&file, parent)?;
    if reject_multi_hardlink && snap.nlink != 1 {
        return Err(IntakeError::ReparseOrLinkDirectory);
    }
    if let Some(exp_id) = expected_identity {
        if snap.identity != exp_id {
            return Err(IntakeError::SourceChanged);
        }
    }

    let (sha, read_len) = hash_open_file_cancellable(&mut file, cancel_flag)?;
    let post_snap = inspect_open_file(&file, parent)?;
    if post_snap != snap || read_len != snap.byte_len {
        return Err(IntakeError::SourceChanged);
    }
    Ok((sha, snap))
}

pub(super) fn hash_open_file_cancellable(
    file: &mut File,
    cancel_flag: Option<&AtomicBool>,
) -> Result<(String, u64)> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| IntakeError::Storage)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; COPY_CHUNK_BYTES];
    let mut total: u64 = 0;
    loop {
        if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(IntakeError::Cancelled);
        }
        let n = file.read(&mut buf).map_err(|_| IntakeError::Storage)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

pub fn hash_file_streaming(path: &Path) -> Result<(String, u64)> {
    let (sha, snap) = hash_verified_open_file(path, None, false, None)?;
    Ok((sha, snap.byte_len))
}

fn dir_occupied_bytes(dir: &Path) -> Result<u64> {
    match fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err(IntakeError::Storage),
    }
    validate_local_managed_dir(dir)?;
    let mut sum: u64 = 0;
    let mut seen_identities: HashSet<String> = HashSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let rd = fs::read_dir(&cur).map_err(|_| IntakeError::Storage)?;
        for entry in rd {
            let entry = entry.map_err(|_| IntakeError::Storage)?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|_| IntakeError::Storage)?;
            if meta.is_symlink() {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                let attrs = meta.file_attributes();
                if attrs & 0x400 != 0 || attrs & WIN_SYNC_PLACEHOLDER_ATTRS != 0 {
                    continue;
                }
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if let Ok(snap) = inspect_source_file(&path) {
                    if seen_identities.insert(snap.identity) {
                        sum = sum.saturating_add(snap.byte_len);
                    }
                }
            }
        }
    }
    Ok(sum)
}

#[allow(clippy::too_many_arguments)]
fn validate_common_archive_fields(
    action_id: &str,
    batch_id: &str,
    resource_id: &str,
    version_id: &str,
    replica_id: &str,
    decision_id: &str,
    canonical_name: &str,
    category: &str,
    project_id: &Option<String>,
    parent_version_id: &Option<String>,
    version_label: &Option<String>,
    artifact_version_ref: &Option<String>,
    intake_item_id: &Option<String>,
    timestamp: i64,
) -> Result<()> {
    if ![
        action_id,
        batch_id,
        resource_id,
        version_id,
        replica_id,
        decision_id,
        canonical_name,
        category,
    ]
    .iter()
    .all(|s| valid_str(s))
        || !valid_opt_str(project_id)
        || !valid_opt_str(parent_version_id)
        || !valid_opt_str(version_label)
        || !valid_opt_str(artifact_version_ref)
        || !valid_opt_str(intake_item_id)
        || timestamp < 0
    {
        return Err(IntakeError::Invalid);
    }
    Ok(())
}

impl FileIntake {
    pub(super) fn save_execution_intent(&mut self, intent: &ActionExecutionIntent) -> Result<()> {
        if !valid_str(&intent.action_id) {
            return Err(IntakeError::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO action_execution_intents (
                action_id, approved_staging_root, staging_file_name, staging_identity,
                source_mtime_token, target_identity,
                intended_resource_id, intended_version_id, intended_replica_id, intended_decision_id,
                intended_project_id, intended_canonical_name, intended_category, intended_sensitivity,
                intended_parent_version_id, intended_version_label, intended_artifact_version_ref,
                undo_target_replica_id, undo_target_version_id, undo_target_resource_id,
                undo_decision_id, undo_return_decision_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
             ON CONFLICT(action_id) DO NOTHING",
            params![
                intent.action_id,
                intent.approved_staging_root,
                intent.staging_file_name,
                intent.staging_identity,
                intent.source_mtime_token,
                intent.target_identity,
                intent.intended_resource_id,
                intent.intended_version_id,
                intent.intended_replica_id,
                intent.intended_decision_id,
                intent.intended_project_id,
                intent.intended_canonical_name,
                intent.intended_category,
                intent.intended_sensitivity.map(|s| s.as_str()),
                intent.intended_parent_version_id,
                intent.intended_version_label,
                intent.intended_artifact_version_ref,
                intent.undo_target_replica_id,
                intent.undo_target_version_id,
                intent.undo_target_resource_id,
                intent.undo_decision_id,
                intent.undo_return_decision_id,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn read_execution_intent(
        &self,
        action_id: &str,
    ) -> Result<Option<ActionExecutionIntent>> {
        self.db
            .query_row(
                "SELECT action_id, approved_staging_root, staging_file_name, staging_identity,
                        source_mtime_token, target_identity,
                        intended_resource_id, intended_version_id, intended_replica_id, intended_decision_id,
                        intended_project_id, intended_canonical_name, intended_category, intended_sensitivity,
                        intended_parent_version_id, intended_version_label, intended_artifact_version_ref,
                        undo_target_replica_id, undo_target_version_id, undo_target_resource_id,
                        undo_decision_id, undo_return_decision_id
                 FROM action_execution_intents
                 WHERE action_id = ?1",
                [action_id],
                |r| {
                    let sens_raw: Option<String> = r.get(13)?;
                    let sens = match sens_raw {
                        Some(s) => Some(SensitivityClass::parse(&s)?),
                        None => None,
                    };
                    Ok(ActionExecutionIntent {
                        action_id: r.get(0)?,
                        approved_staging_root: r.get(1)?,
                        staging_file_name: r.get(2)?,
                        staging_identity: r.get(3)?,
                        source_mtime_token: r.get(4)?,
                        target_identity: r.get(5)?,
                        intended_resource_id: r.get(6)?,
                        intended_version_id: r.get(7)?,
                        intended_replica_id: r.get(8)?,
                        intended_decision_id: r.get(9)?,
                        intended_project_id: r.get(10)?,
                        intended_canonical_name: r.get(11)?,
                        intended_category: r.get(12)?,
                        intended_sensitivity: sens,
                        intended_parent_version_id: r.get(14)?,
                        intended_version_label: r.get(15)?,
                        intended_artifact_version_ref: r.get(16)?,
                        undo_target_replica_id: r.get(17)?,
                        undo_target_version_id: r.get(18)?,
                        undo_target_resource_id: r.get(19)?,
                        undo_decision_id: r.get(20)?,
                        undo_return_decision_id: r.get(21)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub(super) fn set_staging_identity(&mut self, action_id: &str, identity: &str) -> Result<()> {
        let updated = self.db.execute(
            "UPDATE action_execution_intents
             SET staging_identity = ?2
             WHERE action_id = ?1 AND staging_identity IS NULL",
            params![action_id, identity],
        )?;
        if updated != 1 {
            return Err(IntakeError::Conflict);
        }
        Ok(())
    }

    pub(super) fn set_target_identity(&mut self, action_id: &str, identity: &str) -> Result<()> {
        self.db.execute(
            "UPDATE action_execution_intents
             SET target_identity = COALESCE(target_identity, ?2)
             WHERE action_id = ?1",
            params![action_id, identity],
        )?;
        Ok(())
    }

    pub(super) fn set_source_mtime_token(
        &mut self,
        action_id: &str,
        mtime_token: i64,
    ) -> Result<()> {
        self.db.execute(
            "UPDATE action_execution_intents
             SET source_mtime_token = ?2
             WHERE action_id = ?1",
            params![action_id, mtime_token],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn preflight_archive_ids(
        &self,
        action_id: &str,
        intake_item_id: Option<&str>,
        resource_id: &str,
        version_id: &str,
        replica_id: &str,
        decision_id: &str,
        project_id: &Option<String>,
        canonical_name: &str,
        category: &str,
        sensitivity: SensitivityClass,
        parent_version_id: &Option<String>,
        version_label: &Option<String>,
        artifact_version_ref: &Option<String>,
        sha256: Option<&str>,
        byte_len: i64,
        verify_method: VerifyMethod,
        target_uri: &str,
    ) -> Result<()> {
        if self.get_action(action_id)?.is_some() {
            return Err(IntakeError::Conflict);
        }
        let existing_res = Self::read_resource(&self.db, resource_id)?;
        if let Some(ref res) = existing_res {
            if res.project_id != *project_id
                || res.canonical_name != canonical_name
                || res.category != category
                || res.sensitivity != sensitivity
            {
                return Err(IntakeError::Conflict);
            }
        }
        if let Some(existing_ver) = Self::read_version(&self.db, version_id)? {
            if existing_ver.resource_id != resource_id
                || existing_ver.parent_version_id != *parent_version_id
                || existing_ver.version_label != *version_label
                || existing_ver.byte_len != byte_len
                || existing_ver.artifact_version_ref != *artifact_version_ref
                || sha256.is_some_and(|s| existing_ver.content_sha256 != s)
            {
                return Err(IntakeError::Conflict);
            }
        } else if let Some(ref pid) = parent_version_id {
            let parent_ver = Self::read_version(&self.db, pid)?.ok_or(IntakeError::NotFound)?;
            if parent_ver.resource_id != resource_id {
                return Err(IntakeError::Conflict);
            }
        }
        if let Some(existing_rep) = Self::read_replica(&self.db, replica_id)? {
            if existing_rep.version_id != version_id
                || existing_rep.location_uri != target_uri
                || existing_rep.replica_kind != ReplicaKind::Exact
                || existing_rep.adapter != ReplicaAdapter::LocalFs
                || existing_rep.availability != ReplicaAvailability::Available
                || existing_rep.verify_method != Some(verify_method)
                || sha256.is_some_and(|s| existing_rep.verified_sha256.as_deref() != Some(s))
            {
                return Err(IntakeError::Conflict);
            }
        }
        if intake_item_id.is_some() {
            if let Some(existing_dec) = Self::read_decision(&self.db, decision_id)? {
                if existing_dec.journal_id.as_deref() != Some(action_id) {
                    return Err(IntakeError::Conflict);
                }
            }
        }
        Ok(())
    }

    pub fn compute_disk_usage(
        &self,
        staging_dir: &Path,
        pending_bytes: u64,
    ) -> Result<DiskUsageReport> {
        let staging_occupied_bytes = dir_occupied_bytes(staging_dir)?;
        let mut stmt = self.db.prepare(
            "SELECT vr.location_uri, rv.byte_len
             FROM version_replicas vr
             INNER JOIN resource_versions rv ON rv.id = vr.version_id
             WHERE vr.adapter = 'local_fs' AND vr.replica_kind = 'exact'",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut verified_archive_bytes: u64 = 0;
        let mut seen_archive_identities: HashSet<String> = HashSet::new();
        for (location_uri, expected_len) in rows {
            if let Ok(path) = local_path_from_uri(&location_uri) {
                if let Ok(snap) = inspect_source_file(&path) {
                    if i64::try_from(snap.byte_len).ok() == Some(expected_len)
                        && seen_archive_identities.insert(snap.identity)
                    {
                        verified_archive_bytes =
                            verified_archive_bytes.saturating_add(snap.byte_len);
                    }
                }
            }
        }
        Ok(DiskUsageReport {
            estimated_additional_bytes: pending_bytes,
            staging_occupied_bytes,
            verified_archive_bytes,
        })
    }

    pub fn copy_archive_file(
        &mut self,
        req: &CopyArchiveRequest,
        cancel_flag: Option<&AtomicBool>,
        mut on_progress: impl FnMut(TransferProgress),
    ) -> Result<ArchiveOutcome> {
        let _active_guard = acquire_active_action(&req.action_id)?;

        validate_common_archive_fields(
            &req.action_id,
            &req.batch_id,
            &req.resource_id,
            &req.version_id,
            &req.replica_id,
            &req.decision_id,
            &req.canonical_name,
            &req.category,
            &req.project_id,
            &req.parent_version_id,
            &req.version_label,
            &req.artifact_version_ref,
            &req.intake_item_id,
            req.timestamp,
        )?;
        validate_local_managed_dir(&req.staging_dir)?;
        let target_parent = req.target_path.parent().ok_or(IntakeError::Invalid)?;
        validate_local_managed_dir(target_parent)?;
        if req.target_path.file_name().is_none() {
            return Err(IntakeError::Invalid);
        }
        if fs::symlink_metadata(&req.target_path).is_ok() {
            return Err(IntakeError::TargetExists);
        }
        if volume_id_for_existing_dir(&req.staging_dir)?
            != volume_id_for_existing_dir(target_parent)?
        {
            return Err(IntakeError::Invalid);
        }

        let source_snap = inspect_source_file(&req.source_path)?;
        if source_snap.nlink != 1 {
            return Err(IntakeError::ReparseOrLinkDirectory);
        }
        let byte_len_i64 = i64::try_from(source_snap.byte_len).map_err(|_| IntakeError::Invalid)?;
        let source_uri = canonical_local_uri(&req.source_path)?;
        let bound_item = match req.intake_item_id.as_deref() {
            Some(item_id) => {
                let item = Self::read_item(&self.db, item_id)?.ok_or(IntakeError::NotFound)?;
                if item.batch_id != req.batch_id {
                    return Err(IntakeError::Conflict);
                }
                if item.byte_len != byte_len_i64
                    || (item.source_ref.starts_with("file://") && item.source_ref != source_uri)
                {
                    return Err(IntakeError::SourceChanged);
                }
                Some(item)
            }
            None => None,
        };

        let existing_ver_or_rep = Self::read_version(&self.db, &req.version_id)?.is_some()
            || Self::read_replica(&self.db, &req.replica_id)?.is_some();
        let preflight_sha = if existing_ver_or_rep {
            let (s, hashed_snap) = hash_verified_open_file(
                &req.source_path,
                Some(&source_snap.identity),
                true,
                cancel_flag,
            )?;
            if hashed_snap != source_snap {
                return Err(IntakeError::SourceChanged);
            }
            if bound_item
                .as_ref()
                .is_some_and(|item| item.content_sha256 != s)
            {
                return Err(IntakeError::SourceChanged);
            }
            Some(s)
        } else {
            None
        };

        let target_uri = canonical_local_uri(&req.target_path)?;
        self.preflight_archive_ids(
            &req.action_id,
            req.intake_item_id.as_deref(),
            &req.resource_id,
            &req.version_id,
            &req.replica_id,
            &req.decision_id,
            &req.project_id,
            &req.canonical_name,
            &req.category,
            req.sensitivity,
            &req.parent_version_id,
            &req.version_label,
            &req.artifact_version_ref,
            preflight_sha.as_deref(),
            byte_len_i64,
            VerifyMethod::RehashFull,
            &target_uri,
        )?;

        let real_avail =
            available_space_bytes(&req.staging_dir)?.min(available_space_bytes(target_parent)?);
        let avail = match req.available_space_override {
            Some(v) => real_avail.min(v),
            None => real_avail,
        };
        if source_snap.byte_len > avail {
            return Err(IntakeError::InsufficientSpace);
        }

        let staging_file_name = kernel_staging_file_name(&req.action_id)?;
        let staging_path = req.staging_dir.join(&staging_file_name);
        if fs::symlink_metadata(&staging_path).is_ok() {
            return Err(IntakeError::Conflict);
        }

        let staging_root_canon =
            fs::canonicalize(&req.staging_dir).map_err(|_| IntakeError::Storage)?;
        let staging_root_uri = canonical_local_uri(&staging_root_canon)?;
        let staging_uri = canonical_local_uri(&staging_path)?;

        self.plan_action(&NewActionPlan {
            id: req.action_id.clone(),
            batch_id: req.batch_id.clone(),
            intake_item_id: req.intake_item_id.clone(),
            intent: ActionIntent::CopyArchive,
            source_ref: source_uri,
            source_identity: Some(source_snap.identity.clone()),
            expected_byte_len: Some(byte_len_i64),
            staging_uri: Some(staging_uri),
            target_uri: target_uri.clone(),
            resource_id: None,
            version_id: None,
            replica_id: None,
            compensates_action_id: None,
            created_at: req.timestamp,
        })?;

        self.save_execution_intent(&ActionExecutionIntent {
            action_id: req.action_id.clone(),
            approved_staging_root: Some(staging_root_uri),
            staging_file_name: Some(staging_file_name),
            staging_identity: None,
            source_mtime_token: i64::try_from(source_snap.mtime_token).ok(),
            target_identity: None,
            intended_resource_id: Some(req.resource_id.clone()),
            intended_version_id: Some(req.version_id.clone()),
            intended_replica_id: Some(req.replica_id.clone()),
            intended_decision_id: Some(req.decision_id.clone()),
            intended_project_id: req.project_id.clone(),
            intended_canonical_name: Some(req.canonical_name.clone()),
            intended_category: Some(req.category.clone()),
            intended_sensitivity: Some(req.sensitivity),
            intended_parent_version_id: req.parent_version_id.clone(),
            intended_version_label: req.version_label.clone(),
            intended_artifact_version_ref: req.artifact_version_ref.clone(),
            undo_target_replica_id: None,
            undo_target_version_id: None,
            undo_target_resource_id: None,
            undo_decision_id: None,
            undo_return_decision_id: None,
        })?;

        if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Cancelled,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(0),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("CANCELLED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::Cancelled);
        }

        // Declare guard BEFORE exclusive staging_file so early `?` unwind drops handle first.
        let mut staging_guard = OwnedStagingGuard::new(staging_path.clone(), String::new());
        let open_res = {
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const GENERIC_READ: u32 = 0x8000_0000;
                const GENERIC_WRITE: u32 = 0x4000_0000;
                const DELETE: u32 = 0x0001_0000;
                OpenOptions::new()
                    .write(true)
                    .read(true)
                    .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
                    .share_mode(0)
                    .create_new(true)
                    .open(&staging_path)
            }
            #[cfg(not(windows))]
            {
                OpenOptions::new()
                    .write(true)
                    .read(true)
                    .create_new(true)
                    .open(&staging_path)
            }
        };
        let mut staging_file = match open_res {
            Ok(f) => f,
            Err(_) => {
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Failed,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("STAGING_OPEN_FAILED".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::Storage);
            }
        };

        let staging_snap = inspect_open_file(&staging_file, &req.staging_dir)?;
        if staging_snap.nlink != 1 {
            drop(staging_file);
            return Err(IntakeError::ReparseOrLinkDirectory);
        }
        self.set_staging_identity(&req.action_id, &staging_snap.identity)?;
        staging_guard.set_identity(staging_snap.identity.clone());

        self.advance_action(&ActionProgressUpdate {
            id: req.action_id.clone(),
            stage: ActionStage::Staging,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: Some(0),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: req.timestamp,
        })?;

        let src_parent = req.source_path.parent().ok_or(IntakeError::Invalid)?;
        let mut src_file = match File::open(&req.source_path) {
            Ok(f) => f,
            Err(_) => {
                drop(staging_file);
                staging_guard.cleanup_verified()?;
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Failed,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("SOURCE_OPEN_FAILED".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::SourceChanged);
            }
        };
        if inspect_open_file(&src_file, src_parent)? != source_snap {
            drop(src_file);
            drop(staging_file);
            staging_guard.cleanup_verified()?;
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("SOURCE_CHANGED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::SourceChanged);
        }

        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; COPY_CHUNK_BYTES];
        let mut copied: u64 = 0;
        let mut last_persisted: i64 = 0;
        loop {
            if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
                drop(staging_file);
                staging_guard.cleanup_verified()?;
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Cancelled,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: Some(copied as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("CANCELLED".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::Cancelled);
            }
            let n = match src_file.read(&mut buf) {
                Ok(n) => n,
                Err(_) => {
                    drop(staging_file);
                    staging_guard.cleanup_verified()?;
                    self.advance_action(&ActionProgressUpdate {
                        id: req.action_id.clone(),
                        stage: ActionStage::Failed,
                        staging_uri: None,
                        final_sha256: None,
                        bytes_copied: Some(copied as i64),
                        resource_id: None,
                        version_id: None,
                        replica_id: None,
                        failure_code: Some("SOURCE_READ_FAILED".into()),
                        updated_at: req.timestamp,
                    })?;
                    return Err(IntakeError::Storage);
                }
            };
            if n == 0 {
                break;
            }
            let next_copied = copied.saturating_add(n as u64);
            if next_copied > source_snap.byte_len {
                drop(staging_file);
                staging_guard.cleanup_verified()?;
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Failed,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: Some(copied as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("SOURCE_CHANGED".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::SourceChanged);
            }
            if staging_file.write_all(&buf[..n]).is_err() {
                drop(staging_file);
                staging_guard.cleanup_verified()?;
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Failed,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: Some(copied as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("STAGING_WRITE_FAILED".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::Storage);
            }
            hasher.update(&buf[..n]);
            copied = next_copied;
            on_progress(TransferProgress {
                bytes_copied: copied,
                total_bytes: source_snap.byte_len,
            });
            if (copied as i64) - last_persisted >= PROGRESS_PERSIST_INTERVAL_BYTES {
                last_persisted = copied as i64;
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Staging,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: Some(last_persisted),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: None,
                    updated_at: req.timestamp,
                })?;
            }
        }
        if staging_file.sync_all().is_err() {
            drop(staging_file);
            staging_guard.cleanup_verified()?;
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(copied as i64),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("STAGING_SYNC_FAILED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::Storage);
        }

        // Verify source stability while source handle is still open.
        let post_source = inspect_open_file(&src_file, src_parent);
        drop(src_file);
        if post_source.as_ref() != Ok(&source_snap) || copied != source_snap.byte_len {
            drop(staging_file);
            staging_guard.cleanup_verified()?;
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(copied as i64),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("SOURCE_CHANGED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::SourceChanged);
        }

        // Verify staged file identity and rehash using the SAME verified handle.
        let pre_rehash_snap = inspect_open_file(&staging_file, &req.staging_dir)?;
        if pre_rehash_snap.identity != staging_snap.identity
            || pre_rehash_snap.nlink != 1
            || pre_rehash_snap.byte_len != source_snap.byte_len
        {
            drop(staging_file);
            let _ = staging_guard.cleanup_verified();
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(copied as i64),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("STAGING_IDENTITY_CHANGED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::ChecksumMismatch);
        }

        let stream_sha = format!("{:x}", hasher.finalize());
        let rehash_res = hash_open_file_cancellable(&mut staging_file, cancel_flag);
        let (rehash_sha, staged_len) = match rehash_res {
            Ok(pair) => pair,
            Err(IntakeError::Cancelled) => {
                drop(staging_file);
                staging_guard.cleanup_verified()?;
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Cancelled,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: Some(copied as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("CANCELLED".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::Cancelled);
            }
            Err(err) => {
                drop(staging_file);
                staging_guard.cleanup_verified()?;
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Failed,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: Some(copied as i64),
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("CHECKSUM_MISMATCH".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(err);
            }
        };

        if rehash_sha != stream_sha || staged_len != source_snap.byte_len {
            drop(staging_file);
            staging_guard.cleanup_verified()?;
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(copied as i64),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("CHECKSUM_MISMATCH".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::ChecksumMismatch);
        }

        if bound_item
            .as_ref()
            .is_some_and(|item| item.content_sha256 != rehash_sha)
        {
            drop(staging_file);
            staging_guard.cleanup_verified()?;
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(copied as i64),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("SOURCE_CHANGED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::SourceChanged);
        }

        self.advance_action(&ActionProgressUpdate {
            id: req.action_id.clone(),
            stage: ActionStage::Verifying,
            staging_uri: None,
            final_sha256: Some(rehash_sha.clone()),
            bytes_copied: Some(byte_len_i64),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: req.timestamp,
        })?;

        if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
            drop(staging_file);
            staging_guard.cleanup_verified()?;
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Cancelled,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(byte_len_i64),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("CANCELLED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::Cancelled);
        }

        // Re-verify open staging handle + target parent right before final handle-bound rename.
        validate_local_managed_dir(target_parent)?;
        let pre_commit_staging = inspect_open_file(&staging_file, &req.staging_dir)?;
        if pre_commit_staging.identity != staging_snap.identity || pre_commit_staging.nlink != 1 {
            drop(staging_file);
            return Err(IntakeError::ChecksumMismatch);
        }

        self.advance_action(&ActionProgressUpdate {
            id: req.action_id.clone(),
            stage: ActionStage::Committing,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: req.timestamp,
        })?;

        let rename_res =
            atomic_rename_open_handle_no_replace(&staging_file, &staging_path, &req.target_path);
        drop(staging_file);
        match rename_res {
            Ok(()) => {
                staging_guard.disarm();
            }
            Err(IntakeError::TargetExists) => {
                // Disarm guard so staging copy remains intact for conflict resolution.
                staging_guard.disarm();
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("TARGET_EXISTS".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::TargetExists);
            }
            Err(err) => {
                let _ = staging_guard.cleanup_verified();
                let _ = self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Failed,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("ATOMIC_COMMIT_FAILED".into()),
                    updated_at: req.timestamp,
                });
                return Err(err);
            }
        }

        // Handle-bound digest & identity verification on installed target before metadata commit.
        let (installed_sha, target_snap) =
            hash_verified_open_file(&req.target_path, Some(&staging_snap.identity), true, None)?;
        if installed_sha != rehash_sha || target_snap.byte_len != source_snap.byte_len {
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::ConflictPaused,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("COMMIT_TARGET_DIGEST_MISMATCH".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::ChecksumMismatch);
        }
        self.set_target_identity(&req.action_id, &target_snap.identity)?;

        self.finalize_archived_metadata(
            &req.action_id,
            req.intake_item_id.as_deref(),
            &req.resource_id,
            &req.version_id,
            &req.replica_id,
            &req.decision_id,
            req.project_id.clone(),
            &req.canonical_name,
            &req.category,
            req.sensitivity,
            req.parent_version_id.clone(),
            req.version_label.clone(),
            req.artifact_version_ref.clone(),
            &rehash_sha,
            byte_len_i64,
            ReplicaAdapter::LocalFs,
            &target_uri,
            VerifyMethod::RehashFull,
            req.timestamp,
        )
    }

    pub fn check_fast_move_eligibility(
        &self,
        managed_unsorted_root: Option<&Path>,
        source_path: &Path,
        target_path: &Path,
    ) -> Result<FileSnapshot> {
        let Some(root) = managed_unsorted_root else {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::NotConfigured,
            ));
        };
        if validate_local_managed_dir(root).is_err() {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::SyncedOrCloudDirectory,
            ));
        }
        let src_parent = source_path.parent().ok_or(IntakeError::Invalid)?;
        let dst_parent = target_path.parent().ok_or(IntakeError::Invalid)?;
        match validate_local_managed_dir(src_parent) {
            Ok(()) => {}
            Err(IntakeError::ReparseOrLinkDirectory) => {
                return Err(IntakeError::FastMoveIneligible(
                    FastMoveIneligibleReason::HardLinkOrReparse,
                ));
            }
            Err(_) => {
                return Err(IntakeError::FastMoveIneligible(
                    FastMoveIneligibleReason::SyncedOrCloudDirectory,
                ));
            }
        }
        match validate_local_managed_dir(dst_parent) {
            Ok(()) => {}
            Err(IntakeError::ReparseOrLinkDirectory) => {
                return Err(IntakeError::FastMoveIneligible(
                    FastMoveIneligibleReason::HardLinkOrReparse,
                ));
            }
            Err(_) => {
                return Err(IntakeError::FastMoveIneligible(
                    FastMoveIneligibleReason::SyncedOrCloudDirectory,
                ));
            }
        }

        let canon_root = fs::canonicalize(root).map_err(|_| {
            IntakeError::FastMoveIneligible(FastMoveIneligibleReason::OutsideManagedUnsorted)
        })?;
        let canon_src = fs::canonicalize(source_path).map_err(|_| {
            IntakeError::FastMoveIneligible(FastMoveIneligibleReason::SourceChanged)
        })?;
        if !canon_src.starts_with(&canon_root) || canon_src == canon_root {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::OutsideManagedUnsorted,
            ));
        }

        let snap = inspect_source_file(source_path).map_err(|err| match err {
            IntakeError::ReparseOrLinkDirectory => {
                IntakeError::FastMoveIneligible(FastMoveIneligibleReason::HardLinkOrReparse)
            }
            IntakeError::SyncedOrCloudDirectory => {
                IntakeError::FastMoveIneligible(FastMoveIneligibleReason::SyncedOrCloudDirectory)
            }
            IntakeError::NotFound => {
                IntakeError::FastMoveIneligible(FastMoveIneligibleReason::SourceChanged)
            }
            other => other,
        })?;
        if snap.nlink != 1 {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::HardLinkOrReparse,
            ));
        }
        let dst_vol = volume_id_for_existing_dir(dst_parent)?;
        if snap.volume_id != dst_vol {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::CrossVolume,
            ));
        }
        if fs::symlink_metadata(target_path).is_ok() {
            return Err(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::TargetExists,
            ));
        }
        Ok(snap)
    }

    pub fn fast_move_archive_file(
        &mut self,
        req: &FastMoveArchiveRequest,
    ) -> Result<ArchiveOutcome> {
        self.fast_move_archive_file_cancellable(req, None)
    }

    pub fn fast_move_archive_file_cancellable(
        &mut self,
        req: &FastMoveArchiveRequest,
        cancel_flag: Option<&AtomicBool>,
    ) -> Result<ArchiveOutcome> {
        let _active_guard = acquire_active_action(&req.action_id)?;

        validate_common_archive_fields(
            &req.action_id,
            &req.batch_id,
            &req.resource_id,
            &req.version_id,
            &req.replica_id,
            &req.decision_id,
            &req.canonical_name,
            &req.category,
            &req.project_id,
            &req.parent_version_id,
            &req.version_label,
            &req.artifact_version_ref,
            &req.intake_item_id,
            req.timestamp,
        )?;
        if req.target_path.file_name().is_none() {
            return Err(IntakeError::Invalid);
        }
        if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(IntakeError::Cancelled);
        }

        let pre_snap = self.check_fast_move_eligibility(
            req.managed_unsorted_root.as_deref(),
            &req.source_path,
            &req.target_path,
        )?;
        let src_parent = req.source_path.parent().ok_or(IntakeError::Invalid)?;
        let target_parent = req.target_path.parent().ok_or(IntakeError::Invalid)?;
        let mut src_file = open_exclusive_for_rename(&req.source_path)?;
        let open_snap = inspect_open_file(&src_file, src_parent)?;
        if open_snap != pre_snap || open_snap.nlink != 1 {
            return Err(IntakeError::SourceChanged);
        }
        let byte_len_i64 = i64::try_from(pre_snap.byte_len).map_err(|_| IntakeError::Invalid)?;
        let source_uri = canonical_local_uri(&req.source_path)?;
        let target_uri = canonical_local_uri(&req.target_path)?;

        let bound_item = match req.intake_item_id.as_deref() {
            Some(item_id) => {
                let item = Self::read_item(&self.db, item_id)?.ok_or(IntakeError::NotFound)?;
                if item.batch_id != req.batch_id {
                    return Err(IntakeError::Conflict);
                }
                if item.byte_len != byte_len_i64
                    || (item.source_ref.starts_with("file://") && item.source_ref != source_uri)
                {
                    return Err(IntakeError::SourceChanged);
                }
                Some(item)
            }
            None => None,
        };

        let (sha, read_len) = hash_open_file_cancellable(&mut src_file, cancel_flag)?;
        let hashed_snap = inspect_open_file(&src_file, src_parent)?;
        if hashed_snap != pre_snap || read_len != pre_snap.byte_len {
            return Err(IntakeError::SourceChanged);
        }
        if bound_item
            .as_ref()
            .is_some_and(|item| item.content_sha256 != sha)
        {
            return Err(IntakeError::SourceChanged);
        }

        self.preflight_archive_ids(
            &req.action_id,
            req.intake_item_id.as_deref(),
            &req.resource_id,
            &req.version_id,
            &req.replica_id,
            &req.decision_id,
            &req.project_id,
            &req.canonical_name,
            &req.category,
            req.sensitivity,
            &req.parent_version_id,
            &req.version_label,
            &req.artifact_version_ref,
            Some(&sha),
            byte_len_i64,
            VerifyMethod::StreamSha256,
            &target_uri,
        )?;

        self.plan_action(&NewActionPlan {
            id: req.action_id.clone(),
            batch_id: req.batch_id.clone(),
            intake_item_id: req.intake_item_id.clone(),
            intent: ActionIntent::FastMoveArchive,
            source_ref: source_uri,
            source_identity: Some(pre_snap.identity.clone()),
            expected_byte_len: Some(byte_len_i64),
            staging_uri: None,
            target_uri: target_uri.clone(),
            resource_id: None,
            version_id: None,
            replica_id: None,
            compensates_action_id: None,
            created_at: req.timestamp,
        })?;

        self.save_execution_intent(&ActionExecutionIntent {
            action_id: req.action_id.clone(),
            approved_staging_root: None,
            staging_file_name: None,
            staging_identity: None,
            source_mtime_token: Some(pre_snap.mtime_token as i64),
            target_identity: None,
            intended_resource_id: Some(req.resource_id.clone()),
            intended_version_id: Some(req.version_id.clone()),
            intended_replica_id: Some(req.replica_id.clone()),
            intended_decision_id: Some(req.decision_id.clone()),
            intended_project_id: req.project_id.clone(),
            intended_canonical_name: Some(req.canonical_name.clone()),
            intended_category: Some(req.category.clone()),
            intended_sensitivity: Some(req.sensitivity),
            intended_parent_version_id: req.parent_version_id.clone(),
            intended_version_label: req.version_label.clone(),
            intended_artifact_version_ref: req.artifact_version_ref.clone(),
            undo_target_replica_id: None,
            undo_target_version_id: None,
            undo_target_resource_id: None,
            undo_decision_id: None,
            undo_return_decision_id: None,
        })?;

        self.advance_action(&ActionProgressUpdate {
            id: req.action_id.clone(),
            stage: ActionStage::Verifying,
            staging_uri: None,
            final_sha256: Some(sha.clone()),
            bytes_copied: Some(byte_len_i64),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: req.timestamp,
        })?;

        if cancel_flag.is_some_and(|c| c.load(Ordering::Relaxed)) {
            drop(src_file);
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Cancelled,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(byte_len_i64),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("CANCELLED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::Cancelled);
        }

        // Re-validate directories + open source handle right before handle-bound rename.
        if let Some(root) = req.managed_unsorted_root.as_deref() {
            validate_local_managed_dir(root)?;
        }
        validate_local_managed_dir(src_parent)?;
        validate_local_managed_dir(target_parent)?;
        let pre_move_open = inspect_open_file(&src_file, src_parent)?;
        if pre_move_open != pre_snap {
            drop(src_file);
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("SOURCE_CHANGED".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::SourceChanged);
        }
        if fs::symlink_metadata(&req.target_path).is_ok() {
            drop(src_file);
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::ConflictPaused,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("TARGET_EXISTS".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::TargetExists);
        }

        self.advance_action(&ActionProgressUpdate {
            id: req.action_id.clone(),
            stage: ActionStage::Committing,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: req.timestamp,
        })?;

        let move_res =
            atomic_rename_open_handle_no_replace(&src_file, &req.source_path, &req.target_path);
        drop(src_file);
        match move_res {
            Ok(()) => {}
            Err(IntakeError::TargetExists) => {
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("TARGET_EXISTS".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(IntakeError::TargetExists);
            }
            Err(err) => {
                self.advance_action(&ActionProgressUpdate {
                    id: req.action_id.clone(),
                    stage: ActionStage::Failed,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("ATOMIC_MOVE_FAILED".into()),
                    updated_at: req.timestamp,
                })?;
                return Err(err);
            }
        }

        // Handle-bound verification of installed target (identity, length, nlink, mtime, digest).
        let (post_sha, moved_snap) =
            hash_verified_open_file(&req.target_path, Some(&pre_snap.identity), true, None)?;
        if moved_snap.byte_len != pre_snap.byte_len
            || moved_snap.mtime_token != pre_snap.mtime_token
            || post_sha != sha
        {
            self.advance_action(&ActionProgressUpdate {
                id: req.action_id.clone(),
                stage: ActionStage::ConflictPaused,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("MOVED_IDENTITY_MISMATCH".into()),
                updated_at: req.timestamp,
            })?;
            return Err(IntakeError::SourceChanged);
        }
        self.set_target_identity(&req.action_id, &moved_snap.identity)?;

        self.finalize_archived_metadata(
            &req.action_id,
            req.intake_item_id.as_deref(),
            &req.resource_id,
            &req.version_id,
            &req.replica_id,
            &req.decision_id,
            req.project_id.clone(),
            &req.canonical_name,
            &req.category,
            req.sensitivity,
            req.parent_version_id.clone(),
            req.version_label.clone(),
            req.artifact_version_ref.clone(),
            &sha,
            byte_len_i64,
            ReplicaAdapter::LocalFs,
            &target_uri,
            VerifyMethod::StreamSha256,
            req.timestamp,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finalize_archived_metadata(
        &mut self,
        action_id: &str,
        intake_item_id: Option<&str>,
        resource_id: &str,
        version_id: &str,
        replica_id: &str,
        decision_id: &str,
        project_id: Option<String>,
        canonical_name: &str,
        category: &str,
        sensitivity: SensitivityClass,
        parent_version_id: Option<String>,
        version_label: Option<String>,
        artifact_version_ref: Option<String>,
        sha256: &str,
        byte_len: i64,
        adapter: ReplicaAdapter,
        location_uri: &str,
        verify_method: VerifyMethod,
        timestamp: i64,
    ) -> Result<ArchiveOutcome> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let resource = match Self::read_resource(&tx, resource_id)? {
            Some(existing) => {
                if existing.project_id != project_id
                    || existing.canonical_name != canonical_name
                    || existing.category != category
                    || existing.sensitivity != sensitivity
                {
                    return Err(IntakeError::Conflict);
                }
                existing
            }
            None => {
                let inserted = tx.execute(
                    "INSERT INTO resources
                        (id, owner_instance, revision, project_id, canonical_name, category,
                         sensitivity, created_at, updated_at)
                     VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?7) ON CONFLICT(id) DO NOTHING",
                    params![
                        resource_id,
                        self.owner_id,
                        project_id,
                        canonical_name,
                        category,
                        sensitivity.as_str(),
                        timestamp,
                    ],
                )?;
                if inserted != 1 {
                    return Err(IntakeError::Conflict);
                }
                Self::read_resource(&tx, resource_id)?.ok_or(IntakeError::Storage)?
            }
        };

        let version = match Self::read_version(&tx, version_id)? {
            Some(existing) => {
                if existing.resource_id != resource.id
                    || existing.parent_version_id != parent_version_id
                    || existing.version_label != version_label
                    || existing.content_sha256 != sha256
                    || existing.byte_len != byte_len
                    || existing.artifact_version_ref != artifact_version_ref
                {
                    return Err(IntakeError::Conflict);
                }
                existing
            }
            None => {
                if let Some(ref pid) = parent_version_id {
                    super::ensure_exists(&tx, "resource_versions", pid)?;
                    super::ensure_version_belongs_to_resource(&tx, pid, &resource.id)?;
                }
                let inserted = tx.execute(
                    "INSERT INTO resource_versions
                        (id, resource_id, parent_version_id, version_label, content_sha256,
                         byte_len, artifact_version_ref, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(id) DO NOTHING",
                    params![
                        version_id,
                        resource.id,
                        parent_version_id,
                        version_label,
                        sha256,
                        byte_len,
                        artifact_version_ref,
                        timestamp,
                    ],
                )?;
                if inserted != 1 {
                    return Err(IntakeError::Conflict);
                }
                Self::read_version(&tx, version_id)?.ok_or(IntakeError::Storage)?
            }
        };

        let replica = match Self::read_replica(&tx, replica_id)? {
            Some(existing) => {
                if existing.version_id != version.id
                    || existing.adapter != adapter
                    || existing.replica_kind != ReplicaKind::Exact
                    || existing.location_uri != location_uri
                    || existing.availability != ReplicaAvailability::Available
                    || existing.verify_method != Some(verify_method)
                    || existing.verified_sha256.as_deref() != Some(sha256)
                {
                    return Err(IntakeError::Conflict);
                }
                existing
            }
            None => {
                let inserted = tx.execute(
                    "INSERT INTO version_replicas
                        (id, version_id, adapter, location_uri, replica_kind, derived_from_replica_id,
                         availability, verified_sha256, verify_method, verified_at, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 'exact', NULL, 'available', ?5, ?6, ?7, ?7, ?7)
                     ON CONFLICT(id) DO NOTHING",
                    params![
                        replica_id,
                        version.id,
                        adapter.as_str(),
                        location_uri,
                        sha256,
                        verify_method.as_str(),
                        timestamp,
                    ],
                )?;
                if inserted != 1 {
                    return Err(IntakeError::Conflict);
                }
                Self::read_replica(&tx, replica_id)?.ok_or(IntakeError::Storage)?
            }
        };

        if let Some(item_id) = intake_item_id {
            super::ensure_exists(&tx, "intake_items", item_id)?;
            let next_seq: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM intake_decisions WHERE intake_item_id=?1",
                [item_id],
                |r| r.get(0),
            )?;
            let inserted = tx.execute(
                "INSERT INTO intake_decisions
                    (id, intake_item_id, seq, decision_kind, project_id, resource_id,
                     version_id, replica_id, journal_id, decided_at)
                 VALUES (?1, ?2, ?3, 'filed', ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(id) DO NOTHING",
                params![
                    decision_id,
                    item_id,
                    next_seq,
                    project_id,
                    resource.id,
                    version.id,
                    replica.id,
                    action_id,
                    timestamp,
                ],
            )?;
            if inserted != 1 {
                let existing =
                    Self::read_decision(&tx, decision_id)?.ok_or(IntakeError::Storage)?;
                if existing.intake_item_id != item_id
                    || existing.decision_kind != DecisionKind::Filed
                    || existing.project_id != project_id
                    || existing.resource_id.as_deref() != Some(resource.id.as_str())
                    || existing.version_id.as_deref() != Some(version.id.as_str())
                    || existing.replica_id.as_deref() != Some(replica.id.as_str())
                    || existing.journal_id.as_deref() != Some(action_id)
                {
                    return Err(IntakeError::Conflict);
                }
            }
        }

        let existing_act = Self::read_action(&tx, action_id)?.ok_or(IntakeError::NotFound)?;
        if !existing_act
            .intent
            .can_transition(existing_act.stage, ActionStage::Committed)
        {
            return Err(IntakeError::InvalidTransition);
        }
        tx.execute(
            "UPDATE action_journal
             SET stage='committed', final_sha256=COALESCE(final_sha256, ?2),
                 bytes_copied=?3, resource_id=?4, version_id=?5, replica_id=?6, updated_at=?7
             WHERE id=?1",
            params![
                action_id,
                sha256,
                byte_len,
                resource.id,
                version.id,
                replica.id,
                timestamp,
            ],
        )?;

        super::search_and_undo::refresh_search_doc_tx(&tx, &resource.id, None, timestamp)?;
        let journal = Self::read_action(&tx, action_id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;

        Ok(ArchiveOutcome {
            resource,
            version,
            replica,
            journal,
        })
    }
}
