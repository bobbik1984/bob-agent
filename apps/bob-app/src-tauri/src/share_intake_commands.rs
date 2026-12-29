//! Cross-platform Tauri commands, envelope validation, isolated local-only persistence,
//! two-phase idempotent commit, ephemeral one-time file staging, and staging cleanup for
//! Android `ACTION_SEND` low-friction share intake (`WP-P1.4` Phase 1).
//!
//! Privacy & Reliability invariants (`GENOME §07.4` / `BOB-D-025`):
//! - Never scans device folders, MediaStore, screenshots, notifications, or clipboard.
//! - Never auto-saves or auto-uploads to cloud or Remote Home before explicit user choice.
//! - `saved` shares persist ONLY into `<bob_data_dir>/local-share-intake/` (`batches.jsonl`
//!   + `files/`), completely isolated from `kernel.sqlite`'s synced `captures`/`notes`
//!   tables so `home_link.rs` / peer sync can NEVER auto-replicate them.
//! - `once` shares with image/file items copy bytes into `<bob_data_dir>/ephemeral-share-once/<batch_id>/`,
//!   cleaned immediately via `app_share_intake_clear_ephemeral` and swept on every app startup.
//! - Two-phase idempotent commit: peeks batch, checks ledger deduplication by `batch_id`,
//!   validates ALL items upfront, persists atomically (rolling back on error WITHOUT popping
//!   the queue), and verifies `acknowledgePendingShare(batch_id)` after commit succeeds.
//! - `app_share_intake_discard` drops pending batches without failing on text-size validation
//!   so an oversized batch can never permanently jam the queue.

use crate::portable::BobPortablePath;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{Manager, State};

pub const SHARE_STAGING_DIR_NAME: &str = "share-intake-staging";
pub const LOCAL_SHARE_STORE_DIR_NAME: &str = "local-share-intake";
pub const EPHEMERAL_SHARE_ONCE_DIR_NAME: &str = "ephemeral-share-once";
pub const LOCAL_SHARE_LEDGER_FILE: &str = "batches.jsonl";
pub const LOCAL_SHARE_FILES_DIR: &str = "files";
pub const MAX_SHARE_ITEMS: usize = 10;
pub const MAX_SHARE_FILE_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_SHARE_TEXT_BYTES: usize = 64 * 1024;
const MAX_QUEUED_BATCHES: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareIntakeItem {
    pub item_id: String,
    pub kind: String,
    pub mime_type: String,
    pub display_name: String,
    pub text_content: Option<String>,
    pub staged_path: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareIntakePayload {
    pub batch_id: String,
    pub received_at_ms: i64,
    pub source_hint: String,
    pub items: Vec<ShareIntakeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalSavedShareItem {
    pub save_id: String,
    pub item_id: String,
    pub kind: String,
    pub mime_type: String,
    pub display_name: String,
    pub text_content: Option<String>,
    pub local_file_path: Option<String>,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalSavedShareBatch {
    pub batch_id: String,
    pub delegation_mode: String,
    pub project_id: Option<String>,
    pub allow_cloud_llm: bool,
    pub local_only: bool,
    pub sync_eligible: bool,
    pub saved_at_ms: i64,
    pub source_hint: String,
    pub items: Vec<LocalSavedShareItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareIntakeDecisionReceipt {
    pub batch_id: String,
    pub delegation_mode: String,
    pub project_id: Option<String>,
    pub allow_cloud_llm: bool,
    pub local_only: bool,
    pub sync_eligible: bool,
    pub persisted_locally: bool,
    pub sent_to_cloud: bool,
    pub saved_capture_ids: Vec<String>,
    pub ephemeral_prompt_text: Option<String>,
    pub ephemeral_paths: Vec<String>,
    pub items: Vec<ShareIntakeItem>,
    pub cleaned_staged_files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareIntakeDiscardReceipt {
    pub batch_id: Option<String>,
    pub discarded: bool,
    pub cleaned_staged_files: usize,
}

#[derive(Default)]
pub struct ShareIntakeState {
    pending: Arc<Mutex<VecDeque<ShareIntakePayload>>>,
    ledger_lock: Arc<Mutex<()>>,
}

impl ShareIntakeState {
    #[allow(dead_code)]
    pub fn enqueue(&self, payload: ShareIntakePayload) -> Result<(), &'static str> {
        let validated = validate_share_payload(&payload)?;
        let mut queue = self
            .pending
            .lock()
            .map_err(|_| "SHARE_INTAKE_LOCK_FAILED")?;
        while queue.len() >= MAX_QUEUED_BATCHES {
            queue.pop_front();
        }
        queue.push_back(validated);
        Ok(())
    }

    #[cfg(test)]
    fn enqueue_unchecked(&self, payload: ShareIntakePayload) {
        let mut queue = self.pending.lock().unwrap();
        queue.push_back(payload);
    }

    pub fn peek(&self) -> Result<Option<ShareIntakePayload>, &'static str> {
        let queue = self
            .pending
            .lock()
            .map_err(|_| "SHARE_INTAKE_LOCK_FAILED")?;
        Ok(queue.front().cloned())
    }

    pub fn peek_by_id(&self, batch_id: Option<&str>) -> Result<Option<ShareIntakePayload>, &'static str> {
        let queue = self
            .pending
            .lock()
            .map_err(|_| "SHARE_INTAKE_LOCK_FAILED")?;
        let target = batch_id.map(str::trim).filter(|s| !s.is_empty());
        match target {
            None => Ok(queue.front().cloned()),
            Some(id) => Ok(queue.iter().find(|b| b.batch_id == id).cloned()),
        }
    }

    pub fn pop(&self, batch_id: Option<&str>) -> Result<Option<ShareIntakePayload>, &'static str> {
        let mut queue = self
            .pending
            .lock()
            .map_err(|_| "SHARE_INTAKE_LOCK_FAILED")?;
        let target = batch_id.map(str::trim).filter(|s| !s.is_empty());
        match target {
            None => Ok(queue.pop_front()),
            Some(id) => {
                if let Some(pos) = queue.iter().position(|b| b.batch_id == id) {
                    Ok(queue.remove(pos))
                } else {
                    Ok(None)
                }
            }
        }
    }
}

fn unix_ms() -> Result<i64, &'static str> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "CLOCK_UNAVAILABLE")?
        .as_millis();
    i64::try_from(ms).map_err(|_| "CLOCK_UNAVAILABLE")
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn sanitize_share_filename(raw: &str) -> String {
    let no_nul = raw.replace('\0', "_");
    let tail = no_nul
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("");
    let cleaned: String = tail
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let pre_trimmed = cleaned.trim().trim_matches('.');
    let collapsed = pre_trimmed.replace("..", "_");
    let trimmed = collapsed.trim().trim_matches('.');
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '_' || c == '.' || c.is_whitespace()) {
        return "shared_item".to_string();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 120 {
        return trimmed.to_string();
    }
    if let Some(dot_idx) = chars.iter().rposition(|&c| c == '.') {
        let ext_len = chars.len() - dot_idx;
        if dot_idx > 0 && ext_len > 1 && ext_len <= 16 {
            let prefix_len = 120 - ext_len;
            let prefix: String = chars[..prefix_len].iter().collect();
            let ext: String = chars[dot_idx..].iter().collect();
            return format!("{prefix}{ext}");
        }
    }
    chars[..120].iter().collect()
}

pub fn validate_share_payload(
    payload: &ShareIntakePayload,
) -> Result<ShareIntakePayload, &'static str> {
    let batch_id = payload.batch_id.trim();
    if batch_id.is_empty()
        || batch_id.len() > 128
        || batch_id.contains('\0')
        || batch_id.contains('/')
        || batch_id.contains('\\')
        || batch_id.contains("..")
    {
        return Err("SHARE_INTAKE_INVALID_BATCH");
    }
    if payload.items.is_empty() {
        return Err("SHARE_INTAKE_EMPTY_BATCH");
    }
    if payload.items.len() > MAX_SHARE_ITEMS {
        return Err("SHARE_INTAKE_TOO_MANY_ITEMS");
    }

    let source_hint = if payload.source_hint.trim().is_empty() {
        "android_share_sheet".to_string()
    } else {
        payload.source_hint.trim().to_string()
    };

    let mut clean_items = Vec::with_capacity(payload.items.len());
    for (idx, item) in payload.items.iter().enumerate() {
        let kind = item.kind.trim();
        if !matches!(kind, "text" | "url" | "image" | "file") {
            return Err("SHARE_INTAKE_INVALID_KIND");
        }
        if item.size_bytes > MAX_SHARE_FILE_BYTES {
            return Err("SHARE_INTAKE_FILE_TOO_LARGE");
        }
        if let Some(ref text) = item.text_content {
            if text.contains('\0') {
                return Err("SHARE_INTAKE_INVALID_TEXT");
            }
            if text.len() > MAX_SHARE_TEXT_BYTES {
                return Err("SHARE_INTAKE_TEXT_TOO_LARGE");
            }
        }
        if let Some(ref staged) = item.staged_path {
            if staged.contains('\0') {
                return Err("SHARE_INTAKE_INVALID_PATH");
            }
            let p = Path::new(staged);
            if p.components().any(|c| matches!(c, Component::ParentDir)) {
                return Err("SHARE_INTAKE_INVALID_PATH");
            }
        }
        let item_id = if item.item_id.trim().is_empty() {
            format!("item-{}", idx + 1)
        } else {
            sanitize_share_filename(item.item_id.trim())
        };
        let mime_type = if item.mime_type.trim().is_empty() {
            if matches!(kind, "text" | "url") {
                "text/plain".to_string()
            } else {
                "application/octet-stream".to_string()
            }
        } else {
            item.mime_type.trim().to_string()
        };
        clean_items.push(ShareIntakeItem {
            item_id,
            kind: kind.to_string(),
            mime_type,
            display_name: sanitize_share_filename(&item.display_name),
            text_content: item.text_content.clone(),
            staged_path: item.staged_path.clone(),
            size_bytes: item.size_bytes,
        });
    }

    Ok(ShareIntakePayload {
        batch_id: batch_id.to_string(),
        received_at_ms: payload.received_at_ms,
        source_hint,
        items: clean_items,
    })
}

fn verify_path_within_staging(staging_root: &Path, candidate: &Path) -> Result<PathBuf, &'static str> {
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("SHARE_INTAKE_PATH_ESCAPE");
    }
    let canon_root = match fs::canonicalize(staging_root) {
        Ok(p) => p,
        Err(err) if err.kind() == ErrorKind::NotFound => return Err("SHARE_INTAKE_PATH_ESCAPE"),
        Err(_) => return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE"),
    };
    let meta = match fs::symlink_metadata(candidate) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Err("SHARE_INTAKE_FILE_MISSING"),
        Err(_) => return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE"),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err("SHARE_INTAKE_PATH_ESCAPE");
    }
    let canon_target = fs::canonicalize(candidate).map_err(|_| "SHARE_INTAKE_PATH_ESCAPE")?;
    if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
        return Err("SHARE_INTAKE_PATH_ESCAPE");
    }
    Ok(canon_target)
}

/// Deletes staged temp files strictly within `staging_root`.
/// Fails with `SHARE_INTAKE_PATH_ESCAPE` if any staged_path points outside `staging_root`
/// or through a symlink.
pub fn cleanup_staged_files_in_root(
    staging_root: &Path,
    items: &[ShareIntakeItem],
) -> Result<usize, &'static str> {
    let canon_root = match fs::canonicalize(staging_root) {
        Ok(p) => p,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            for item in items {
                if let Some(ref raw) = item.staged_path {
                    let p = Path::new(raw);
                    if p.exists()
                        || p.components()
                            .any(|c| matches!(c, Component::ParentDir))
                    {
                        return Err("SHARE_INTAKE_PATH_ESCAPE");
                    }
                }
            }
            return Ok(0);
        }
        Err(_) => return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE"),
    };

    let mut deleted = 0usize;
    let mut parents_to_prune: Vec<PathBuf> = Vec::new();
    for item in items {
        let Some(ref raw) = item.staged_path else {
            continue;
        };
        let p = Path::new(raw);
        match verify_path_within_staging(&canon_root, p) {
            Ok(canon_target) => {
                if let Some(parent) = canon_target.parent() {
                    if parent.starts_with(&canon_root) && parent != canon_root {
                        parents_to_prune.push(parent.to_path_buf());
                    }
                }
                fs::remove_file(&canon_target).map_err(|_| "SHARE_INTAKE_CLEANUP_FAILED")?;
                deleted += 1;
            }
            Err("SHARE_INTAKE_FILE_MISSING") => continue,
            Err(err) => return Err(err),
        }
    }

    for parent in parents_to_prune {
        if parent.starts_with(&canon_root) && parent != canon_root {
            let _ = fs::remove_dir(&parent);
        }
    }
    Ok(deleted)
}

/// Sweeps `<data_dir>/ephemeral-share-once/` on app startup so one-time share files
/// never survive a restart.
pub fn sweep_ephemeral_once_dir(data_dir: &Path) -> usize {
    let root = data_dir.join(EPHEMERAL_SHARE_ONCE_DIR_NAME);
    clear_ephemeral_once_in_root(&root, None).unwrap_or(0)
}

pub fn clear_ephemeral_once_in_root(
    ephemeral_root: &Path,
    batch_id: Option<&str>,
) -> Result<usize, &'static str> {
    let canon_root = match fs::canonicalize(ephemeral_root) {
        Ok(p) => p,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE"),
    };

    let mut removed = 0usize;
    if let Some(raw_id) = batch_id.map(str::trim).filter(|s| !s.is_empty()) {
        if raw_id.contains('/') || raw_id.contains('\\') || raw_id.contains("..") || raw_id.contains('\0') {
            return Err("SHARE_INTAKE_INVALID_BATCH");
        }
        let target = canon_root.join(sanitize_share_filename(raw_id));
        match fs::symlink_metadata(&target) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err("SHARE_INTAKE_PATH_ESCAPE");
                }
                let canon_target = fs::canonicalize(&target).map_err(|_| "SHARE_INTAKE_PATH_ESCAPE")?;
                if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
                    return Err("SHARE_INTAKE_PATH_ESCAPE");
                }
                if canon_target.is_dir() {
                    if let Ok(entries) = fs::read_dir(&canon_target) {
                        removed += entries.flatten().count();
                    }
                    fs::remove_dir_all(&canon_target).map_err(|_| "SHARE_INTAKE_CLEANUP_FAILED")?;
                } else if canon_target.is_file() {
                    fs::remove_file(&canon_target).map_err(|_| "SHARE_INTAKE_CLEANUP_FAILED")?;
                    removed += 1;
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE"),
        }
        return Ok(removed);
    }

    let entries = fs::read_dir(&canon_root).map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&path) else { continue };
        if !canon.starts_with(&canon_root) || canon == canon_root {
            continue;
        }
        if canon.is_dir() {
            if let Ok(subs) = fs::read_dir(&canon) {
                removed += subs.flatten().count();
            }
            let _ = fs::remove_dir_all(&canon);
        } else if canon.is_file() && fs::remove_file(&canon).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

fn resolve_staging_root<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> PathBuf {
    if let Ok(cache_dir) = app.path().app_cache_dir() {
        return cache_dir.join(SHARE_STAGING_DIR_NAME);
    }
    app.bob_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("cache")
        .join(SHARE_STAGING_DIR_NAME)
}

fn resolve_local_store_root<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<PathBuf, &'static str> {
    let dir = app
        .bob_data_dir()
        .map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?
        .join(LOCAL_SHARE_STORE_DIR_NAME);
    Ok(dir)
}

fn resolve_ephemeral_once_root<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<PathBuf, &'static str> {
    let dir = app
        .bob_data_dir()
        .map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?
        .join(EPHEMERAL_SHARE_ONCE_DIR_NAME);
    Ok(dir)
}

fn format_ephemeral_prompt(items: &[ShareIntakeItem]) -> String {
    let mut parts = Vec::with_capacity(items.len());
    for item in items {
        if let Some(ref text) = item.text_content {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
                continue;
            }
        }
        parts.push(format!(
            "[{} · {} · {} B]",
            item.display_name, item.mime_type, item.size_bytes
        ));
    }
    parts.join("\n")
}

fn copy_bounded_with_sha256(src: &Path, dst: &Path) -> Result<(u64, String), &'static str> {
    let mut input = File::open(src).map_err(|_| "SHARE_INTAKE_FILE_READ_FAILED")?;
    let mut output = File::create(dst).map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = input
            .read(&mut buf)
            .map_err(|_| "SHARE_INTAKE_FILE_READ_FAILED")?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_SHARE_FILE_BYTES {
            drop(output);
            let _ = fs::remove_file(dst);
            return Err("SHARE_INTAKE_FILE_TOO_LARGE");
        }
        hasher.update(&buf[..n]);
        output
            .write_all(&buf[..n])
            .map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
    }
    output
        .sync_all()
        .map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok((total, hex))
}

fn append_local_batch_atomically(
    store_root: &Path,
    batch: &LocalSavedShareBatch,
) -> Result<(), &'static str> {
    fs::create_dir_all(store_root).map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
    let ledger_path = store_root.join(LOCAL_SHARE_LEDGER_FILE);
    let mut existing = match fs::read(&ledger_path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
        Err(_) => return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE"),
    };
    let mut line = serde_json::to_vec(batch).map_err(|_| "SHARE_INTAKE_ENCODE_FAILED")?;
    line.push(b'\n');
    existing.extend_from_slice(&line);

    let tmp_path = store_root.join(format!("{LOCAL_SHARE_LEDGER_FILE}.{}.tmp", batch.batch_id));
    {
        let mut tmp_file =
            File::create(&tmp_path).map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
        tmp_file
            .write_all(&existing)
            .map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
        tmp_file
            .sync_all()
            .map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
    }
    fs::rename(&tmp_path, &ledger_path).map_err(|_| {
        let _ = fs::remove_file(&tmp_path);
        "SHARE_INTAKE_STORAGE_UNAVAILABLE"
    })?;
    Ok(())
}

pub fn read_local_saved_batches(store_root: &Path) -> Result<Vec<LocalSavedShareBatch>, &'static str> {
    let ledger_path = store_root.join(LOCAL_SHARE_LEDGER_FILE);
    let raw = match fs::read_to_string(&ledger_path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE"),
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: LocalSavedShareBatch =
            serde_json::from_str(trimmed).map_err(|_| "SHARE_INTAKE_LEDGER_CORRUPT")?;
        out.push(parsed);
    }
    Ok(out)
}

fn receipt_from_existing_batch(existing: &LocalSavedShareBatch) -> ShareIntakeDecisionReceipt {
    let saved_ids = existing.items.iter().map(|i| i.save_id.clone()).collect();
    let items = existing
        .items
        .iter()
        .map(|i| ShareIntakeItem {
            item_id: i.item_id.clone(),
            kind: i.kind.clone(),
            mime_type: i.mime_type.clone(),
            display_name: i.display_name.clone(),
            text_content: i.text_content.clone(),
            staged_path: None,
            size_bytes: i.size_bytes,
        })
        .collect();
    ShareIntakeDecisionReceipt {
        batch_id: existing.batch_id.clone(),
        delegation_mode: existing.delegation_mode.clone(),
        project_id: existing.project_id.clone(),
        allow_cloud_llm: existing.allow_cloud_llm,
        local_only: existing.local_only,
        sync_eligible: existing.sync_eligible,
        persisted_locally: true,
        sent_to_cloud: false,
        saved_capture_ids: saved_ids,
        ephemeral_prompt_text: None,
        ephemeral_paths: Vec::new(),
        items,
        cleaned_staged_files: 0,
    }
}

/// Phase-1 atomic persistence (or ephemeral one-time file staging) WITHOUT popping the source queue.
/// - For `saved`: checks idempotent deduplication in `batches.jsonl` by `batch_id` before
///   touching disk; if already committed, returns the existing committed receipt without
///   duplicating the ledger or overwriting committed files.
/// - For `once`: copies any staged image/file items into `<bob_data_dir>/ephemeral-share-once/<batch_id>/`
///   so bytes remain available for the current chat turn and are cleared on send/cancel/switch/startup.
/// - On ANY validation or I/O error, rolls back all temporary files so the caller leaves
///   the pending queue intact for retry or discard.
#[allow(clippy::too_many_arguments)]
fn commit_payload_isolated(
    payload: &ShareIntakePayload,
    delegation_mode: &str,
    project_id: Option<String>,
    allow_cloud_llm: bool,
    staging_root: &Path,
    local_store_root: &Path,
    ephemeral_once_root: &Path,
    now_ms: i64,
) -> Result<ShareIntakeDecisionReceipt, &'static str> {
    let mode = delegation_mode.trim();
    if mode != "once" && mode != "saved" {
        return Err("SHARE_INTAKE_INVALID_MODE");
    }
    let clean = validate_share_payload(payload)?;
    let clean_project_id = project_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if mode == "once" {
        let mut verified_sources: Vec<Option<PathBuf>> = Vec::with_capacity(clean.items.len());
        for item in &clean.items {
            if let Some(ref staged) = item.staged_path {
                let canon = verify_path_within_staging(staging_root, Path::new(staged))?;
                let meta = fs::metadata(&canon).map_err(|_| "SHARE_INTAKE_FILE_READ_FAILED")?;
                if meta.len() > MAX_SHARE_FILE_BYTES {
                    return Err("SHARE_INTAKE_FILE_TOO_LARGE");
                }
                verified_sources.push(Some(canon));
            } else {
                verified_sources.push(None);
            }
        }

        let safe_batch = sanitize_share_filename(&clean.batch_id);
        let pending_dir = ephemeral_once_root.join(format!("{safe_batch}.pending"));
        let final_dir = ephemeral_once_root.join(&safe_batch);
        let has_files = verified_sources.iter().any(|s| s.is_some());
        if has_files {
            fs::create_dir_all(&pending_dir).map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
        }

        let mut ephemeral_paths = Vec::new();
        let mut handoff_items = Vec::with_capacity(clean.items.len());

        let copy_res: Result<(), &'static str> = (|| {
            for (item, src_opt) in clean.items.iter().zip(verified_sources.iter()) {
                let mut out_item = item.clone();
                if let Some(src_path) = src_opt {
                    let file_name = format!("{}_{}", item.item_id, item.display_name);
                    let pending_target = pending_dir.join(&file_name);
                    let final_target = final_dir.join(&file_name);
                    let (actual_bytes, _sha) = copy_bounded_with_sha256(src_path, &pending_target)?;
                    let final_str = final_target.to_string_lossy().to_string();
                    out_item.size_bytes = actual_bytes;
                    out_item.staged_path = Some(final_str.clone());
                    ephemeral_paths.push(final_str);
                } else {
                    out_item.staged_path = None;
                }
                handoff_items.push(out_item);
            }
            Ok(())
        })();

        if let Err(err) = copy_res {
            if has_files {
                let _ = fs::remove_dir_all(&pending_dir);
            }
            return Err(err);
        }

        if has_files {
            if final_dir.exists() {
                let _ = fs::remove_dir_all(&final_dir);
            }
            if fs::rename(&pending_dir, &final_dir).is_err() {
                let _ = fs::remove_dir_all(&pending_dir);
                return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE");
            }
        }

        let ephemeral = format_ephemeral_prompt(&handoff_items);
        return Ok(ShareIntakeDecisionReceipt {
            batch_id: clean.batch_id,
            delegation_mode: "once".to_string(),
            project_id: None,
            allow_cloud_llm,
            local_only: true,
            sync_eligible: false,
            persisted_locally: false,
            sent_to_cloud: false,
            saved_capture_ids: Vec::new(),
            ephemeral_prompt_text: Some(ephemeral),
            ephemeral_paths,
            items: handoff_items,
            cleaned_staged_files: 0,
        });
    }

    // `saved` mode: Step 0 — Idempotent ledger dedup by `batch_id` before touching disk.
    let existing_batches = read_local_saved_batches(local_store_root)?;
    if let Some(already) = existing_batches.iter().find(|b| b.batch_id == clean.batch_id) {
        return Ok(receipt_from_existing_batch(already));
    }

    // Step 1: Upfront validation of ALL items before touching disk.
    let mut verified_sources: Vec<Option<PathBuf>> = Vec::with_capacity(clean.items.len());
    for item in &clean.items {
        if matches!(item.kind.as_str(), "image" | "file") {
            let staged_raw = item
                .staged_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or("SHARE_INTAKE_FILE_MISSING")?;
            let canon = verify_path_within_staging(staging_root, Path::new(staged_raw))?;
            let meta = fs::metadata(&canon).map_err(|_| "SHARE_INTAKE_FILE_READ_FAILED")?;
            if meta.len() > MAX_SHARE_FILE_BYTES {
                return Err("SHARE_INTAKE_FILE_TOO_LARGE");
            }
            verified_sources.push(Some(canon));
        } else {
            if let Some(ref staged_raw) = item.staged_path {
                let _ = verify_path_within_staging(staging_root, Path::new(staged_raw))?;
            }
            verified_sources.push(None);
        }
    }

    // Step 2: Copy all files into a temporary pending directory (rollback on any failure).
    let files_root = local_store_root.join(LOCAL_SHARE_FILES_DIR);
    let safe_batch = sanitize_share_filename(&clean.batch_id);
    let pending_dir = files_root.join(format!("{safe_batch}.pending"));
    let final_dir = files_root.join(&safe_batch);
    let has_files = verified_sources.iter().any(|s| s.is_some());
    if has_files {
        fs::create_dir_all(&pending_dir).map_err(|_| "SHARE_INTAKE_STORAGE_UNAVAILABLE")?;
    }

    let mut saved_items = Vec::with_capacity(clean.items.len());
    let mut saved_ids = Vec::with_capacity(clean.items.len());
    let mut result_items = Vec::with_capacity(clean.items.len());

    let copy_res: Result<(), &'static str> = (|| {
        for (idx, (item, src_opt)) in clean.items.iter().zip(verified_sources.iter()).enumerate() {
            let save_id = format!("localshare-{}-{}", clean.batch_id, idx + 1);
            if let Some(src_path) = src_opt {
                let file_name = format!("{}_{}", item.item_id, item.display_name);
                let pending_target = pending_dir.join(&file_name);
                let final_target = final_dir.join(&file_name);
                let (actual_bytes, sha256) = copy_bounded_with_sha256(src_path, &pending_target)?;
                saved_items.push(LocalSavedShareItem {
                    save_id: save_id.clone(),
                    item_id: item.item_id.clone(),
                    kind: item.kind.clone(),
                    mime_type: item.mime_type.clone(),
                    display_name: item.display_name.clone(),
                    text_content: None,
                    local_file_path: Some(final_target.to_string_lossy().to_string()),
                    size_bytes: actual_bytes,
                    sha256,
                });
                saved_ids.push(save_id);
                let mut out_item = item.clone();
                out_item.size_bytes = actual_bytes;
                out_item.staged_path = None;
                result_items.push(out_item);
            } else {
                let text = item
                    .text_content
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&item.display_name)
                    .to_string();
                let sha256 = hex_sha256(text.as_bytes());
                let actual_bytes = text.len() as u64;
                saved_items.push(LocalSavedShareItem {
                    save_id: save_id.clone(),
                    item_id: item.item_id.clone(),
                    kind: item.kind.clone(),
                    mime_type: item.mime_type.clone(),
                    display_name: item.display_name.clone(),
                    text_content: Some(text),
                    local_file_path: None,
                    size_bytes: actual_bytes,
                    sha256,
                });
                saved_ids.push(save_id);
                let mut out_item = item.clone();
                out_item.staged_path = None;
                result_items.push(out_item);
            }
        }
        Ok(())
    })();

    if let Err(err) = copy_res {
        if has_files {
            let _ = fs::remove_dir_all(&pending_dir);
        }
        return Err(err);
    }

    // Step 3: Commit file directory and atomic JSONL ledger record; rollback dir on ledger failure.
    if has_files {
        if final_dir.exists() {
            let _ = fs::remove_dir_all(&final_dir);
        }
        if fs::rename(&pending_dir, &final_dir).is_err() {
            let _ = fs::remove_dir_all(&pending_dir);
            return Err("SHARE_INTAKE_STORAGE_UNAVAILABLE");
        }
    }

    let batch_record = LocalSavedShareBatch {
        batch_id: clean.batch_id.clone(),
        delegation_mode: "saved".to_string(),
        project_id: clean_project_id.clone(),
        allow_cloud_llm: false,
        local_only: true,
        sync_eligible: false,
        saved_at_ms: now_ms,
        source_hint: clean.source_hint,
        items: saved_items,
    };

    if let Err(err) = append_local_batch_atomically(local_store_root, &batch_record) {
        if has_files {
            let _ = fs::remove_dir_all(&final_dir);
        }
        return Err(err);
    }

    Ok(ShareIntakeDecisionReceipt {
        batch_id: clean.batch_id,
        delegation_mode: "saved".to_string(),
        project_id: clean_project_id,
        allow_cloud_llm: false,
        local_only: true,
        sync_eligible: false,
        persisted_locally: true,
        sent_to_cloud: false,
        saved_capture_ids: saved_ids,
        ephemeral_prompt_text: None,
        ephemeral_paths: Vec::new(),
        items: result_items,
        cleaned_staged_files: 0,
    })
}

/// Complete two-phase desktop/test consume helper used by commands and unit tests.
#[allow(clippy::too_many_arguments)]
fn consume_from_desktop_state(
    share_state: &ShareIntakeState,
    batch_id: Option<&str>,
    delegation_mode: &str,
    project_id: Option<String>,
    allow_cloud_llm: bool,
    staging_root: &Path,
    local_store_root: &Path,
    ephemeral_once_root: &Path,
    now_ms: i64,
) -> Result<ShareIntakeDecisionReceipt, &'static str> {
    // Phase 1: Non-destructive peek.
    let payload = share_state
        .peek_by_id(batch_id)?
        .ok_or("SHARE_INTAKE_NOT_FOUND")?;
    let expected_batch_id = payload.batch_id.clone();

    // Serialize ledger writes and commit atomically (idempotent on batch_id) before popping.
    let mut receipt = {
        let _guard = share_state
            .ledger_lock
            .lock()
            .map_err(|_| "SHARE_INTAKE_LOCK_FAILED")?;
        commit_payload_isolated(
            &payload,
            delegation_mode,
            project_id,
            allow_cloud_llm,
            staging_root,
            local_store_root,
            ephemeral_once_root,
            now_ms,
        )?
    };

    // Phase 2: Pop exact batch and clean up ALL staged temp files in share-intake-staging/.
    let _ = share_state.pop(Some(&expected_batch_id))?;
    let cleaned = cleanup_staged_files_in_root(staging_root, &payload.items).unwrap_or(0);
    receipt.cleaned_staged_files = cleaned;
    Ok(receipt)
}

/// Discards a pending batch without running text-size validation so oversized batches
/// can never permanently jam the queue.
fn discard_from_desktop_state(
    share_state: &ShareIntakeState,
    batch_id: Option<&str>,
    staging_root: &Path,
) -> Result<ShareIntakeDiscardReceipt, &'static str> {
    let removed = share_state.pop(batch_id)?;
    let Some(batch) = removed else {
        return Ok(ShareIntakeDiscardReceipt {
            batch_id: None,
            discarded: false,
            cleaned_staged_files: 0,
        });
    };
    let cleaned = cleanup_staged_files_in_root(staging_root, &batch.items)?;
    Ok(ShareIntakeDiscardReceipt {
        batch_id: Some(batch.batch_id),
        discarded: true,
        cleaned_staged_files: cleaned,
    })
}

#[tauri::command]
pub async fn app_share_intake_peek<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    share_state: State<'_, ShareIntakeState>,
) -> Result<Option<ShareIntakePayload>, String> {
    #[cfg(target_os = "android")]
    let raw = {
        let _ = &share_state;
        crate::android_share_intake::peek_pending(&app)
            .await
            .map_err(str::to_owned)?
    };
    #[cfg(not(target_os = "android"))]
    let raw = {
        let _ = &app;
        share_state.peek().map_err(str::to_owned)?
    };

    match raw {
        Some(payload) => validate_share_payload(&payload)
            .map(Some)
            .map_err(str::to_owned),
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn app_share_intake_consume<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    share_state: State<'_, ShareIntakeState>,
    batch_id: Option<String>,
    delegation_mode: String,
    project_id: Option<String>,
    allow_cloud_llm: Option<bool>,
) -> Result<ShareIntakeDecisionReceipt, String> {
    let mode = delegation_mode.trim().to_string();
    if mode != "once" && mode != "saved" {
        return Err("SHARE_INTAKE_INVALID_MODE".to_string());
    }
    let allow_cloud = allow_cloud_llm.unwrap_or(false);
    let staging_root = resolve_staging_root(&app);
    let local_store_root = resolve_local_store_root(&app).map_err(str::to_owned)?;
    let ephemeral_once_root = resolve_ephemeral_once_root(&app).map_err(str::to_owned)?;

    #[cfg(target_os = "android")]
    {
        // Phase 1: Non-destructive peek on Android plugin.
        let pending = crate::android_share_intake::peek_pending(&app)
            .await
            .map_err(str::to_owned)?;
        let payload = pending.ok_or_else(|| "SHARE_INTAKE_NOT_FOUND".to_string())?;
        if let Some(ref requested) = batch_id {
            let trimmed = requested.trim();
            if !trimmed.is_empty() && payload.batch_id != trimmed {
                return Err("SHARE_INTAKE_NOT_FOUND".to_string());
            }
        }
        let committed_batch_id = payload.batch_id.clone();
        let ledger_lock = share_state.ledger_lock.clone();
        let payload_for_commit = payload.clone();
        let staging_for_commit = staging_root.clone();
        let store_for_commit = local_store_root.clone();
        let ephemeral_for_commit = ephemeral_once_root.clone();

        // Phase 1b: Validate & commit idempotently BEFORE acknowledging Android queue.
        let mut receipt = tauri::async_runtime::spawn_blocking(move || {
            let ts = unix_ms()?;
            let _guard = ledger_lock
                .lock()
                .map_err(|_| "SHARE_INTAKE_LOCK_FAILED")?;
            commit_payload_isolated(
                &payload_for_commit,
                &mode,
                project_id,
                allow_cloud,
                &staging_for_commit,
                &store_for_commit,
                &ephemeral_for_commit,
                ts,
            )
        })
        .await
        .map_err(|_| "SHARE_INTAKE_CONSUME_FAILED".to_string())?
        .map_err(str::to_owned)?;

        // Phase 2: Acknowledge exact batch on Android and verify acknowledgement succeeded.
        let ack = crate::android_share_intake::acknowledge_pending(&app, &committed_batch_id)
            .await
            .map_err(str::to_owned)?;
        if !ack.acknowledged || ack.batch_id.as_deref() != Some(committed_batch_id.as_str()) {
            return Err("SHARE_INTAKE_ACK_FAILED".to_string());
        }
        let rust_cleaned = cleanup_staged_files_in_root(&staging_root, &payload.items).unwrap_or(0);
        receipt.cleaned_staged_files = ack.cleaned_staged_files.saturating_add(rust_cleaned);
        Ok(receipt)
    }
    #[cfg(not(target_os = "android"))]
    {
        let pending_arc = share_state.pending.clone();
        let ledger_arc = share_state.ledger_lock.clone();
        let state_handle = ShareIntakeState {
            pending: pending_arc,
            ledger_lock: ledger_arc,
        };
        tauri::async_runtime::spawn_blocking(move || {
            let ts = unix_ms()?;
            consume_from_desktop_state(
                &state_handle,
                batch_id.as_deref(),
                &mode,
                project_id,
                allow_cloud,
                &staging_root,
                &local_store_root,
                &ephemeral_once_root,
                ts,
            )
        })
        .await
        .map_err(|_| "SHARE_INTAKE_CONSUME_FAILED".to_string())?
        .map_err(str::to_owned)
    }
}

#[tauri::command]
pub async fn app_share_intake_discard<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    share_state: State<'_, ShareIntakeState>,
    batch_id: Option<String>,
) -> Result<ShareIntakeDiscardReceipt, String> {
    #[cfg(target_os = "android")]
    {
        let _ = &share_state;
        let res = crate::android_share_intake::discard_pending(&app, batch_id.as_deref())
            .await
            .map_err(str::to_owned)?;
        return Ok(ShareIntakeDiscardReceipt {
            batch_id: res.batch_id,
            discarded: res.discarded,
            cleaned_staged_files: res.cleaned_staged_files,
        });
    }
    #[cfg(not(target_os = "android"))]
    {
        let staging_root = resolve_staging_root(&app);
        discard_from_desktop_state(&share_state, batch_id.as_deref(), &staging_root)
            .map_err(str::to_owned)
    }
}

#[tauri::command]
pub async fn app_share_intake_clear_ephemeral<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    batch_id: Option<String>,
) -> Result<usize, String> {
    let ephemeral_root = resolve_ephemeral_once_root(&app).map_err(str::to_owned)?;
    tauri::async_runtime::spawn_blocking(move || {
        clear_ephemeral_once_in_root(&ephemeral_root, batch_id.as_deref())
    })
    .await
    .map_err(|_| "SHARE_INTAKE_CLEANUP_FAILED".to_string())?
    .map_err(str::to_owned)
}

#[tauri::command]
pub async fn app_share_intake_list_saved<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Vec<LocalSavedShareBatch>, String> {
    let store_root = resolve_local_store_root(&app).map_err(str::to_owned)?;
    tauri::async_runtime::spawn_blocking(move || read_local_saved_batches(&store_root))
        .await
        .map_err(|_| "SHARE_INTAKE_READ_FAILED".to_string())?
        .map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bob_kernel::app::LocalApp;

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_text_item(id: &str, text: &str) -> ShareIntakeItem {
        ShareIntakeItem {
            item_id: id.to_string(),
            kind: "text".to_string(),
            mime_type: "text/plain".to_string(),
            display_name: "note.txt".to_string(),
            text_content: Some(text.to_string()),
            staged_path: None,
            size_bytes: text.len() as u64,
        }
    }

    #[test]
    fn sanitize_filename_strips_traversal_separators_and_nul() {
        assert_eq!(sanitize_share_filename("../../etc/passwd"), "passwd");
        assert_eq!(
            sanitize_share_filename("..\\..\\secret\\facade\0ref.jpg"),
            "facade_ref.jpg"
        );
        assert_eq!(sanitize_share_filename("..."), "shared_item");
        assert_eq!(sanitize_share_filename("   "), "shared_item");
        assert_eq!(sanitize_share_filename("a:b*c?d|e.pdf"), "a_b_c_d_e.pdf");
        let long_name = format!("{}.jpg", "a".repeat(200));
        let sanitized = sanitize_share_filename(&long_name);
        assert!(sanitized.len() <= 120);
        assert!(sanitized.ends_with(".jpg"));
    }

    #[test]
    fn validate_payload_enforces_item_count_and_size_bounds() {
        let too_many = ShareIntakePayload {
            batch_id: "share-many".to_string(),
            received_at_ms: 1735440000000,
            source_hint: "android_share_sheet".to_string(),
            items: (0..=MAX_SHARE_ITEMS)
                .map(|i| sample_text_item(&format!("item-{i}"), "hi"))
                .collect(),
        };
        assert_eq!(
            validate_share_payload(&too_many).unwrap_err(),
            "SHARE_INTAKE_TOO_MANY_ITEMS"
        );

        let too_large = ShareIntakePayload {
            batch_id: "share-big".to_string(),
            received_at_ms: 1735440000000,
            source_hint: "android_share_sheet".to_string(),
            items: vec![ShareIntakeItem {
                item_id: "item-1".to_string(),
                kind: "file".to_string(),
                mime_type: "application/pdf".to_string(),
                display_name: "huge.pdf".to_string(),
                text_content: None,
                staged_path: None,
                size_bytes: MAX_SHARE_FILE_BYTES + 1,
            }],
        };
        assert_eq!(
            validate_share_payload(&too_large).unwrap_err(),
            "SHARE_INTAKE_FILE_TOO_LARGE"
        );

        let bad_kind = ShareIntakePayload {
            batch_id: "share-kind".to_string(),
            received_at_ms: 1735440000000,
            source_hint: "android_share_sheet".to_string(),
            items: vec![ShareIntakeItem {
                item_id: "item-1".to_string(),
                kind: "executable".to_string(),
                mime_type: "application/octet-stream".to_string(),
                display_name: "run.bin".to_string(),
                text_content: None,
                staged_path: None,
                size_bytes: 12,
            }],
        };
        assert_eq!(
            validate_share_payload(&bad_kind).unwrap_err(),
            "SHARE_INTAKE_INVALID_KIND"
        );
    }

    #[test]
    fn cleanup_enforces_staging_containment_and_never_deletes_outside_host_files() {
        let root = temp_dir("bob-share-cleanup");
        let staging = root.join(SHARE_STAGING_DIR_NAME);
        let batch_dir = staging.join("share-1");
        fs::create_dir_all(&batch_dir).unwrap();

        let inside_file = batch_dir.join("item-1_ref.jpg");
        fs::write(&inside_file, b"inside").unwrap();

        let outside_file = root.join("victim.txt");
        fs::write(&outside_file, b"do-not-delete").unwrap();

        let escape_items = vec![ShareIntakeItem {
            item_id: "item-escape".to_string(),
            kind: "file".to_string(),
            mime_type: "text/plain".to_string(),
            display_name: "victim.txt".to_string(),
            text_content: None,
            staged_path: Some(outside_file.to_string_lossy().to_string()),
            size_bytes: 13,
        }];
        assert_eq!(
            cleanup_staged_files_in_root(&staging, &escape_items).unwrap_err(),
            "SHARE_INTAKE_PATH_ESCAPE"
        );
        assert!(outside_file.is_file());

        let traversal_items = vec![ShareIntakeItem {
            item_id: "item-trav".to_string(),
            kind: "file".to_string(),
            mime_type: "text/plain".to_string(),
            display_name: "victim.txt".to_string(),
            text_content: None,
            staged_path: Some(
                staging
                    .join("..")
                    .join("victim.txt")
                    .to_string_lossy()
                    .to_string(),
            ),
            size_bytes: 13,
        }];
        assert_eq!(
            cleanup_staged_files_in_root(&staging, &traversal_items).unwrap_err(),
            "SHARE_INTAKE_PATH_ESCAPE"
        );
        assert!(outside_file.is_file());

        let valid_items = vec![ShareIntakeItem {
            item_id: "item-1".to_string(),
            kind: "image".to_string(),
            mime_type: "image/jpeg".to_string(),
            display_name: "ref.jpg".to_string(),
            text_content: None,
            staged_path: Some(inside_file.to_string_lossy().to_string()),
            size_bytes: 6,
        }];
        let deleted = cleanup_staged_files_in_root(&staging, &valid_items).unwrap();
        assert_eq!(deleted, 1);
        assert!(!inside_file.exists());
        assert!(!batch_dir.exists());
        assert!(outside_file.is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saved_share_persists_isolated_local_only_never_writes_synced_kernel_tables_and_cleans_staging() {
        let root = temp_dir("bob-share-p0-isolated");
        let staging = root.join(SHARE_STAGING_DIR_NAME);
        let local_store = root.join(LOCAL_SHARE_STORE_DIR_NAME);
        let ephemeral_once = root.join(EPHEMERAL_SHARE_ONCE_DIR_NAME);
        let batch_dir = staging.join("share-saved-1");
        fs::create_dir_all(&batch_dir).unwrap();

        let staged_pdf = batch_dir.join("item-2_contract.pdf");
        fs::write(&staged_pdf, b"%PDF-1.7 local contract bytes").unwrap();

        let mut local_app = LocalApp::open(&root.join("kernel.sqlite")).unwrap();
        local_app.create_project("proj-mall", "IndoorMap", 1000).unwrap();

        let state = ShareIntakeState::default();
        state
            .enqueue(ShareIntakePayload {
                batch_id: "share-saved-1".to_string(),
                received_at_ms: 1735440000000,
                source_hint: "android_share_sheet".to_string(),
                items: vec![
                    sample_text_item("item-1", "Check L409 facade lighting"),
                    ShareIntakeItem {
                        item_id: "item-2".to_string(),
                        kind: "file".to_string(),
                        mime_type: "application/pdf".to_string(),
                        display_name: "contract.pdf".to_string(),
                        text_content: None,
                        staged_path: Some(staged_pdf.to_string_lossy().to_string()),
                        size_bytes: 29,
                    },
                ],
            })
            .unwrap();

        let receipt = consume_from_desktop_state(
            &state,
            Some("share-saved-1"),
            "saved",
            Some("proj-mall".to_string()),
            false,
            &staging,
            &local_store,
            &ephemeral_once,
            1735440005000,
        )
        .unwrap();

        assert_eq!(receipt.delegation_mode, "saved");
        assert!(receipt.persisted_locally);
        assert!(receipt.local_only);
        assert!(!receipt.sync_eligible);
        assert!(!receipt.sent_to_cloud);
        assert!(!receipt.allow_cloud_llm);
        assert_eq!(receipt.project_id.as_deref(), Some("proj-mall"));
        assert_eq!(receipt.saved_capture_ids.len(), 2);
        assert_eq!(receipt.cleaned_staged_files, 1);

        assert!(!staged_pdf.exists());
        assert!(!batch_dir.exists());
        assert!(local_app.list_captures().unwrap().is_empty());
        assert!(local_app.list_notes(None).unwrap().is_empty());
        assert!(local_app.pending_personal_op_syncs().unwrap().is_empty());

        let batches = read_local_saved_batches(&local_store).unwrap();
        assert_eq!(batches.len(), 1);
        let saved = &batches[0];
        assert_eq!(saved.batch_id, "share-saved-1");
        assert!(saved.local_only);
        assert!(!saved.sync_eligible);
        assert!(!saved.allow_cloud_llm);
        assert_eq!(saved.items[0].sha256, hex_sha256(b"Check L409 facade lighting"));
        assert_eq!(saved.items[1].sha256, hex_sha256(b"%PDF-1.7 local contract bytes"));
        let copied_path = PathBuf::from(saved.items[1].local_file_path.as_ref().unwrap());
        assert!(copied_path.is_file());
        assert!(state.peek().unwrap().is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_multi_item_save_rolls_back_atomically_and_preserves_pending_queue_for_retry() {
        let root = temp_dir("bob-share-p1-atomic");
        let staging = root.join(SHARE_STAGING_DIR_NAME);
        let local_store = root.join(LOCAL_SHARE_STORE_DIR_NAME);
        let ephemeral_once = root.join(EPHEMERAL_SHARE_ONCE_DIR_NAME);
        let batch_dir = staging.join("share-fail-1");
        fs::create_dir_all(&batch_dir).unwrap();

        let good_file = batch_dir.join("item-1_good.jpg");
        fs::write(&good_file, b"good-jpeg-bytes").unwrap();
        let missing_file = batch_dir.join("item-2_missing.pdf");

        let state = ShareIntakeState::default();
        state
            .enqueue(ShareIntakePayload {
                batch_id: "share-fail-1".to_string(),
                received_at_ms: 1735440010000,
                source_hint: "android_share_sheet".to_string(),
                items: vec![
                    ShareIntakeItem {
                        item_id: "item-1".to_string(),
                        kind: "image".to_string(),
                        mime_type: "image/jpeg".to_string(),
                        display_name: "good.jpg".to_string(),
                        text_content: None,
                        staged_path: Some(good_file.to_string_lossy().to_string()),
                        size_bytes: 15,
                    },
                    ShareIntakeItem {
                        item_id: "item-2".to_string(),
                        kind: "file".to_string(),
                        mime_type: "application/pdf".to_string(),
                        display_name: "missing.pdf".to_string(),
                        text_content: None,
                        staged_path: Some(missing_file.to_string_lossy().to_string()),
                        size_bytes: 100,
                    },
                ],
            })
            .unwrap();

        let err = consume_from_desktop_state(
            &state,
            Some("share-fail-1"),
            "saved",
            None,
            false,
            &staging,
            &local_store,
            &ephemeral_once,
            1735440011000,
        )
        .unwrap_err();
        assert_eq!(err, "SHARE_INTAKE_FILE_MISSING");

        assert!(state.peek().unwrap().is_some());
        assert!(read_local_saved_batches(&local_store).unwrap().is_empty());
        assert!(!local_store.join(LOCAL_SHARE_FILES_DIR).join("share-fail-1").exists());
        assert!(good_file.is_file());

        fs::write(&missing_file, b"%PDF-1.4 recovered").unwrap();
        let receipt = consume_from_desktop_state(
            &state,
            Some("share-fail-1"),
            "saved",
            None,
            false,
            &staging,
            &local_store,
            &ephemeral_once,
            1735440012000,
        )
        .unwrap();
        assert!(receipt.persisted_locally);
        assert_eq!(receipt.cleaned_staged_files, 2);
        assert!(state.peek().unwrap().is_none());
        assert_eq!(read_local_saved_batches(&local_store).unwrap().len(), 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn retrying_already_committed_batch_is_idempotent_without_duplicating_ledger_or_overwriting_files() {
        let root = temp_dir("bob-share-p1-idempotent");
        let staging = root.join(SHARE_STAGING_DIR_NAME);
        let local_store = root.join(LOCAL_SHARE_STORE_DIR_NAME);
        let ephemeral_once = root.join(EPHEMERAL_SHARE_ONCE_DIR_NAME);
        let batch_dir = staging.join("share-idem-1");
        fs::create_dir_all(&batch_dir).unwrap();

        let staged_img = batch_dir.join("item-1_ref.jpg");
        fs::write(&staged_img, b"ORIGINAL-IMAGE-BYTES").unwrap();

        let payload = ShareIntakePayload {
            batch_id: "share-idem-1".to_string(),
            received_at_ms: 1735440020000,
            source_hint: "android_share_sheet".to_string(),
            items: vec![ShareIntakeItem {
                item_id: "item-1".to_string(),
                kind: "image".to_string(),
                mime_type: "image/jpeg".to_string(),
                display_name: "ref.jpg".to_string(),
                text_content: None,
                staged_path: Some(staged_img.to_string_lossy().to_string()),
                size_bytes: 20,
            }],
        };

        // First commit succeeds (simulating Phase 1 succeeding before an Ack failure).
        let first = commit_payload_isolated(
            &payload,
            "saved",
            Some("proj-mall".to_string()),
            false,
            &staging,
            &local_store,
            &ephemeral_once,
            1735440021000,
        )
        .unwrap();
        assert_eq!(first.saved_capture_ids.len(), 1);

        // Even if the staged file was later removed or mutated before retry, retrying
        // the same batch_id returns the committed receipt idempotently without duplicating
        // batches.jsonl or overwriting the committed file!
        fs::write(&staged_img, b"MUTATED-BYTES").unwrap();
        let retry = commit_payload_isolated(
            &payload,
            "saved",
            Some("proj-other".to_string()),
            false,
            &staging,
            &local_store,
            &ephemeral_once,
            1735440022000,
        )
        .unwrap();

        assert_eq!(retry.batch_id, first.batch_id);
        assert_eq!(retry.saved_capture_ids, first.saved_capture_ids);
        assert_eq!(retry.project_id.as_deref(), Some("proj-mall"));

        let batches = read_local_saved_batches(&local_store).unwrap();
        assert_eq!(batches.len(), 1, "retrying committed batch must never duplicate batches.jsonl");
        let saved_file = PathBuf::from(batches[0].items[0].local_file_path.as_ref().unwrap());
        assert_eq!(
            fs::read(&saved_file).unwrap(),
            b"ORIGINAL-IMAGE-BYTES",
            "retrying committed batch must preserve previously committed file bytes"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn consume_once_preserves_ephemeral_file_until_cleared_or_startup_swept_and_cleans_staging() {
        let root = temp_dir("bob-share-once-ephemeral");
        let staging = root.join(SHARE_STAGING_DIR_NAME);
        let local_store = root.join(LOCAL_SHARE_STORE_DIR_NAME);
        let ephemeral_once = root.join(EPHEMERAL_SHARE_ONCE_DIR_NAME);
        let batch_dir = staging.join("share-once-1");
        fs::create_dir_all(&batch_dir).unwrap();
        let temp_pdf = batch_dir.join("item-2_spec.pdf");
        fs::write(&temp_pdf, b"%PDF-1.4 one-time bytes").unwrap();

        let state = ShareIntakeState::default();
        state
            .enqueue(ShareIntakePayload {
                batch_id: "share-once-1".to_string(),
                received_at_ms: 1735440000000,
                source_hint: "android_share_sheet".to_string(),
                items: vec![
                    ShareIntakeItem {
                        item_id: "item-1".to_string(),
                        kind: "url".to_string(),
                        mime_type: "text/plain".to_string(),
                        display_name: "https://example.com/ref".to_string(),
                        text_content: Some("https://example.com/ref".to_string()),
                        staged_path: None,
                        size_bytes: 23,
                    },
                    ShareIntakeItem {
                        item_id: "item-2".to_string(),
                        kind: "file".to_string(),
                        mime_type: "application/pdf".to_string(),
                        display_name: "spec.pdf".to_string(),
                        text_content: None,
                        staged_path: Some(temp_pdf.to_string_lossy().to_string()),
                        size_bytes: 23,
                    },
                ],
            })
            .unwrap();

        let receipt = consume_from_desktop_state(
            &state,
            Some("share-once-1"),
            "once",
            Some("proj-mall".to_string()),
            false,
            &staging,
            &local_store,
            &ephemeral_once,
            1735440001000,
        )
        .unwrap();

        assert_eq!(receipt.delegation_mode, "once");
        assert!(!receipt.persisted_locally);
        assert!(!receipt.sent_to_cloud);
        assert!(!receipt.sync_eligible);
        assert_eq!(receipt.cleaned_staged_files, 1);
        assert!(!temp_pdf.exists(), "original share-intake-staging copy must be cleaned");
        assert!(read_local_saved_batches(&local_store).unwrap().is_empty());

        // P1-A: Ephemeral file bytes remain available in ephemeral-share-once/ for this turn!
        assert_eq!(receipt.ephemeral_paths.len(), 1);
        let eph_path = PathBuf::from(&receipt.ephemeral_paths[0]);
        assert!(eph_path.is_file());
        assert!(eph_path.starts_with(&ephemeral_once));
        assert_eq!(fs::read(&eph_path).unwrap(), b"%PDF-1.4 one-time bytes");

        // Explicit clear_ephemeral removes it cleanly.
        let cleared = clear_ephemeral_once_in_root(&ephemeral_once, Some("share-once-1")).unwrap();
        assert_eq!(cleared, 1);
        assert!(!eph_path.exists());

        // Startup sweep wipes any leftover ephemeral files across restarts.
        let leftover_dir = ephemeral_once.join("share-crash-leftover");
        fs::create_dir_all(&leftover_dir).unwrap();
        fs::write(leftover_dir.join("item-1_img.jpg"), b"stale").unwrap();
        let swept = sweep_ephemeral_once_dir(&root);
        assert_eq!(swept, 1);
        assert!(!leftover_dir.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discard_removes_oversized_text_batch_without_jamming_queue() {
        let root = temp_dir("bob-share-p1b-discard");
        let staging = root.join(SHARE_STAGING_DIR_NAME);
        let state = ShareIntakeState::default();

        // Push an oversized UTF-8 batch (> 64 KiB) directly into the queue followed by a valid batch.
        let huge_text = "中".repeat(MAX_SHARE_TEXT_BYTES); // 192 KiB > 64 KiB cap
        state.enqueue_unchecked(ShareIntakePayload {
            batch_id: "share-oversized".to_string(),
            received_at_ms: 1735440030000,
            source_hint: "android_share_sheet".to_string(),
            items: vec![sample_text_item("item-1", &huge_text)],
        });
        state
            .enqueue(ShareIntakePayload {
                batch_id: "share-valid-next".to_string(),
                received_at_ms: 1735440031000,
                source_hint: "android_share_sheet".to_string(),
                items: vec![sample_text_item("item-1", "normal note")],
            })
            .unwrap();

        // Validation rejects the oversized batch, proving it would block peek/consume.
        assert_eq!(
            validate_share_payload(&state.peek().unwrap().unwrap()).unwrap_err(),
            "SHARE_INTAKE_TEXT_TOO_LARGE"
        );

        // Discarding by batch_id (or head) succeeds WITHOUT failing on text-size validation!
        let discarded = discard_from_desktop_state(&state, Some("share-oversized"), &staging).unwrap();
        assert!(discarded.discarded);
        assert_eq!(discarded.batch_id.as_deref(), Some("share-oversized"));

        // Queue is now unjammed and next valid batch is immediately peekable.
        let next = validate_share_payload(&state.peek().unwrap().unwrap()).unwrap();
        assert_eq!(next.batch_id, "share-valid-next");

        let _ = fs::remove_dir_all(&root);
    }
}
