//! Pure-Rust streaming session log compaction (Base64 -> deduplicated WebP/JPEG external media)
//! and structured cold-session archive digests for both UI overview cards and Main Agent routing.
//!
//! Design invariants:
//! - Never auto-deletes or auto-compacts dormant sessions without explicit user confirmation.
//! - Streams `.jsonl` line-by-line so multi-hundred-MB logs never spike RAM.
//! - Deterministic metadata (`node_id`, `node_name`, `project_id`, `project_name`, `workspace`,
//!   `session_id`, `session_title`, `started_at`, `ended_at`, `time_span_label`, `artifacts`,
//!   `key_images`) is 100% pure code with zero LLM guesswork.
//! - Optional lightweight fast-model semantic digest prefers `deepseek-flash` / `gemini-helium` /
//!   `gpt-6.1-terra` (explicitly avoiding `glm-5.3-flash` due to long-context reasoning loop) and
//!   falls back cleanly to a deterministic Markdown overview offline or without keys.

use crate::{now_millis, provider_slot, FileVaultSecretStore, SecretStore};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

pub const ARCHIVE_SCHEMA_VERSION: u32 = 1;
pub const MEDIA_URI_PREFIX: &str = "bob-session-media://";
const DEFAULT_SCAN_MIN_BYTES: u64 = 20 * 1024 * 1024;
const DEFAULT_BLOAT_WARN_BYTES: u64 = 100 * 1024 * 1024;
const MAX_DISTILLED_CHARS: usize = 65_000;
const MAX_ARTIFACTS: usize = 48;
const MAX_KEY_IMAGES: usize = 16;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveArtifact {
    pub path: String,
    pub name: String,
    pub ext: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveKeyImage {
    pub file: String,
    pub media_uri: String,
    pub role: String,
    pub turn: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionArchiveDigest {
    pub schema_version: u32,
    pub archive_id: String,
    pub session_id: String,
    pub node_id: String,
    pub node_name: String,
    pub harness: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub workspace: Option<String>,
    pub session_title: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub time_span_label: String,
    pub archived_at_ms: i64,
    pub turn_count: usize,
    pub original_size_bytes: u64,
    pub compacted_size_bytes: u64,
    pub media_total_bytes: u64,
    pub bytes_saved: u64,
    pub images_extracted: usize,
    pub unique_media_count: usize,
    pub digest_model: Option<String>,
    pub digest_source: String,
    pub summary_markdown: String,
    pub handoff_prompt: String,
    pub artifacts: Vec<ArchiveArtifact>,
    pub key_images: Vec<ArchiveKeyImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_jsonl_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionArchiveIndexEntry {
    pub archive_id: String,
    pub session_id: String,
    pub node_id: String,
    pub node_name: String,
    pub harness: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub workspace: Option<String>,
    pub session_title: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub time_span_label: String,
    pub archived_at_ms: i64,
    pub turn_count: usize,
    pub original_size_bytes: u64,
    pub compacted_size_bytes: u64,
    pub bytes_saved: u64,
    pub images_extracted: usize,
    pub artifact_count: usize,
    pub key_image_count: usize,
    pub digest_source: String,
    pub digest_model: Option<String>,
    pub summary_preview: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StorageCandidate {
    pub session_id: String,
    pub raw_session_id: String,
    pub harness: String,
    pub file_path: String,
    pub size_bytes: u64,
    pub updated_at_ms: i64,
    pub workspace: Option<String>,
    pub title: String,
    pub already_archived: bool,
    pub estimated_reclaimable_bytes: u64,
    pub above_warning_threshold: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeStorageScanReport {
    pub node_id: String,
    pub node_name: String,
    pub scanned_at_ms: i64,
    pub disk_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_avail_bytes: u64,
    pub disk_used_pct: f64,
    pub total_session_bytes: u64,
    pub total_reclaimable_bytes: u64,
    pub candidate_count: usize,
    pub warning_active: bool,
    pub candidates: Vec<StorageCandidate>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactRequest {
    pub session_id: String,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub node_name: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub session_title: Option<String>,
    #[serde(default = "default_true")]
    pub generate_digest: bool,
    #[serde(default)]
    pub preferred_model: Option<String>,
}

fn default_true() -> bool {
    true
}

fn archives_root(data_dir: &Path) -> PathBuf {
    data_dir.join("session_archives")
}

fn media_dir(data_dir: &Path) -> PathBuf {
    archives_root(data_dir).join("media")
}

fn digests_dir(data_dir: &Path) -> PathBuf {
    archives_root(data_dir).join("digests")
}

fn index_path(data_dir: &Path) -> PathBuf {
    archives_root(data_dir).join("index.json")
}

fn sanitize_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(96));
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 96 {
            break;
        }
    }
    if out.is_empty() {
        "session".to_owned()
    } else {
        out
    }
}

pub fn make_archive_id(node_id: &str, session_id: &str) -> String {
    format!("{}__{}", sanitize_id(node_id), sanitize_id(session_id))
}

/// Validates a content-addressed media filename (`<16-hex>.(webp|jpg|png|gif)`) to prevent path traversal.
pub fn is_valid_media_filename(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else {
        return false;
    };
    if stem.len() != 16 || !stem.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        return false;
    }
    matches!(ext, "webp" | "jpg" | "png" | "gif")
}

pub fn read_media_file(data_dir: &Path, filename: &str) -> Result<(Vec<u8>, &'static str), &'static str> {
    if !is_valid_media_filename(filename) {
        return Err("SESSION_ARCHIVE_MEDIA_INVALID");
    }
    let path = media_dir(data_dir).join(filename);
    let bytes = fs::read(&path).map_err(|_| "SESSION_ARCHIVE_MEDIA_NOT_FOUND")?;
    let mime = match Path::new(filename).extension().and_then(|e| e.to_str()) {
        Some("webp") => "image/webp",
        Some("jpg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        _ => "application/octet-stream",
    };
    Ok((bytes, mime))
}

fn load_index_entries(data_dir: &Path) -> Vec<SessionArchiveIndexEntry> {
    let Ok(bytes) = fs::read(index_path(data_dir)) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_index_entries(data_dir: &Path, entries: &[SessionArchiveIndexEntry]) -> Result<(), &'static str> {
    let root = archives_root(data_dir);
    fs::create_dir_all(&root).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    let tmp = root.join("index.json.tmp");
    let raw = serde_json::to_vec_pretty(entries).map_err(|_| "SESSION_ARCHIVE_SERIALIZE_FAILED")?;
    fs::write(&tmp, raw).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    fs::rename(&tmp, index_path(data_dir)).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    Ok(())
}

pub fn save_digest(data_dir: &Path, digest: &SessionArchiveDigest) -> Result<(), &'static str> {
    let ddir = digests_dir(data_dir);
    fs::create_dir_all(&ddir).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    let safe = sanitize_id(&digest.archive_id);
    let target = ddir.join(format!("{safe}.json"));
    let tmp = ddir.join(format!("{safe}.json.tmp"));
    let raw = serde_json::to_vec_pretty(digest).map_err(|_| "SESSION_ARCHIVE_SERIALIZE_FAILED")?;
    fs::write(&tmp, raw).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    fs::rename(&tmp, &target).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;

    let preview: String = digest
        .summary_markdown
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(260)
        .collect();

    let entry = SessionArchiveIndexEntry {
        archive_id: digest.archive_id.clone(),
        session_id: digest.session_id.clone(),
        node_id: digest.node_id.clone(),
        node_name: digest.node_name.clone(),
        harness: digest.harness.clone(),
        project_id: digest.project_id.clone(),
        project_name: digest.project_name.clone(),
        workspace: digest.workspace.clone(),
        session_title: digest.session_title.clone(),
        started_at: digest.started_at.clone(),
        ended_at: digest.ended_at.clone(),
        time_span_label: digest.time_span_label.clone(),
        archived_at_ms: digest.archived_at_ms,
        turn_count: digest.turn_count,
        original_size_bytes: digest.original_size_bytes,
        compacted_size_bytes: digest.compacted_size_bytes,
        bytes_saved: digest.bytes_saved,
        images_extracted: digest.images_extracted,
        artifact_count: digest.artifacts.len(),
        key_image_count: digest.key_images.len(),
        digest_source: digest.digest_source.clone(),
        digest_model: digest.digest_model.clone(),
        summary_preview: preview,
    };

    let mut entries = load_index_entries(data_dir);
    entries.retain(|e| e.archive_id != entry.archive_id && e.session_id != entry.session_id);
    entries.push(entry);
    entries.sort_by(|a, b| b.archived_at_ms.cmp(&a.archived_at_ms));
    save_index_entries(data_dir, &entries)
}

pub fn list_archives(
    data_dir: &Path,
    project_filter: Option<&str>,
    node_filter: Option<&str>,
    query: Option<&str>,
) -> Vec<SessionArchiveIndexEntry> {
    let p_needle = project_filter.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let n_needle = node_filter.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let q_needle = query.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());

    load_index_entries(data_dir)
        .into_iter()
        .filter(|e| {
            if let Some(ref pf) = p_needle {
                let hit = e.project_id.as_deref().unwrap_or("").to_lowercase().contains(pf)
                    || e.project_name.as_deref().unwrap_or("").to_lowercase().contains(pf)
                    || e.workspace.as_deref().unwrap_or("").to_lowercase().contains(pf);
                if !hit {
                    return false;
                }
            }
            if let Some(ref nf) = n_needle {
                let hit = e.node_id.to_lowercase().contains(nf)
                    || e.node_name.to_lowercase().contains(nf);
                if !hit {
                    return false;
                }
            }
            if let Some(ref qf) = q_needle {
                let blob = format!(
                    "{} {} {} {} {} {}",
                    e.node_name,
                    e.project_name.as_deref().unwrap_or(""),
                    e.workspace.as_deref().unwrap_or(""),
                    e.session_title,
                    e.time_span_label,
                    e.summary_preview
                )
                .to_lowercase();
                if !blob.contains(qf) {
                    return false;
                }
            }
            true
        })
        .collect()
}

pub fn get_archive(data_dir: &Path, id_or_session: &str) -> Result<SessionArchiveDigest, &'static str> {
    let needle = id_or_session.trim();
    if needle.is_empty() {
        return Err("SESSION_ARCHIVE_ID_REQUIRED");
    }
    let direct = digests_dir(data_dir).join(format!("{}.json", sanitize_id(needle)));
    if direct.is_file() {
        let bytes = fs::read(&direct).map_err(|_| "SESSION_ARCHIVE_READ_FAILED")?;
        return serde_json::from_slice(&bytes).map_err(|_| "SESSION_ARCHIVE_INVALID");
    }
    // Look up by session_id or suffix match (e.g. raw UUID vs "codex:<uuid>").
    let raw_suffix = needle.split_once(':').map(|(_, r)| r).unwrap_or(needle);
    for entry in load_index_entries(data_dir) {
        let entry_raw = entry
            .session_id
            .split_once(':')
            .map(|(_, r)| r)
            .unwrap_or(entry.session_id.as_str());
        if entry.archive_id == needle || entry.session_id == needle || entry_raw == raw_suffix {
            let p = digests_dir(data_dir).join(format!("{}.json", sanitize_id(&entry.archive_id)));
            if p.is_file() {
                let bytes = fs::read(&p).map_err(|_| "SESSION_ARCHIVE_READ_FAILED")?;
                return serde_json::from_slice(&bytes).map_err(|_| "SESSION_ARCHIVE_INVALID");
            }
        }
    }
    Err("SESSION_ARCHIVE_NOT_FOUND")
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("BOB_LOCAL_HOME")
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn walk_jsonl_files(root: &Path, max_depth: usize, out: &mut Vec<PathBuf>) {
    if max_depth == 0 || !root.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            walk_jsonl_files(&p, max_depth - 1, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
}

fn probe_jsonl_head(path: &Path) -> (Option<String>, Option<String>, Option<String>) {
    // Returns (session_id_hint, workspace, first_user_title) by reading only the first ~64 KB.
    let Ok(file) = File::open(path) else {
        return (None, None, None);
    };
    let mut reader = BufReader::with_capacity(16 * 1024, file);
    let mut sid = None;
    let mut ws = None;
    let mut title = None;
    let mut bytes_read = 0usize;
    let mut line = String::new();
    while bytes_read < 96 * 1024 {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else {
            break;
        };
        if n == 0 {
            break;
        }
        bytes_read += n;
        if line.len() > 256 * 1024 {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if sid.is_none() {
            sid = val["payload"]["id"]
                .as_str()
                .or_else(|| val["sessionId"].as_str())
                .or_else(|| val["id"].as_str())
                .map(str::to_owned);
        }
        if ws.is_none() {
            ws = val["payload"]["cwd"]
                .as_str()
                .or_else(|| val["cwd"].as_str())
                .or_else(|| val["workspace"].as_str())
                .map(str::to_owned);
        }
        if title.is_none() {
            let role = val["payload"]["role"]
                .as_str()
                .or_else(|| val["message"]["role"].as_str())
                .or_else(|| val["type"].as_str());
            if role == Some("user") {
                let parts = val["payload"]["content"]
                    .as_array()
                    .or_else(|| val["message"]["content"].as_array());
                if let Some(arr) = parts {
                    for item in arr {
                        if let Some(txt) = item["text"].as_str() {
                            let clean = txt.trim();
                            if !clean.is_empty()
                                && !clean.starts_with("# AGENTS.md")
                                && !clean.starts_with("<environment_context>")
                                && !clean.starts_with("<permissions")
                            {
                                title = Some(clean.lines().next().unwrap_or(clean).chars().take(72).collect());
                                break;
                            }
                        }
                    }
                } else if let Some(s) = val["message"]["content"].as_str() {
                    let clean = s.trim();
                    if !clean.is_empty() {
                        title = Some(clean.lines().next().unwrap_or(clean).chars().take(72).collect());
                    }
                }
            }
        }
        if sid.is_some() && ws.is_some() && title.is_some() {
            break;
        }
    }
    (sid, ws, title)
}

fn infer_disk_stats(path: &Path) -> (u64, u64, u64, f64) {
    #[cfg(unix)]
    {
        if let Ok(out) = Command::new("df").arg("-B1").arg(path).output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                if let Some(line) = txt.lines().nth(1) {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if cols.len() >= 4 {
                        let total = cols[1].parse::<u64>().unwrap_or(0);
                        let used = cols[2].parse::<u64>().unwrap_or(0);
                        let avail = cols[3].parse::<u64>().unwrap_or(0);
                        let pct = if total > 0 {
                            ((used as f64 / total as f64) * 1000.0).round() / 10.0
                        } else {
                            0.0
                        };
                        return (total, used, avail, pct);
                    }
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let drive = path
            .to_string_lossy()
            .chars()
            .take(2)
            .collect::<String>();
        let drive_letter = drive.trim_end_matches(':');
        if drive_letter.len() == 1 && drive_letter.chars().all(|c| c.is_ascii_alphabetic()) {
            let ps = format!(
                "$d = Get-PSDrive -Name '{}' -ErrorAction SilentlyContinue; if ($d) {{ Write-Output \"$($d.Used + $d.Free) $($d.Used) $($d.Free)\" }}",
                drive_letter
            );
            if let Ok(out) = Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
                .output()
            {
                if out.status.success() {
                    let txt = String::from_utf8_lossy(&out.stdout);
                    let cols: Vec<&str> = txt.split_whitespace().collect();
                    if cols.len() >= 3 {
                        let total = cols[0].parse::<u64>().unwrap_or(0);
                        let used = cols[1].parse::<u64>().unwrap_or(0);
                        let avail = cols[2].parse::<u64>().unwrap_or(0);
                        let pct = if total > 0 {
                            ((used as f64 / total as f64) * 1000.0).round() / 10.0
                        } else {
                            0.0
                        };
                        return (total, used, avail, pct);
                    }
                }
            }
        }
    }
    (0, 0, 0, 0.0)
}

/// Read-only scan of local CLI session logs (`~/.codex`, `~/.claude`, `~/.pi`) to power the Node Storage Manager.
pub fn scan_storage_candidates(
    data_dir: &Path,
    node_id: &str,
    node_name: &str,
    min_bytes: Option<u64>,
) -> NodeStorageScanReport {
    let min_sz = min_bytes.unwrap_or(DEFAULT_SCAN_MIN_BYTES);
    let archived_ids: BTreeSet<String> = load_index_entries(data_dir)
        .into_iter()
        .flat_map(|e| {
            let raw = e.session_id.split_once(':').map(|(_, r)| r.to_owned()).unwrap_or_else(|| e.session_id.clone());
            [e.session_id, raw]
        })
        .collect();

    let mut roots: Vec<(&str, PathBuf)> = Vec::new();
    if let Some(home) = home_dir() {
        roots.push(("codex", home.join(".codex").join("sessions")));
        roots.push(("claude-jsonl", home.join(".claude").join("projects")));
        roots.push(("grok", home.join(".grok").join("sessions")));
        roots.push(("pi", home.join(".pi").join("agent").join("sessions")));
    }

    let mut candidates = Vec::new();
    let mut total_session_bytes = 0u64;
    let mut total_reclaimable = 0u64;

    for (harness, root) in roots {
        let mut files = Vec::new();
        walk_jsonl_files(&root, 5, &mut files);
        for file in files {
            let Ok(meta) = fs::metadata(&file) else {
                continue;
            };
            let size = meta.len();
            total_session_bytes = total_session_bytes.saturating_add(size);
            if size < min_sz {
                continue;
            }
            let updated_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let stem = file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("session")
                .to_owned();
            let (sid_hint, workspace, title_hint) = probe_jsonl_head(&file);
            let raw_id = sid_hint.unwrap_or_else(|| stem.clone());
            let full_id = format!("{harness}:{raw_id}");
            let already_archived = archived_ids.contains(&full_id) || archived_ids.contains(&raw_id);
            let est_reclaim = if already_archived {
                0
            } else {
                // Empirical average from real Codex/Claude multimodal logs: ~75% reclaimable via Base64->WebP/JPEG.
                (size as f64 * 0.75) as u64
            };
            total_reclaimable = total_reclaimable.saturating_add(est_reclaim);
            let title = title_hint.unwrap_or_else(|| {
                workspace
                    .as_deref()
                    .and_then(|w| Path::new(w).file_name().and_then(|n| n.to_str()))
                    .map(|n| format!("{n} · {stem}"))
                    .unwrap_or(stem)
            });
            candidates.push(StorageCandidate {
                session_id: full_id,
                raw_session_id: raw_id,
                harness: harness.to_owned(),
                file_path: file.to_string_lossy().replace('\\', "/"),
                size_bytes: size,
                updated_at_ms: updated_ms,
                workspace,
                title,
                already_archived,
                estimated_reclaimable_bytes: est_reclaim,
                above_warning_threshold: size >= DEFAULT_BLOAT_WARN_BYTES && !already_archived,
            });
        }
    }

    candidates.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));
    let (disk_total, disk_used, disk_avail, disk_pct) =
        infer_disk_stats(home_dir().as_deref().unwrap_or(data_dir));
    let warning_active = disk_pct >= 75.0
        || total_reclaimable >= 500 * 1024 * 1024
        || candidates.iter().any(|c| c.above_warning_threshold);

    NodeStorageScanReport {
        node_id: node_id.to_owned(),
        node_name: node_name.to_owned(),
        scanned_at_ms: now_millis(),
        disk_total_bytes: disk_total,
        disk_used_bytes: disk_used,
        disk_avail_bytes: disk_avail,
        disk_used_pct: disk_pct,
        total_session_bytes,
        total_reclaimable_bytes: total_reclaimable,
        candidate_count: candidates.len(),
        warning_active,
        candidates,
    }
}

/// Resolves a session ID (e.g. `codex:<uuid>` or `<uuid>`) to its local `.jsonl` file path safely.
pub fn locate_session_jsonl(session_id: &str, explicit_path: Option<&str>) -> Result<(PathBuf, String), &'static str> {
    let home = home_dir().ok_or("SESSION_HOME_UNAVAILABLE")?;
    let allowed_roots = [
        ("codex", home.join(".codex").join("sessions")),
        ("claude-jsonl", home.join(".claude").join("projects")),
        ("grok", home.join(".grok").join("sessions")),
        ("pi", home.join(".pi").join("agent").join("sessions")),
    ];

    if let Some(raw_path) = explicit_path.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw_path);
        let canon = fs::canonicalize(&p).map_err(|_| "SESSION_FILE_NOT_FOUND")?;
        for (harness, root) in &allowed_roots {
            if let Ok(rc) = fs::canonicalize(root) {
                if canon.starts_with(&rc) && canon.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    return Ok((canon, (*harness).to_owned()));
                }
            }
        }
        return Err("SESSION_FILE_PATH_FORBIDDEN");
    }

    let (hint_harness, raw_id) = match session_id.split_once(':') {
        Some((h, r)) => (Some(h), r),
        None => (None, session_id),
    };
    if raw_id.trim().is_empty() {
        return Err("SESSION_ID_REQUIRED");
    }

    for (harness, root) in &allowed_roots {
        if let Some(h) = hint_harness {
            if h != *harness && !(h == "claude" && *harness == "claude-jsonl") {
                continue;
            }
        }
        let mut files = Vec::new();
        walk_jsonl_files(root, 5, &mut files);
        for file in files {
            let name = file.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.contains(raw_id) || (*harness == "grok" && name == "chat_history.jsonl" && file.to_string_lossy().contains(raw_id)) {
                return Ok((file, (*harness).to_owned()));
            }
        }
    }
    Err("SESSION_FILE_NOT_FOUND")
}

/// Encodes decoded image bytes into deduplicated compact WebP (via `cwebp` if present) or pure-Rust JPEG (q=82).
fn store_dedup_compact_image(
    mdir: &Path,
    raw_bytes: &[u8],
    orig_fmt: &str,
) -> Result<(String, u64), &'static str> {
    fs::create_dir_all(mdir).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    let mut hasher = Sha256::new();
    hasher.update(raw_bytes);
    let hex_hash = format!("{:x}", hasher.finalize());
    let sha16 = &hex_hash[..16];

    for ext in ["webp", "jpg", "png", "gif"] {
        let existing = mdir.join(format!("{sha16}.{ext}"));
        if existing.is_file() {
            let sz = fs::metadata(&existing).map(|m| m.len()).unwrap_or(0);
            return Ok((format!("{sha16}.{ext}"), sz));
        }
    }

    // 1. Try lossy WebP (q=82) via host `cwebp` when available (highest ~90% savings).
    if let Ok(mut child) = Command::new("cwebp")
        .args(["-q", "82", "-quiet", "-o", "-", "--", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(raw_bytes);
        }
        if let Ok(out) = child.wait_with_output() {
            if out.status.success() && !out.stdout.is_empty() && out.stdout.len() < raw_bytes.len() {
                let fname = format!("{sha16}.webp");
                let target = mdir.join(&fname);
                let tmp = mdir.join(format!("{fname}.tmp"));
                if fs::write(&tmp, &out.stdout).is_ok() && fs::rename(&tmp, &target).is_ok() {
                    return Ok((fname, out.stdout.len() as u64));
                }
            }
        }
    }

    // 2. Pure-Rust lossy JPEG (q=82) via `image` crate (zero external deps, ~83% savings vs base64).
    if let Ok(img) = image::load_from_memory(raw_bytes) {
        let rgb = img.to_rgb8();
        let mut out = Vec::with_capacity(raw_bytes.len() / 4);
        let mut enc = JpegEncoder::new_with_quality(&mut out, 82);
        if enc.encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8).is_ok()
            && !out.is_empty()
            && out.len() < raw_bytes.len()
        {
            let fname = format!("{sha16}.jpg");
            let target = mdir.join(&fname);
            let tmp = mdir.join(format!("{fname}.tmp"));
            fs::write(&tmp, &out).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
            fs::rename(&tmp, &target).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
            return Ok((fname, out.len() as u64));
        }
    }

    // 3. Fallback: keep original bytes with safe extension so zero images are ever dropped.
    let safe_ext = match orig_fmt.to_lowercase().as_str() {
        "webp" => "webp",
        "jpeg" | "jpg" => "jpg",
        "gif" => "gif",
        _ => "png",
    };
    let fname = format!("{sha16}.{safe_ext}");
    let target = mdir.join(&fname);
    let tmp = mdir.join(format!("{fname}.tmp"));
    fs::write(&tmp, raw_bytes).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    fs::rename(&tmp, &target).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    Ok((fname, raw_bytes.len() as u64))
}

fn replace_inline_data_images(
    line: &str,
    mdir: &Path,
    media_sizes: &mut HashMap<String, u64>,
    line_extracted: &mut Vec<(String, u64)>,
) -> String {
    if !line.contains("data:image/") || !line.contains(";base64,") {
        return line.to_owned();
    }
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len().min(65_536));
    let mut cursor = 0usize;

    while let Some(rel) = line[cursor..].find("data:image/") {
        let start = cursor + rel;
        out.push_str(&line[cursor..start]);

        let after_prefix = start + "data:image/".len();
        let Some(semi_rel) = line[after_prefix..].find(";base64,") else {
            out.push_str("data:image/");
            cursor = after_prefix;
            continue;
        };
        let fmt = &line[after_prefix..after_prefix + semi_rel];
        if fmt.len() > 24 || !fmt.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
            out.push_str("data:image/");
            cursor = after_prefix;
            continue;
        }
        let b64_start = after_prefix + semi_rel + ";base64,".len();
        let mut b64_end = b64_start;
        while b64_end < bytes.len() {
            let b = bytes[b64_end];
            if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_') {
                b64_end += 1;
            } else {
                break;
            }
        }
        let b64_slice = &line[b64_start..b64_end];
        if b64_slice.len() >= 128 {
            if let Ok(decoded) = B64.decode(b64_slice.as_bytes()) {
                if let Ok((fname, stored_sz)) = store_dedup_compact_image(mdir, &decoded, fmt) {
                    media_sizes.entry(fname.clone()).or_insert(stored_sz);
                    line_extracted.push((fname.clone(), stored_sz));
                    out.push_str(MEDIA_URI_PREFIX);
                    out.push_str(&fname);
                    cursor = b64_end;
                    continue;
                }
            }
        }
        out.push_str(&line[start..b64_end]);
        cursor = b64_end;
    }

    out.push_str(&line[cursor..]);
    out
}

fn extract_artifacts_from_text(text: &str, seen: &mut BTreeMap<String, ArchiveArtifact>) {
    let exts = [
        "blend", "glb", "gltf", "pdf", "dwg", "skp", "xlsx", "docx", "pptx", "html", "md", "png",
        "jpg", "jpeg", "webp", "py", "rs", "vue", "json", "yaml",
    ];
    for raw_tok in text.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '，' | '。' | '、')
    }) {
        let tok = raw_tok.trim_matches(|c: char| matches!(c, '.' | ':' | '*' | '#'));
        if tok.len() < 5 || tok.len() > 160 || tok.starts_with("http://") || tok.starts_with("https://") || tok.starts_with(MEDIA_URI_PREFIX) {
            continue;
        }
        if !tok.contains('/') && !tok.contains('\\') && !tok.ends_with(".md") && !tok.ends_with(".pdf") && !tok.ends_with(".dwg") && !tok.ends_with(".glb") {
            continue;
        }
        let normalized = tok.replace('\\', "/");
        let Some(ext) = Path::new(&normalized).extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_l = ext.to_lowercase();
        if !exts.contains(&ext_l.as_str()) {
            continue;
        }
        let name = Path::new(&normalized)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&normalized)
            .to_owned();
        seen.entry(normalized.clone()).or_insert(ArchiveArtifact {
            path: normalized,
            name,
            ext: ext_l,
        });
    }
}

fn format_date_prefix(ts: &str) -> String {
    if ts.len() >= 10 && ts.as_bytes()[4] == b'-' && ts.as_bytes()[7] == b'-' {
        return ts[..10].to_owned();
    }
    ts.to_owned()
}

fn format_human_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", (bytes / 1024).max(1))
    }
}

fn build_deterministic_summary(
    node_name: &str,
    project_name: Option<&str>,
    workspace: Option<&str>,
    session_title: &str,
    time_span: &str,
    turns: &[(String, String)],
    artifacts: &[ArchiveArtifact],
    key_images: &[ArchiveKeyImage],
    orig_bytes: u64,
    compacted_bytes: u64,
    images_extracted: usize,
) -> (String, String) {
    let mut md = String::new();
    md.push_str("### 1. 会话定位与元信息\n");
    md.push_str(&format!(
        "- **节点**：{node_name} | **项目**：{} | **周期**：{time_span}\n",
        project_name.unwrap_or("未绑定项目")
    ));
    if let Some(ws) = workspace {
        md.push_str(&format!("- **工作区**：`{ws}`\n"));
    }
    md.push_str(&format!(
        "- **瘦身结果**：{} → {}（已抽离去重 {} 张内联图片为外链）\n\n",
        format_human_bytes(orig_bytes),
        format_human_bytes(compacted_bytes),
        images_extracted
    ));

    md.push_str("### 2. 阶段首尾要点（纯代码提取）\n");
    if let Some((u, _)) = turns.first() {
        let clip: String = u.replace('\n', " ").chars().take(240).collect();
        md.push_str(&format!("- **起始目标**：{clip}\n"));
    }
    if turns.len() > 1 {
        for (idx, (u, a)) in turns.iter().enumerate().rev().take(3).rev() {
            let uc: String = u.replace('\n', " ").chars().take(180).collect();
            let ac: String = a.replace('\n', " ").chars().take(220).collect();
            md.push_str(&format!("- **第 {} 轮**：{} → {}\n", idx + 1, uc, ac));
        }
    }
    md.push('\n');

    md.push_str("### 3. 关键产出与资产路径\n");
    if artifacts.is_empty() {
        md.push_str("- 未检测到明确的文件路径引用。\n");
    } else {
        for a in artifacts.iter().take(12) {
            md.push_str(&format!("- `{}`\n", a.path));
        }
    }
    md.push('\n');

    md.push_str("### 4. 关键参考图外链\n");
    md.push_str(&format!(
        "- 已保留 {} 张关键参考图缩略图于概览画廊（下方可直接点开大图预览）。\n",
        key_images.len()
    ));

    let handoff = format!(
        "请接续归档会话「{}」（节点：{}，项目：{}，周期：{}）。工作区：`{}`。请先阅读项目内 `HANDOFF.md` / `CURRENT_STAGE.md` 与 `git status`，核对最新定稿成果后继续推进。",
        session_title,
        node_name,
        project_name.unwrap_or("当前项目"),
        time_span,
        workspace.unwrap_or("(未指定)")
    );
    (md, handoff)
}

/// Picks the best available fast summarization model from Bob's vault (never defaulting to `glm-5.3-flash`).
fn resolve_digest_llm(
    data_dir: &Path,
    preferred_model: Option<&str>,
) -> Option<(String, String, String, String)> {
    // Returns (provider_id, model_id, chat_completions_url, api_key)
    let store = FileVaultSecretStore::open(data_dir).ok()?;
    let candidates: Vec<(&str, &str, &str)> = vec![
        ("deepseek", "deepseek-flash", "https://api.deepseek.com/v1/chat/completions"),
        ("google", "gemini-helium", "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"),
        ("openai", "gpt-6.1-terra", "https://api.openai.com/v1/chat/completions"),
        ("qwen", "qwen3.8-flash", "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"),
    ];

    if let Some(pref) = preferred_model.map(str::trim).filter(|s| !s.is_empty()) {
        // Explicit safety guard against GLM-5.3-Flash reasoning loop unless explicitly forced with provider::model
        if !pref.to_lowercase().contains("glm-5.3-flash") {
            for (pid, mid, url) in &candidates {
                if pref.eq_ignore_ascii_case(mid) || pref.ends_with(&format!("::{mid}")) {
                    if let Ok(key) = store.get(&provider_slot(pid)) {
                        if !key.trim().is_empty() {
                            return Some(((*pid).to_owned(), (*mid).to_owned(), (*url).to_owned(), key));
                        }
                    }
                }
            }
        }
    }

    for (pid, mid, url) in candidates {
        if let Ok(key) = store.get(&provider_slot(pid)) {
            if !key.trim().is_empty() {
                return Some((pid.to_owned(), mid.to_owned(), url.to_owned(), key));
            }
        }
    }
    None
}

fn try_generate_llm_digest(
    data_dir: &Path,
    preferred_model: Option<&str>,
    meta_header: &str,
    distilled_skeleton: &str,
) -> Option<(String, String, String)> {
    let (_pid, model_id, url, api_key) = resolve_digest_llm(data_dir, preferred_model)?;
    let system_prompt = "你是一个将超长工程对话压缩为「冷归档概览」的助手。\
严格要求：1) 总字数控制在 900–1400 字，结构清晰、高密度、拒绝流水账；\
2) 严禁编造原文未出现的数字、铺位号、文件名或路径；\
3) 必须覆盖完整时间主线与最后几轮的最新停驻点与待办；\
4) 严格使用以下 6 个三级标题：### 1. 会话定位与核心目标、### 2. 已完成的阶段交付与拍板结论、### 3. 踩坑记录与重要勘误、### 4. 当前停驻点与未完待办、### 5. 关键定稿文件与资产路径索引、### 6. 新会话一键承接指令。";

    let user_prompt = format!("{meta_header}\n\n以下是纯代码脱水提取的对话骨架，请生成归档概览：\n\n{distilled_skeleton}");
    let mut body = json!({
        "model": model_id,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });
    if model_id.starts_with("gpt-6") {
        body["max_completion_tokens"] = json!(2400);
    } else {
        body["temperature"] = json!(0.2);
        // 6000 token budget ensures thinking-capable flash models (like deepseek-flash) never truncate mid-summary.
        body["max_tokens"] = json!(6000);
    }

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(75))
        .build()
        .ok()?;
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let val: Value = resp.json().ok()?;
    let content = val["choices"][0]["message"]["content"]
        .as_str()
        .map(str::trim)
        .filter(|s| s.len() >= 120)?
        .to_owned();
    let reported = val["model"].as_str().unwrap_or(&model_id).to_owned();
    // Extract section 6 as handoff prompt if present
    let handoff = content
        .split("### 6.")
        .nth(1)
        .map(|s| {
            s.lines()
                .skip(1)
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| content.chars().take(400).collect());
    Some((reported, content, handoff))
}

/// Streams a session `.jsonl` file, extracts & deduplicates inline Base64 images into WebP/JPEG external media,
/// atomically replaces the `.jsonl` with compact `bob-session-media://` references, and writes a structured archive digest.
pub fn compact_session_jsonl(
    data_dir: &Path,
    req: &CompactRequest,
) -> Result<SessionArchiveDigest, &'static str> {
    let (jsonl_path, detected_harness) =
        locate_session_jsonl(&req.session_id, req.file_path.as_deref())?;
    compact_session_file_at(data_dir, &jsonl_path, &detected_harness, req)
}

/// Core implementation accepting an explicit path directly (also used by unit tests with temp dirs).
pub fn compact_session_file_at(
    data_dir: &Path,
    jsonl_path: &Path,
    detected_harness: &str,
    req: &CompactRequest,
) -> Result<SessionArchiveDigest, &'static str> {
    let original_size = fs::metadata(jsonl_path)
        .map_err(|_| "SESSION_FILE_NOT_FOUND")?
        .len();
    let mdir = media_dir(data_dir);
    fs::create_dir_all(&mdir).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;

    let tmp_path = jsonl_path.with_extension("jsonl.compact.tmp");
    let in_file = File::open(jsonl_path).map_err(|_| "SESSION_FILE_READ_FAILED")?;
    let mut reader = BufReader::with_capacity(128 * 1024, in_file);
    let out_file = File::create(&tmp_path).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    let mut writer = BufWriter::with_capacity(128 * 1024, out_file);

    let mut media_sizes: HashMap<String, u64> = HashMap::new();
    let mut all_extracted: Vec<ArchiveKeyImage> = Vec::new();
    let mut artifacts_map: BTreeMap<String, ArchiveArtifact> = BTreeMap::new();
    let mut turns: Vec<(String, String)> = Vec::new();
    let mut cur_user: Option<String> = None;
    let mut cur_asst: Vec<String> = Vec::new();
    let mut started_at: Option<String> = None;
    let mut ended_at: Option<String> = None;
    let mut detected_workspace: Option<String> = req.workspace.clone();
    let mut images_extracted: usize = 0;

    let flush_turn = |turns: &mut Vec<(String, String)>,
                      cur_user: &mut Option<String>,
                      cur_asst: &mut Vec<String>| {
        if cur_user.is_some() || !cur_asst.is_empty() {
            let kept = if cur_asst.len() <= 2 {
                cur_asst.join("\n")
            } else {
                format!(
                    "{}\n{}",
                    cur_asst[0].chars().take(360).collect::<String>(),
                    cur_asst.last().cloned().unwrap_or_default()
                )
            };
            turns.push((cur_user.take().unwrap_or_default(), kept));
            cur_asst.clear();
        }
    };

    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|_| "SESSION_FILE_READ_FAILED")?;
        if n == 0 {
            break;
        }
        let mut line_imgs: Vec<(String, u64)> = Vec::new();
        let compacted_line = replace_inline_data_images(&line, &mdir, &mut media_sizes, &mut line_imgs);
        writer
            .write_all(compacted_line.as_bytes())
            .map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;

        let mut role_for_imgs = "assistant".to_owned();
        if compacted_line.len() <= 512 * 1024 {
            if let Ok(obj) = serde_json::from_str::<Value>(&compacted_line) {
                if let Some(ts) = obj["timestamp"]
                    .as_str()
                    .or_else(|| obj["created_at"].as_str())
                    .or_else(|| obj["payload"]["timestamp"].as_str())
                {
                    if started_at.is_none() {
                        started_at = Some(ts.to_owned());
                    }
                    ended_at = Some(ts.to_owned());
                }
                if detected_workspace.is_none() {
                    detected_workspace = obj["payload"]["cwd"]
                        .as_str()
                        .or_else(|| obj["cwd"].as_str())
                        .map(str::to_owned);
                }
                let role = obj["payload"]["role"]
                    .as_str()
                    .or_else(|| obj["message"]["role"].as_str())
                    .or_else(|| match obj["type"].as_str() {
                        Some("user") => Some("user"),
                        Some("assistant") => Some("assistant"),
                        _ => None,
                    });
                if let Some(r) = role {
                    role_for_imgs = r.to_owned();
                }
                let mut txts = Vec::new();
                if let Some(arr) = obj["payload"]["content"]
                    .as_array()
                    .or_else(|| obj["message"]["content"].as_array())
                {
                    for item in arr {
                        let it = item["type"].as_str().unwrap_or("");
                        if matches!(it, "input_text" | "output_text" | "text" | "") {
                            if let Some(t) = item["text"].as_str() {
                                let clean = t.trim();
                                if !clean.is_empty()
                                    && !clean.starts_with("# AGENTS.md")
                                    && !clean.starts_with("<environment_context>")
                                    && !clean.starts_with("<permissions")
                                {
                                    extract_artifacts_from_text(clean, &mut artifacts_map);
                                    txts.push(clean.to_owned());
                                }
                            }
                        }
                    }
                } else if let Some(s) = obj["message"]["content"].as_str() {
                    let clean = s.trim();
                    if !clean.is_empty() {
                        extract_artifacts_from_text(clean, &mut artifacts_map);
                        txts.push(clean.to_owned());
                    }
                }
                if !txts.is_empty() {
                    let joined = txts.join("\n");
                    if role == Some("user") {
                        flush_turn(&mut turns, &mut cur_user, &mut cur_asst);
                        cur_user = Some(joined);
                    } else if role == Some("assistant") {
                        cur_asst.push(joined);
                    }
                }
            }
        }

        let current_turn = turns.len() + usize::from(cur_user.is_some());
        for (fname, sz) in line_imgs {
            images_extracted += 1;
            all_extracted.push(ArchiveKeyImage {
                media_uri: format!("{MEDIA_URI_PREFIX}{fname}"),
                file: fname,
                role: role_for_imgs.clone(),
                turn: current_turn.max(1),
                bytes: sz,
            });
        }
    }
    flush_turn(&mut turns, &mut cur_user, &mut cur_asst);

    writer.flush().map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;
    drop(writer);
    let compacted_jsonl_size = fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0);
    // Atomic replacement of original JSONL only after complete flush
    fs::rename(&tmp_path, jsonl_path).map_err(|_| "SESSION_ARCHIVE_WRITE_FAILED")?;

    let media_total_bytes: u64 = media_sizes.values().sum();
    let total_after = compacted_jsonl_size.saturating_add(media_total_bytes);
    let bytes_saved = original_size.saturating_sub(total_after);

    // Curate key images (deduplicated: first 4 user inputs + latest 12 images)
    let mut key_images: Vec<ArchiveKeyImage> = Vec::new();
    let mut picked_files: BTreeSet<String> = BTreeSet::new();
    for img in all_extracted.iter().filter(|i| i.role == "user").take(4) {
        if picked_files.insert(img.file.clone()) {
            key_images.push(img.clone());
        }
    }
    for img in all_extracted.iter().rev() {
        if key_images.len() >= MAX_KEY_IMAGES {
            break;
        }
        if picked_files.insert(img.file.clone()) {
            key_images.push(img.clone());
        }
    }

    let artifacts: Vec<ArchiveArtifact> = artifacts_map.into_values().take(MAX_ARTIFACTS).collect();
    let node_id = req.node_id.clone().unwrap_or_else(|| "local".to_owned());
    let node_name = req.node_name.clone().unwrap_or_else(|| node_id.clone());
    let harness = req
        .harness
        .clone()
        .unwrap_or_else(|| detected_harness.to_owned());
    let session_title = req
        .session_title
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            turns
                .first()
                .map(|(u, _)| u.lines().next().unwrap_or(u).chars().take(72).collect())
        })
        .unwrap_or_else(|| req.session_id.clone());

    let start_d = started_at.as_deref().map(format_date_prefix);
    let end_d = ended_at.as_deref().map(format_date_prefix);
    let time_span_label = match (start_d.as_deref(), end_d.as_deref()) {
        (Some(s), Some(e)) if s == e => format!("{s} · {} 轮", turns.len()),
        (Some(s), Some(e)) => format!("{s} ~ {e} · {} 轮", turns.len()),
        (Some(s), None) => format!("{s} · {} 轮", turns.len()),
        _ => format!("{} 轮", turns.len()),
    };

    // Build bounded distilled skeleton for optional fast LLM digest
    let mut skeleton = String::new();
    for (i, (u, a)) in turns.iter().enumerate() {
        let piece = format!(
            "## Turn {}\nUser: {}\nAssistant: {}\n\n",
            i + 1,
            u.chars().take(900).collect::<String>(),
            a.chars().take(1200).collect::<String>()
        );
        if skeleton.len() + piece.len() > MAX_DISTILLED_CHARS {
            break;
        }
        skeleton.push_str(&piece);
    }

    let meta_header = format!(
        "节点：{node_name} ({node_id}) | 工具：{harness} | 项目：{} | 工作区：{} | 会话：{session_title} | 时间周期：{time_span_label}",
        req.project_name.as_deref().unwrap_or("未绑定"),
        detected_workspace.as_deref().unwrap_or("未指定")
    );

    let (digest_model, digest_source, summary_markdown, handoff_prompt) = if req.generate_digest && !skeleton.is_empty() {
        if let Some((reported, md, handoff)) =
            try_generate_llm_digest(data_dir, req.preferred_model.as_deref(), &meta_header, &skeleton)
        {
            (Some(reported), "llm".to_owned(), md, handoff)
        } else {
            let (md, handoff) = build_deterministic_summary(
                &node_name,
                req.project_name.as_deref(),
                detected_workspace.as_deref(),
                &session_title,
                &time_span_label,
                &turns,
                &artifacts,
                &key_images,
                original_size,
                total_after,
                images_extracted,
            );
            (None, "deterministic".to_owned(), md, handoff)
        }
    } else {
        let (md, handoff) = build_deterministic_summary(
            &node_name,
            req.project_name.as_deref(),
            detected_workspace.as_deref(),
            &session_title,
            &time_span_label,
            &turns,
            &artifacts,
            &key_images,
            original_size,
            total_after,
            images_extracted,
        );
        (None, "deterministic".to_owned(), md, handoff)
    };

    let digest = SessionArchiveDigest {
        schema_version: ARCHIVE_SCHEMA_VERSION,
        archive_id: make_archive_id(&node_id, &req.session_id),
        session_id: req.session_id.clone(),
        node_id,
        node_name,
        harness,
        project_id: req.project_id.clone(),
        project_name: req.project_name.clone(),
        workspace: detected_workspace,
        session_title,
        started_at,
        ended_at,
        time_span_label,
        archived_at_ms: now_millis(),
        turn_count: turns.len(),
        original_size_bytes: original_size,
        compacted_size_bytes: total_after,
        media_total_bytes,
        bytes_saved,
        images_extracted,
        unique_media_count: media_sizes.len(),
        digest_model,
        digest_source,
        summary_markdown,
        handoff_prompt,
        artifacts,
        key_images,
        source_jsonl_path: Some(jsonl_path.to_string_lossy().replace('\\', "/")),
    };

    save_digest(data_dir, &digest)?;
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn make_synthetic_png_b64(width: u32, height: u32, seed: u8) -> String {
        let img = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([
                ((x.wrapping_mul(3) + y + seed as u32) % 255) as u8,
                ((x + y.wrapping_mul(5) + seed as u32) % 255) as u8,
                ((x.wrapping_mul(7) + y.wrapping_mul(2) + seed as u32) % 255) as u8,
            ])
        });
        let mut png_bytes = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut png_bytes);
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        B64.encode(&png_bytes)
    }

    #[test]
    fn streaming_compaction_deduplicates_images_shrinks_jsonl_and_writes_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let jsonl = dir.path().join("rollout-2026-12-15-test.jsonl");

        let img1 = make_synthetic_png_b64(320, 240, 11);
        let img2 = make_synthetic_png_b64(320, 240, 42);
        // Repeat img1 twice to verify SHA-256 deduplication!
        let lines = vec![
            json!({
                "timestamp": "2026-12-15T08:30:00Z",
                "type": "session_meta",
                "payload": { "id": "sess-1215", "cwd": "/home/ubuntu/Bob_Studio/projects/longhua_3d_models" }
            }),
            json!({
                "timestamp": "2026-12-15T08:35:00Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [
                        { "type": "input_text", "text": "请检查 04_renders/roof_air/L8_roof_review.pdf 与 L8 屋顶遮蔽" },
                        { "type": "input_image", "image_url": format!("data:image/png;base64,{img1}") }
                    ]
                }
            }),
            json!({
                "timestamp": "2026-12-28T12:10:00Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [
                        { "type": "output_text", "text": "已完成 L523 阿芮泰外摆移至露台，见 scripts/storefront_dec15/qa/delivery.md" },
                        { "type": "input_image", "image_url": format!("data:image/png;base64,{img1}") },
                        { "type": "input_image", "image_url": format!("data:image/png;base64,{img2}") }
                    ]
                }
            }),
        ];
        let mut raw = String::new();
        for l in lines {
            raw.push_str(&l.to_string());
            raw.push('\n');
        }
        fs::write(&jsonl, &raw).unwrap();

        let req = CompactRequest {
            session_id: "codex:sess-1215".to_owned(),
            file_path: Some(jsonl.to_string_lossy().into_owned()),
            node_id: Some("vps3".to_owned()),
            node_name: Some("VPS3 (Contabo)".to_owned()),
            harness: Some("codex".to_owned()),
            project_id: Some("longhua_3d_models".to_owned()),
            project_name: Some("龙华北站 3D 模型".to_owned()),
            workspace: None,
            session_title: Some("龙华北站 12/15 门头与屋面遮蔽".to_owned()),
            generate_digest: false,
            preferred_model: None,
        };

        let digest = compact_session_file_at(&data_dir, &jsonl, "codex", &req).unwrap();
        assert_eq!(digest.node_id, "vps3");
        assert_eq!(digest.node_name, "VPS3 (Contabo)");
        assert_eq!(digest.project_name.as_deref(), Some("龙华北站 3D 模型"));
        assert_eq!(digest.time_span_label, "2026-12-15 ~ 2026-12-28 · 1 轮");
        assert_eq!(digest.images_extracted, 3);
        assert_eq!(digest.unique_media_count, 2);
        assert!(digest.bytes_saved > 0);
        assert!(digest.compacted_size_bytes < digest.original_size_bytes);
        assert!(digest.artifacts.iter().any(|a| a.path.contains("L8_roof_review.pdf")));
        assert!(digest.artifacts.iter().any(|a| a.path.contains("delivery.md")));

        // Verify original JSONL no longer has base64 blobs and now holds bob-session-media:// URIs
        let after_jsonl = fs::read_to_string(&jsonl).unwrap();
        assert!(!after_jsonl.contains("data:image/png;base64,"));
        assert!(after_jsonl.contains(MEDIA_URI_PREFIX));

        // Verify media retrieval & path traversal protection
        let first_file = &digest.key_images[0].file;
        let (media_bytes, mime) = read_media_file(&data_dir, first_file).unwrap();
        assert!(!media_bytes.is_empty());
        assert!(mime == "image/webp" || mime == "image/jpeg");
        assert!(read_media_file(&data_dir, "../index.json").is_err());

        // Verify index search by project/node/query
        let listed = list_archives(&data_dir, Some("龙华北站"), Some("VPS3"), None);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, "codex:sess-1215");

        let loaded = get_archive(&data_dir, "sess-1215").unwrap();
        assert_eq!(loaded.archive_id, digest.archive_id);
    }
}
