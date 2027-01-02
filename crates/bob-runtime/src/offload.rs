//! Platform-Level Stateless Compute Offload & Cluster Readiness Core (`BOB-D-018 v2`).
//!
//! Provides:
//! 1. `HostResourceSnapshot` & `probe_host_resources`: cached cross-platform hardware/tool
//!    capability detection (60s TTL, zero per-request subprocess storms).
//! 2. `ProjectWorkspaceStatus` & `inspect_project_workspace_local`: strict `WorkspaceGrantStore`
//!    contained, hardened read-only git (`GIT_OPTIONAL_LOCKS=0`, ceiling dir, bounded timeout)
//!    and canonical non-hidden doc excerpts.
//! 3. Stateless offload contracts (`OffloadJobType`, `WebglViewSpec`, `OffloadArtifact`,
//!    `OffloadManifest`), strict security validators (preview capability URL guard, path
//!    containment, thin-script size cap), and `build_offload_review_card`.
//! 4. Embedded zero-dependency Python 3 stdlib CDP WebGL verifier (`EMBEDDED_WEBGL_VERIFY_PY`)
//!    with origin-locked `Fetch` interception, monotonic deadlines, bounded events/frames,
//!    and honest hardware GPU verification.

use crate::host_tools::WorkspaceGrantStore;
use crate::orchestrator::probe_local_gpus;
use crate::tool_bus::{ActionRiskLevel, CardField, StructuredCard};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

pub const MAX_COLAB_SCRIPT_BYTES: usize = 100 * 1024;
pub const MAX_BLENDER_SCRIPT_BYTES: usize = 256 * 1024;
pub const MAX_BLENDER_FRAMES: usize = 16;
pub const MAX_OFFLOAD_BUNDLE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_OFFLOAD_BUNDLE_FILES: usize = 1024;
pub const MAX_OFFLOAD_VIEWS: usize = 8;
pub const MAX_TOTAL_CAPTURE_FRAMES: u32 = 30;
pub const DEFAULT_PREVIEW_TTL_SECS: u64 = 420;
pub const MAX_PREVIEW_TTL_SECS: u64 = 600;
pub const MAX_OFFLOAD_MEDIA_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DOC_EXCERPT_FILE_BYTES: u64 = 256 * 1024;
pub const VALID_COLAB_GPU_TIERS: [&str; 6] = ["CPU", "T4", "L4", "A100", "G4", "H100"];

static OFFLOAD_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn offload_lock_for(data_dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        guard
            .entry(data_dir.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

// ---------------------------------------------------------------------------
// 1. Cross-Platform Host Resource & Capability Probing (60s TTL Cache)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostResourceSnapshot {
    pub os: String,
    pub arch: String,
    pub cpu_cores: usize,
    pub mem_total_mb: Option<u64>,
    pub mem_available_mb: Option<u64>,
    pub disk_free_gb: Option<f64>,
    pub has_node: bool,
    pub has_python: bool,
    pub has_ffmpeg: bool,
    pub has_browser: bool,
    pub has_colab_cli: bool,
    pub has_gpu: bool,
    #[serde(default)]
    pub has_blender: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blender_version: Option<String>,
    #[serde(default)]
    pub has_godot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub godot_version: Option<String>,
    #[serde(default)]
    pub compute_workers_enabled: bool,
}

/// Checks whether this node has explicitly enabled remote paired-device execution of
/// high-privilege compute workers (`app_node_offload_blender_worker`, `app_node_offload_godot_worker`).
/// Opt-in via `<data_dir>/compute_worker_policy.json` (`{"allow_paired_compute_workers": true}`)
/// or environment variable `BOB_ALLOW_PAIRED_COMPUTE_WORKERS=1`.
pub fn compute_workers_enabled_for_dir(data_dir: &Path) -> bool {
    if let Ok(val) = std::env::var("BOB_ALLOW_PAIRED_COMPUTE_WORKERS") {
        let low = val.trim().to_ascii_lowercase();
        if matches!(low.as_str(), "1" | "true" | "yes" | "on") {
            return true;
        }
        if matches!(low.as_str(), "0" | "false" | "no" | "off") {
            return false;
        }
    }
    let policy_path = data_dir.join("compute_worker_policy.json");
    if let Ok(meta) = std::fs::symlink_metadata(&policy_path) {
        if meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= 16 * 1024 {
            if let Ok(raw) = std::fs::read(&policy_path) {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&raw) {
                    return parsed
                        .get("allow_paired_compute_workers")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                }
            }
        }
    }
    false
}

fn command_exists(candidates: &[&str], arg: &str) -> bool {
    for bin in candidates {
        if let Ok(out) = Command::new(bin).arg(arg).output() {
            if out.status.success() {
                return true;
            }
        }
    }
    false
}

pub fn find_browser_binary() -> Option<String> {
    #[cfg(windows)]
    {
        let win_paths = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ];
        for p in win_paths {
            if Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let unix_paths = [
            "/usr/bin/google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
            "/usr/bin/microsoft-edge",
        ];
        for p in unix_paths {
            if Path::new(p).is_file() {
                return Some(p.to_string());
            }
        }
        for bin in ["google-chrome", "chromium", "chromium-browser", "microsoft-edge"] {
            if let Ok(out) = Command::new("which").arg(bin).output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
        }
        None
    }
}

pub fn find_colab_cli_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("BOB_COLAB_CLI_PATH") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        let candidate = PathBuf::from(home.trim()).join(".local/bin/colab-adc");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(out) = Command::new("which").arg("colab-adc").output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
    }
    None
}

fn scan_dir_for_exe(dir: &Path, depth: usize, matcher: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    let mut matches = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if p.is_file() && matcher(&name) {
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(m) = entry.metadata() {
                    if (m.permissions().mode() & 0o111) == 0 {
                        continue;
                    }
                }
            }
            matches.push(p);
        } else if depth > 0 && p.is_dir() && !name.starts_with('.') {
            subdirs.push(p);
        }
    }
    if !matches.is_empty() {
        matches.sort();
        // Prefer latest versioned binary (lexicographically highest)
        return matches.pop();
    }
    subdirs.sort();
    subdirs.reverse();
    for sub in subdirs.into_iter().take(24) {
        if let Some(found) = scan_dir_for_exe(&sub, depth - 1, matcher) {
            return Some(found);
        }
    }
    None
}

pub fn find_blender_binary() -> Option<String> {
    if let Ok(explicit) = std::env::var("BOB_BLENDER_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    #[cfg(windows)]
    {
        if let Ok(out) = Command::new("where").arg("blender").output() {
            if out.status.success() {
                if let Some(line) = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty() && Path::new(l).is_file())
                {
                    return Some(line.to_string());
                }
            }
        }
        let mut bases: Vec<PathBuf> = vec![
            PathBuf::from(r"C:\Program Files\Blender Foundation"),
            PathBuf::from(r"D:\Tools"),
            PathBuf::from(r"C:\Tools"),
        ];
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            bases.push(PathBuf::from(la).join("Programs"));
        }
        if let Ok(up) = std::env::var("USERPROFILE") {
            bases.push(PathBuf::from(&up).join("Tools"));
            bases.push(PathBuf::from(up).join("bin"));
        }
        let is_blender = |n: &str| n.eq_ignore_ascii_case("blender.exe");
        for base in bases {
            if let Some(found) = scan_dir_for_exe(&base, 2, &is_blender) {
                return Some(found.to_string_lossy().to_string());
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        if let Ok(out) = Command::new("which").arg("blender").output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() && Path::new(&s).is_file() {
                    return Some(s);
                }
            }
        }
        let mut bases: Vec<PathBuf> = vec![
            PathBuf::from("/usr/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/snap/bin"),
            PathBuf::from("/opt"),
        ];
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            bases.push(h.join(".local/bin"));
            bases.push(h.join("bin"));
            bases.push(h.join("tools"));
        }
        let is_blender = |n: &str| n == "blender";
        for base in bases {
            if let Some(found) = scan_dir_for_exe(&base, 2, &is_blender) {
                return Some(found.to_string_lossy().to_string());
            }
        }
        None
    }
}

pub fn find_godot_binary() -> Option<String> {
    if let Ok(explicit) = std::env::var("BOB_GODOT_BIN") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    #[cfg(windows)]
    {
        for name in ["godot4", "godot", "godot_console"] {
            if let Ok(out) = Command::new("where").arg(name).output() {
                if out.status.success() {
                    if let Some(line) = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && Path::new(l).is_file())
                    {
                        return Some(line.to_string());
                    }
                }
            }
        }
        let mut bases: Vec<PathBuf> = vec![
            PathBuf::from(r"D:\Tools"),
            PathBuf::from(r"C:\Tools"),
            PathBuf::from(r"D:\Godot"),
            PathBuf::from(r"C:\Godot"),
            PathBuf::from(r"C:\Program Files\Godot"),
        ];
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            bases.push(PathBuf::from(la).join("Programs"));
        }
        if let Ok(up) = std::env::var("USERPROFILE") {
            bases.push(PathBuf::from(&up).join("Tools"));
            bases.push(PathBuf::from(up).join("bin"));
        }
        let is_godot = |n: &str| {
            let low = n.to_ascii_lowercase();
            low == "godot.exe"
                || low == "godot4.exe"
                || low == "godot_console.exe"
                || (low.starts_with("godot_v4.")
                    && low.ends_with(".exe")
                    && !low.contains("uninstall")
                    && !low.contains("setup")
                    && !low.contains("installer"))
        };
        for base in bases {
            if let Some(found) = scan_dir_for_exe(&base, 2, &is_godot) {
                return Some(found.to_string_lossy().to_string());
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        for name in ["godot4", "godot"] {
            if let Ok(out) = Command::new("which").arg(name).output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() && Path::new(&s).is_file() {
                        return Some(s);
                    }
                }
            }
        }
        let mut bases: Vec<PathBuf> = Vec::new();
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            bases.push(h.join(".local/bin"));
            bases.push(h.join("bin"));
            bases.push(h.join("tools"));
        }
        bases.push(PathBuf::from("/opt/godot"));
        bases.push(PathBuf::from("/opt"));
        bases.push(PathBuf::from("/usr/local/bin"));
        bases.push(PathBuf::from("/usr/bin"));
        let is_godot = |n: &str| {
            let low = n.to_ascii_lowercase();
            (low == "godot" || low == "godot4" || low.starts_with("godot_v4."))
                && !low.ends_with(".zip")
                && !low.ends_with(".tar.gz")
                && !low.ends_with(".pck")
                && !low.ends_with(".sh")
                && !low.ends_with(".desktop")
        };
        for base in bases {
            if let Some(found) = scan_dir_for_exe(&base, 2, &is_godot) {
                return Some(found.to_string_lossy().to_string());
            }
        }
        None
    }
}

fn validate_engine_version_line(expected_kind: &str, line: &str) -> bool {
    let low = line.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    match expected_kind {
        "blender" => low.starts_with("blender ") && low.chars().any(|c| c.is_ascii_digit()),
        "godot" => low.starts_with("4.") && low.chars().filter(|c| *c == '.').count() >= 1,
        _ => true,
    }
}

fn probe_tool_version_line(bin: &str, arg: &str, expected_kind: &str) -> Option<String> {
    let mut child = Command::new(bin)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.by_ref().take(4096).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let deadline = Instant::now() + Duration::from_secs(5);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let buf = rx
        .recv_timeout(Duration::from_millis(500))
        .unwrap_or_default();
    if !success {
        return None;
    }
    let text = String::from_utf8_lossy(&buf);
    let line: String = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?
        .chars()
        .take(80)
        .collect();
    if !validate_engine_version_line(expected_kind, &line) {
        return None;
    }
    Some(line)
}

pub fn find_verified_blender_binary() -> Option<(String, String)> {
    let bin = find_blender_binary()?;
    let ver = probe_tool_version_line(&bin, "--version", "blender")?;
    Some((bin, ver))
}

pub fn find_verified_godot_binary() -> Option<(String, String)> {
    let bin = find_godot_binary()?;
    let ver = probe_tool_version_line(&bin, "--version", "godot")?;
    Some((bin, ver))
}

fn probe_memory_mb() -> (Option<u64>, Option<u64>) {
    #[cfg(target_os = "linux")]
    {
        let Ok(raw) = std::fs::read_to_string("/proc/meminfo") else {
            return (None, None);
        };
        let mut total_kb: Option<u64> = None;
        let mut avail_kb: Option<u64> = None;
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u64>().ok());
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u64>().ok());
            }
        }
        (total_kb.map(|k| k / 1024), avail_kb.map(|k| k / 1024))
    }
    #[cfg(not(target_os = "linux"))]
    {
        (None, None)
    }
}

fn probe_disk_free_gb(path: &Path) -> Option<f64> {
    #[cfg(not(windows))]
    {
        let target = if path.exists() {
            path.to_path_buf()
        } else {
            PathBuf::from("/")
        };
        let out = Command::new("df")
            .args(["-k", "--output=avail"])
            .arg(&target)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let kb = stdout.lines().last()?.trim().parse::<u64>().ok()?;
        Some(((kb as f64) / (1024.0 * 1024.0) * 10.0).round() / 10.0)
    }
    #[cfg(windows)]
    {
        let _ = path;
        None
    }
}

/// Probes host hardware/tooling capabilities safely with a 60s cache so public
/// `/api/node/v1/info` requests never spawn subprocess storms.
pub fn probe_host_resources(data_dir: &Path) -> HostResourceSnapshot {
    static CACHE: OnceLock<Mutex<Option<(Instant, HostResourceSnapshot)>>> = OnceLock::new();
    let cell = CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cell.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((ts, ref snap)) = *guard {
            if ts.elapsed() < Duration::from_secs(60) {
                return snap.clone();
            }
        }
    }

    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let (mem_total_mb, mem_available_mb) = probe_memory_mb();
    let disk_free_gb = probe_disk_free_gb(data_dir);
    let has_node = command_exists(&["node"], "--version");
    let has_python = command_exists(&["python3", "python"], "--version");
    let has_ffmpeg = command_exists(&["ffmpeg"], "-version");
    let has_browser = find_browser_binary().is_some();
    let has_colab_cli = find_colab_cli_path().is_some();
    let has_gpu = !probe_local_gpus().is_empty();
    let blender_bin = find_blender_binary();
    let blender_version = blender_bin
        .as_deref()
        .and_then(|b| probe_tool_version_line(b, "--version", "blender"));
    let godot_bin = find_godot_binary();
    let godot_version = godot_bin
        .as_deref()
        .and_then(|g| probe_tool_version_line(g, "--version", "godot"));
    let compute_workers_enabled = compute_workers_enabled_for_dir(data_dir);

    let snap = HostResourceSnapshot {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        cpu_cores,
        mem_total_mb,
        mem_available_mb,
        disk_free_gb,
        has_node,
        has_python,
        has_ffmpeg,
        has_browser,
        has_colab_cli,
        has_gpu,
        has_blender: blender_version.is_some(),
        blender_version,
        has_godot: godot_version.is_some(),
        godot_version,
        compute_workers_enabled,
    };
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((Instant::now(), snap.clone()));
    snap
}

// ---------------------------------------------------------------------------
// 2. Strict Workspace Authorization & Hardened Read-Only Project Probe
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectWorkspaceStatus {
    pub exists: bool,
    pub resolved_path: String,
    pub is_git_repo: bool,
    pub status_known: bool,
    pub branch: Option<String>,
    pub head_commit: Option<String>,
    pub dirty_count: Option<usize>,
    pub dirty_files: Vec<String>,
    pub recent_commits: Vec<String>,
    pub current_stage_excerpt: Option<String>,
    pub todo_excerpt: Option<String>,
}

fn is_forbidden_system_path(p: &Path) -> bool {
    let norm = p.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let forbidden_prefixes = [
        "/etc",
        "/root",
        "/proc",
        "/sys",
        "/dev",
        "/var/run",
        "c:/windows",
        "c:/program files",
    ];
    if forbidden_prefixes
        .iter()
        .any(|pref| norm == *pref || norm.starts_with(&format!("{pref}/")))
    {
        return true;
    }
    norm.contains("/.ssh")
        || norm.contains("/.gnupg")
        || norm.contains("/.aws")
        || norm.contains("/.kube")
        || norm.contains("browser_profile")
        || norm.contains("secrets")
}

/// Strictly uses `WorkspaceGrantStore` as the sole authorization authority.
fn authorized_workspace_roots(data_dir: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(store) = WorkspaceGrantStore::open(data_dir) {
        for g in &store.data.workspaces {
            if let Ok(c) = std::fs::canonicalize(&g.path) {
                if !is_forbidden_system_path(&c) {
                    roots.push(c);
                }
            }
        }
    }
    roots
}

/// Checks every path component under `root` to reject both hidden entries and intermediate symlinks.
pub fn has_symlink_or_hidden_under(root: &Path, candidate: &Path) -> bool {
    let Ok(rel) = candidate.strip_prefix(root) else {
        return true;
    };
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(os_name) => {
                if os_name.to_string_lossy().starts_with('.') {
                    return true;
                }
                cur.push(os_name);
                if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                    if meta.file_type().is_symlink() {
                        return true;
                    }
                }
            }
            Component::CurDir => {}
            _ => return true,
        }
    }
    false
}

pub fn has_hidden_relative_component(root: &Path, candidate: &Path) -> bool {
    let Ok(rel) = candidate.strip_prefix(root) else {
        return true;
    };
    for comp in rel.components() {
        match comp {
            Component::Normal(os_name) => {
                if os_name.to_string_lossy().starts_with('.') {
                    return true;
                }
            }
            Component::CurDir => {}
            _ => return true,
        }
    }
    false
}

pub fn validate_authorized_workspace_dir(
    data_dir: &Path,
    raw_path: &str,
) -> Result<PathBuf, &'static str> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("OFFLOAD_WORKSPACE_REQUIRED");
    }
    if trimmed.contains("..") {
        return Err("HOST_PATH_FORBIDDEN");
    }
    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .map_err(|_| "BOOTSTRAP_HOME_UNRESOLVED")?;
        PathBuf::from(home.trim()).join(rest)
    } else {
        PathBuf::from(trimmed)
    };
    if !expanded.is_absolute() {
        return Err("HOST_PATH_FORBIDDEN");
    }
    let canonical = std::fs::canonicalize(&expanded).map_err(|_| "HOST_DIR_NOT_FOUND")?;
    if !canonical.is_dir() {
        return Err("HOST_DIR_NOT_FOUND");
    }
    if is_forbidden_system_path(&canonical) {
        return Err("HOST_PATH_FORBIDDEN");
    }
    let roots = authorized_workspace_roots(data_dir);
    let containing_root = roots.iter().find(|root| canonical.starts_with(root));
    let Some(root) = containing_root else {
        return Err("HOST_WORKSPACE_DENIED");
    };
    if has_hidden_relative_component(root, &canonical) {
        return Err("HOST_PATH_FORBIDDEN");
    }
    Ok(canonical)
}

fn read_bounded_utf8_contained(root: &Path, rel_path: &str, max_chars: usize) -> Option<String> {
    let candidate = root.join(rel_path);
    if has_symlink_or_hidden_under(root, &candidate) {
        return None;
    }
    let canon = std::fs::canonicalize(&candidate).ok()?;
    if !canon.starts_with(root) || !canon.is_file() || has_hidden_relative_component(root, &canon) {
        return None;
    }
    let meta = std::fs::metadata(&canon).ok()?;
    if meta.len() > MAX_DOC_EXCERPT_FILE_BYTES {
        return None;
    }
    let raw = std::fs::read_to_string(&canon).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    if trimmed.chars().count() > max_chars {
        out.push_str("\n...(truncated)");
    }
    Some(out)
}

/// Hardened read-only git execution: disables optional locks, disables global/system config & hooks,
/// constrains repository discovery with GIT_CEILING_DIRECTORIES, and enforces a 5s timeout.
fn run_git_readonly(dir: &Path, args: &[&str]) -> Option<String> {
    let null_dev = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut cmd = Command::new("git");
    cmd.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_dev)
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            &format!("core.hooksPath={null_dev}"),
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(parent) = dir.parent() {
        cmd.env("GIT_CEILING_DIRECTORIES", parent);
    }

    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                if !st.success() {
                    return None;
                }
                let mut buf = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    use std::io::Read;
                    let _ = stdout.take(64 * 1024).read_to_end(&mut buf);
                }
                return Some(String::from_utf8_lossy(&buf).to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
}

/// Safely inspects a local project workspace's git status and authoritative docs.
pub fn inspect_project_workspace_local(
    data_dir: &Path,
    args: &Value,
) -> Result<Value, &'static str> {
    let raw_workspace = args
        .get("workspace")
        .or_else(|| args.get("path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let resolved = if let Some(ws) = raw_workspace {
        validate_authorized_workspace_dir(data_dir, ws)?
    } else if let Some(slug) = args
        .get("slug")
        .or_else(|| args.get("project"))
        .or_else(|| args.get("project_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if slug.contains("..") || slug.contains('/') || slug.contains('\\') {
            return Err("BOOTSTRAP_SLUG_INVALID");
        }
        let target_key = normalize_project_key(slug);
        if target_key.is_empty() {
            return Err("BOOTSTRAP_SLUG_INVALID");
        }
        let mut found: Option<PathBuf> = None;
        for root in authorized_workspace_roots(data_dir) {
            if root
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| {
                    n.eq_ignore_ascii_case(slug) || normalize_project_key(n) == target_key
                })
            {
                found = Some(root);
                break;
            }
            if slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                let cand = root.join(slug);
                if cand.is_dir() {
                    if let Some(s) = cand.to_str() {
                        if let Ok(validated) = validate_authorized_workspace_dir(data_dir, s) {
                            found = Some(validated);
                            break;
                        }
                    }
                }
            }
        }
        found.ok_or("HOST_DIR_NOT_FOUND")?
    } else {
        return Err("OFFLOAD_WORKSPACE_REQUIRED");
    };

    let is_git_repo = run_git_readonly(&resolved, &["rev-parse", "--is-inside-work-tree"])
        .is_some_and(|s| s.trim() == "true");

    let (status_known, branch, head_commit, dirty_count, dirty_preview, recent_commits) =
        if is_git_repo {
            let branch = run_git_readonly(&resolved, &["rev-parse", "--abbrev-ref", "HEAD"])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let head = run_git_readonly(&resolved, &["rev-parse", "--short", "HEAD"])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let status_raw = run_git_readonly(&resolved, &["status", "--porcelain"]);
            let (known, count, files) = match status_raw {
                Some(s) => {
                    let list: Vec<String> = s
                        .lines()
                        .map(str::trim_end)
                        .filter(|l| !l.is_empty())
                        .map(ToString::to_string)
                        .collect();
                    let n = list.len();
                    (true, Some(n), list.into_iter().take(20).collect())
                }
                None => (false, None, Vec::new()),
            };
            let commits: Vec<String> =
                run_git_readonly(&resolved, &["log", "-n", "5", "--oneline"])
                    .map(|s| {
                        s.lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
            (known, branch, head, count, files, commits)
        } else {
            (true, None, None, None, Vec::new(), Vec::new())
        };

    let current_stage_excerpt =
        read_bounded_utf8_contained(&resolved, "docs/CURRENT_STAGE.md", 2500)
            .or_else(|| read_bounded_utf8_contained(&resolved, "CURRENT_STAGE.md", 2500));
    let todo_excerpt = read_bounded_utf8_contained(&resolved, "todo.md", 1500)
        .or_else(|| read_bounded_utf8_contained(&resolved, "TODO.md", 1500));

    let status = ProjectWorkspaceStatus {
        exists: true,
        resolved_path: resolved.to_string_lossy().to_string(),
        is_git_repo,
        status_known,
        branch,
        head_commit,
        dirty_count,
        dirty_files: dirty_preview,
        recent_commits,
        current_stage_excerpt,
        todo_excerpt,
    };
    serde_json::to_value(status).map_err(|_| "PROJECT_STATUS_SERIALIZE_FAILED")
}

// ---------------------------------------------------------------------------
// 2b. Generic Project-First Auto Routing & Node Alias Resolution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectRouteSummary {
    pub project_id: String,
    pub title: String,
    pub primary_connection_id: Option<String>,
    pub primary_node_label: Option<String>,
    pub all_node_labels: Vec<String>,
    pub multi_node: bool,
    pub workspace_path: Option<String>,
    pub latest_session_id: Option<String>,
    pub latest_harness: Option<String>,
    pub latest_updated_at: i64,
    pub last_preview_workspace: Option<String>,
    pub session_count: usize,
}

/// Normalizes a project title, id, or directory name into a comparison key
/// (Unicode alphanumerics, lowercased; strips spaces, `-`, `_`, punctuation).
pub fn normalize_project_key(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn load_node_label_map(data_dir: &Path) -> Vec<(String, String, String, bool)> {
    let mut out = Vec::new();
    let Ok(raw) = std::fs::read(data_dir.join("model_hub_state.json")) else {
        return out;
    };
    let Ok(hub) = serde_json::from_slice::<Value>(&raw) else {
        return out;
    };
    if let Some(arr) = hub["remoteNodes"].as_array() {
        for n in arr {
            let id = n["id"].as_str().unwrap_or("").trim().to_string();
            if id.is_empty() {
                continue;
            }
            let label = n["label"].as_str().unwrap_or("").trim().to_string();
            let name = n["name"].as_str().unwrap_or("").trim().to_string();
            let enabled = n["enabled"].as_bool().unwrap_or(true);
            out.push((id, label, name, enabled));
        }
    }
    out
}

/// Resolves a connection ID, human-readable node label/name (e.g. `"VPS3"`, `"bobbik-pc"`),
/// or unambiguous >=8-char ID prefix to its canonical connection ID from `model_hub_state.json`.
/// Leaves `"local"`, `"auto"`, and unknown strings untouched.
pub fn resolve_connection_alias(data_dir: &Path, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("local")
        || trimmed.eq_ignore_ascii_case("auto")
    {
        return trimmed.to_string();
    }
    let nodes = load_node_label_map(data_dir);
    if let Some((id, _, _, _)) = nodes.iter().find(|(id, _, _, _)| id == trimmed) {
        return id.clone();
    }
    // Require unique exact case-insensitive label/name match among enabled nodes (reject ambiguous labels)
    let mut exact_matches = nodes.iter().filter(|(_, label, name, enabled)| {
        *enabled
            && ((!label.is_empty() && label.eq_ignore_ascii_case(trimmed))
                || (!name.is_empty() && name.eq_ignore_ascii_case(trimmed)))
    });
    if let Some((first_id, _, _, _)) = exact_matches.next() {
        if exact_matches.next().is_none() {
            return first_id.clone();
        }
        return trimmed.to_string();
    }
    let norm = normalize_project_key(trimmed);
    if !norm.is_empty() {
        let mut norm_matches = nodes.iter().filter(|(_, label, name, enabled)| {
            *enabled
                && ((!label.is_empty() && normalize_project_key(label) == norm)
                    || (!name.is_empty() && normalize_project_key(name) == norm))
        });
        if let Some((first_id, _, _, _)) = norm_matches.next() {
            if norm_matches.next().is_none() {
                return first_id.clone();
            }
        }
    }
    if trimmed.len() >= 8 {
        let lower = trimmed.to_ascii_lowercase();
        let mut pref_matches = nodes
            .iter()
            .filter(|(id, _, _, enabled)| *enabled && id.to_ascii_lowercase().starts_with(&lower));
        if let Some((first_id, _, _, _)) = pref_matches.next() {
            if pref_matches.next().is_none() {
                return first_id.clone();
            }
        }
    }
    trimmed.to_string()
}

fn node_label_for(nodes: &[(String, String, String, bool)], conn_id: &str) -> String {
    if let Some((_, label, name, _)) = nodes.iter().find(|(id, _, _, _)| id == conn_id) {
        if !label.is_empty() {
            return label.clone();
        }
        if !name.is_empty() {
            return name.clone();
        }
    }
    if conn_id == "local" {
        return "local".to_string();
    }
    conn_id.chars().take(12).collect()
}

/// Resolves a connection ID (including 64-char hex node IDs) into a friendly display label
/// such as `"DevNode"`, `"GpuPc"`, or `"local"`.
pub fn display_node_label(data_dir: &Path, conn_id: &str) -> String {
    let trimmed = conn_id.trim();
    if trimmed.is_empty() {
        return "auto".to_string();
    }
    if trimmed.eq_ignore_ascii_case("local") {
        return "local".to_string();
    }
    let nodes = load_node_label_map(data_dir);
    node_label_for(&nodes, trimmed)
}

fn collect_cached_session_workspaces(data_dir: &Path) -> HashMap<(String, String), String> {
    let mut map = HashMap::new();
    let Ok(entries) = std::fs::read_dir(data_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        if !name.starts_with("remote-page-") || !name.ends_with(".json") {
            continue;
        }
        let Ok(raw) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        let pg = &v["page"];
        let cid = pg["address"]["connection_id"]
            .as_str()
            .map(str::trim)
            .unwrap_or("");
        let sid = pg["address"]["session_id"]
            .as_str()
            .map(str::trim)
            .unwrap_or("");
        let ws = pg["workspace"].as_str().map(str::trim).unwrap_or("");
        if !cid.is_empty() && !sid.is_empty() && !ws.is_empty() {
            map.insert((cid.to_string(), sid.to_string()), ws.to_string());
        }
    }
    map
}

fn path_matches_project_keys(path_str: &str, keys: &[String]) -> bool {
    for seg in path_str.split(['/', '\\']) {
        let k = normalize_project_key(seg);
        if k.len() >= 3 && keys.iter().any(|pk| pk == &k) {
            return true;
        }
    }
    false
}

/// Builds the live automatic `project -> node / workspace / session / preview` routing table
/// from existing Bob data (`catalog_projects`, `project_session_links`, `orchestration_runs.json`,
/// `remote-page-*.json`, `session_archive`, and `offload_runs`). Zero hardcoding.
pub fn build_project_routes(
    data_dir: &Path,
    catalog_projects: &[(String, String)],
    session_links: &[Value],
) -> Vec<ProjectRouteSummary> {
    let nodes = load_node_label_map(data_dir);
    let cached_ws = collect_cached_session_workspaces(data_dir);
    let orch_runs = crate::orchestrator::OrchestrationStore::open(data_dir)
        .map(|s| s.list_runs(None))
        .unwrap_or_default();
    let archives = crate::session_archive::list_archives(data_dir, None, None, None);
    let offloads = list_offload_manifests(data_dir, 50);

    let mut links_by_proj: HashMap<String, Vec<&Value>> = HashMap::new();
    for link in session_links {
        if let Some(pid) = link["project_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            links_by_proj.entry(pid.to_string()).or_default().push(link);
        }
    }

    let mut routes: Vec<ProjectRouteSummary> = Vec::new();
    for (pid, title) in catalog_projects {
        if pid.starts_with("direct-project:") || pid == "__bob_test_archive__" {
            continue;
        }
        let mut keys = Vec::new();
        let pk_id = normalize_project_key(pid);
        let pk_title = normalize_project_key(title);
        if !pk_id.is_empty() {
            keys.push(pk_id);
        }
        if !pk_title.is_empty() && !keys.contains(&pk_title) {
            keys.push(pk_title);
        }

        let mut primary_connection_id: Option<String> = None;
        let mut latest_session_id: Option<String> = None;
        let mut latest_harness: Option<String> = None;
        let mut latest_updated_at: i64 = 0;
        let mut workspace_path: Option<String> = None;
        let mut last_preview_workspace: Option<String> = None;
        let mut node_ids_seen: Vec<String> = Vec::new();
        let mut session_count = 0usize;

        if let Some(plinks) = links_by_proj.get(pid) {
            session_count = plinks.len();
            let mut sorted: Vec<&Value> = plinks.clone();
            sorted.sort_by(|a, b| {
                let ta = a["updated_at"].as_i64().unwrap_or(0);
                let tb = b["updated_at"].as_i64().unwrap_or(0);
                tb.cmp(&ta)
            });
            for link in &sorted {
                let cid = link["connection_id"].as_str().unwrap_or("").trim();
                if !cid.is_empty() && !node_ids_seen.iter().any(|x| x == cid) {
                    node_ids_seen.push(cid.to_string());
                }
            }
            if let Some(top) = sorted.first() {
                let cid = top["connection_id"].as_str().unwrap_or("").trim();
                if !cid.is_empty() {
                    primary_connection_id = Some(cid.to_string());
                }
                latest_session_id = top["session_id"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                latest_harness = top["harness"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                latest_updated_at = top["updated_at"].as_i64().unwrap_or(0);
                // Bind workspace strictly to the SAME connection_id + session_id tuple
                if let (Some(p_cid), Some(p_sid)) =
                    (primary_connection_id.as_deref(), latest_session_id.as_deref())
                {
                    if let Some(ws) = cached_ws.get(&(p_cid.to_string(), p_sid.to_string())) {
                        workspace_path = Some(ws.clone());
                    }
                }
            }
        }

        for run in &orch_runs {
            // Never override an explicit project_id on a run via workspace-segment matching
            let matches_proj = if let Some(rp) = run.project_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                rp == pid || (!keys.is_empty() && keys.contains(&normalize_project_key(rp)))
            } else {
                !run.workspace.is_empty() && path_matches_project_keys(&run.workspace, &keys)
            };
            if !matches_proj {
                continue;
            }
            if !run.connection_id.is_empty()
                && !node_ids_seen.iter().any(|x| x == &run.connection_id)
            {
                node_ids_seen.push(run.connection_id.clone());
            }
            if run.updated_at >= latest_updated_at && !run.connection_id.is_empty() {
                primary_connection_id = Some(run.connection_id.clone());
                if !run.session_id.is_empty() {
                    latest_session_id = Some(run.session_id.clone());
                }
                if !run.harness.is_empty() {
                    latest_harness = Some(run.harness.clone());
                }
                if !run.workspace.is_empty() {
                    workspace_path = Some(run.workspace.clone());
                }
                latest_updated_at = run.updated_at;
            } else if workspace_path.is_none()
                && !run.workspace.is_empty()
                && primary_connection_id.as_deref() == Some(run.connection_id.as_str())
            {
                workspace_path = Some(run.workspace.clone());
            }
        }

        for arc in &archives {
            let ak = normalize_project_key(arc.project_name.as_deref().unwrap_or(""));
            if ak.is_empty() || !keys.contains(&ak) {
                continue;
            }
            let arc_conn = if !arc.node_name.trim().is_empty() {
                let resolved = resolve_connection_alias(data_dir, &arc.node_name);
                if !resolved.is_empty() { Some(resolved) } else { None }
            } else {
                None
            };
            if primary_connection_id.is_none() {
                if let Some(cid) = arc_conn.clone() {
                    primary_connection_id = Some(cid.clone());
                    if !node_ids_seen.iter().any(|x| x == &cid) {
                        node_ids_seen.push(cid);
                    }
                }
            }
            // Only inherit archive workspace when it matches primary_connection_id
            if workspace_path.is_none()
                && (arc_conn.is_none() || arc_conn.as_deref() == primary_connection_id.as_deref())
            {
                if let Some(ws) = arc.workspace.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    workspace_path = Some(ws.to_string());
                }
            }
        }

        for mf in &offloads {
            let Some(sw) = mf
                .source_workspace
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !path_matches_project_keys(sw, &keys) {
                continue;
            }
            let mf_conn = mf.source_connection_id.trim();
            if primary_connection_id.is_none() && !mf_conn.is_empty() {
                primary_connection_id = Some(mf_conn.to_string());
                if !node_ids_seen.iter().any(|x| x == mf_conn) {
                    node_ids_seen.push(mf_conn.to_string());
                }
            }
            // Bind last_preview_workspace strictly to the SAME source node as primary_connection_id
            if mf.job_type == OffloadJobType::WebglVerify
                && last_preview_workspace.is_none()
                && primary_connection_id.as_deref() == Some(mf_conn)
            {
                last_preview_workspace = Some(sw.to_string());
            }
        }

        let primary_node_label = primary_connection_id
            .as_deref()
            .map(|cid| node_label_for(&nodes, cid));
        let all_node_labels: Vec<String> = node_ids_seen
            .iter()
            .map(|cid| node_label_for(&nodes, cid))
            .collect();
        let multi_node = node_ids_seen.len() > 1;

        routes.push(ProjectRouteSummary {
            project_id: pid.clone(),
            title: title.clone(),
            primary_connection_id,
            primary_node_label,
            all_node_labels,
            multi_node,
            workspace_path,
            latest_session_id,
            latest_harness,
            latest_updated_at,
            last_preview_workspace,
            session_count,
        });
    }

    routes.sort_by(|a, b| {
        let ha = a.primary_connection_id.is_some();
        let hb = b.primary_connection_id.is_some();
        hb.cmp(&ha)
            .then_with(|| b.latest_updated_at.cmp(&a.latest_updated_at))
            .then_with(|| b.session_count.cmp(&a.session_count))
            .then_with(|| a.title.cmp(&b.title))
    });
    routes
}

/// Resolves a project query (exact id, exact title, or normalized key like `"Urban Commons"` /
/// `"urban-commons"`) against precomputed `ProjectRouteSummary` entries.
/// - Exact `project_id` match ALWAYS takes unconditional precedence.
/// - Normalized match selects the unique routed project; rejects ambiguous multi-project collisions
///   by returning `None` so callers ask the user instead of silently picking the wrong destination.
pub fn match_project_route<'a>(
    routes: &'a [ProjectRouteSummary],
    query: &str,
) -> Option<&'a ProjectRouteSummary> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 1. Exact project_id always wins unconditionally
    if let Some(r) = routes.iter().find(|r| r.project_id == trimmed) {
        return Some(r);
    }
    let key = normalize_project_key(trimmed);
    if key.is_empty() {
        return None;
    }
    // 2. Unique session-backed routed match by normalized project_id or title
    //    (prevents empty 0-session stub duplicates from blocking the real active project,
    //     while still rejecting genuine ambiguity between two active session-backed projects)
    let active_routed: Vec<&ProjectRouteSummary> = routes
        .iter()
        .filter(|r| {
            r.session_count > 0
                && r.primary_connection_id.is_some()
                && (normalize_project_key(&r.project_id) == key
                    || normalize_project_key(&r.title) == key)
        })
        .collect();
    if active_routed.len() == 1 {
        return Some(active_routed[0]);
    }
    if active_routed.len() > 1 {
        return None;
    }
    // 3. Unique routed match by normalized project_id or title
    let routed_matches: Vec<&ProjectRouteSummary> = routes
        .iter()
        .filter(|r| {
            r.primary_connection_id.is_some()
                && (normalize_project_key(&r.project_id) == key
                    || normalize_project_key(&r.title) == key)
        })
        .collect();
    if routed_matches.len() == 1 {
        return Some(routed_matches[0]);
    }
    if routed_matches.len() > 1 {
        return None;
    }
    // 3. Unique unrouted match by normalized title/id
    let all_matches: Vec<&ProjectRouteSummary> = routes
        .iter()
        .filter(|r| {
            normalize_project_key(&r.project_id) == key
                || normalize_project_key(&r.title) == key
        })
        .collect();
    if all_matches.len() == 1 {
        Some(all_matches[0])
    } else {
        None
    }
}

/// Downscales an image file on disk to a bounded JPEG (`<= max_width` px, `<= max_bytes`)
/// and returns its standard base64 string for multimodal LLM visual review.
pub fn encode_bounded_jpeg_base64(path: &Path, max_width: u32, max_bytes: usize) -> Option<String> {
    use base64::Engine;
    use image::codecs::jpeg::JpegEncoder;
    use image::imageops::FilterType;
    use std::io::Cursor;

    let img = image::open(path).ok()?;
    let resized = if img.width() > max_width && max_width >= 64 {
        let ratio = (max_width as f64) / (img.width() as f64);
        let new_h = ((img.height() as f64) * ratio).round().max(1.0) as u32;
        img.resize(max_width, new_h, FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    for quality in [78u8, 60u8, 45u8] {
        let mut out = Vec::new();
        let mut cursor = Cursor::new(&mut out);
        let mut enc = JpegEncoder::new_with_quality(&mut cursor, quality);
        if enc
            .encode(&rgb, rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
            .is_ok()
            && !out.is_empty()
            && out.len() <= max_bytes
        {
            return Some(base64::engine::general_purpose::STANDARD.encode(&out));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 3. Stateless Compute Offload Models, Validators & Durable Ledger
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OffloadJobType {
    WebglVerify,
    ColabBatch,
    BlenderRender,
    GodotRun,
}

impl OffloadJobType {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "webgl_verify" | "webgl" | "gpu_verify" => Ok(Self::WebglVerify),
            "colab_batch" | "colab" => Ok(Self::ColabBatch),
            "blender_render" | "blender" => Ok(Self::BlenderRender),
            "godot_run" | "godot" | "godot_verify" => Ok(Self::GodotRun),
            _ => Err("OFFLOAD_JOB_TYPE_UNSUPPORTED"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::WebglVerify => "webgl_verify",
            Self::ColabBatch => "colab_batch",
            Self::BlenderRender => "blender_render",
            Self::GodotRun => "godot_run",
        }
    }
}

pub fn validate_relative_workspace_file(raw: &str) -> Result<String, &'static str> {
    let clean = raw.trim().replace('\\', "/");
    if clean.is_empty()
        || clean.len() > 260
        || clean.starts_with('/')
        || clean.contains([':', '%', '?', '#', '\0'])
        || clean.chars().any(char::is_control)
    {
        return Err("OFFLOAD_ID_INVALID");
    }
    let parts: Vec<&str> = clean.split('/').collect();
    if parts.is_empty() {
        return Err("OFFLOAD_ID_INVALID");
    }
    for (idx, p) in parts.iter().enumerate() {
        if p.is_empty() || *p == "." || *p == ".." {
            return Err("OFFLOAD_ID_INVALID");
        }
        let low = p.to_ascii_lowercase();
        if idx + 1 < parts.len()
            && matches!(
                low.as_str(),
                ".git" | ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker" | "vault" | ".secrets"
            )
        {
            return Err("OFFLOAD_ID_INVALID");
        }
        if idx + 1 == parts.len() && low.starts_with('.') {
            return Err("OFFLOAD_ID_INVALID");
        }
    }
    Ok(parts.join("/"))
}

pub fn validate_godot_res_path(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("res://").unwrap_or(trimmed);
    let rel = validate_relative_workspace_file(stripped)?;
    Ok(format!("res://{rel}"))
}

pub fn sanitize_blender_frames(args: &Value) -> Vec<i32> {
    let mut frames = Vec::new();
    if let Some(arr) = args.get("frames").and_then(Value::as_array) {
        for v in arr.iter().take(MAX_BLENDER_FRAMES) {
            if let Some(n) = v.as_i64() {
                if (0..=100_000).contains(&n) {
                    frames.push(n as i32);
                }
            }
        }
    } else if let Some(spec) = args.get("frames").and_then(Value::as_str) {
        for tok in spec.split(',') {
            let t = tok.trim();
            if t.is_empty() {
                continue;
            }
            if let Some((a, b)) = t.split_once("..").or_else(|| t.split_once('-')) {
                if let (Ok(start), Ok(end)) = (a.trim().parse::<i32>(), b.trim().parse::<i32>()) {
                    let lo = start.clamp(0, 100_000);
                    let hi = end.clamp(lo, 100_000);
                    for f in lo..=hi {
                        if frames.len() >= MAX_BLENDER_FRAMES {
                            break;
                        }
                        frames.push(f);
                    }
                }
            } else if let Ok(n) = t.parse::<i32>() {
                if (0..=100_000).contains(&n) && frames.len() < MAX_BLENDER_FRAMES {
                    frames.push(n);
                }
            }
        }
    }
    frames
}

pub const EMBEDDED_BLENDER_RUNNER_PY: &str = r#"import json, os, pathlib, re, runpy, sys, time
import bpy

cfg_path = os.environ.get("BOB_BLENDER_CFG", "")
cfg = json.loads(pathlib.Path(cfg_path).read_text(encoding="utf-8")) if cfg_path else {}
out_dir = pathlib.Path(cfg["out_dir"]).resolve()
out_dir.mkdir(parents=True, exist_ok=True)
meta_path = pathlib.Path(cfg["meta_path"])
ws_dir = cfg.get("workspace_dir", "")

os.environ["BOB_OUT_DIR"] = str(out_dir)
if ws_dir:
    os.environ["BOB_WORKSPACE_DIR"] = ws_dir

t0 = time.monotonic()
gpu_available_device = None
selected_backend = "CPU"
gpu_init_errors = []
errors = []
frames_rendered = []
mode = (cfg.get("mode") or "render").strip().lower()
hardware_verification_status = "unverified"
is_hardware_gpu = False

def probe_and_enable_cycles_gpu():
    global gpu_available_device, selected_backend
    try:
        prefs = bpy.context.preferences
        addon = prefs.addons.get("cycles")
        if addon is None:
            try:
                import addon_utils
                addon_utils.enable("cycles")
                addon = prefs.addons.get("cycles")
            except Exception as exc:
                gpu_init_errors.append(f"cycles_enable: {exc}")
        if addon is None:
            gpu_init_errors.append("cycles addon unavailable")
            return
        cpref = addon.preferences
        for backend in ("OPTIX", "CUDA", "HIP", "ONEAPI", "METAL"):
            try:
                cpref.compute_device_type = backend
                cpref.get_devices()
                devs = [d for d in cpref.devices if d.type == backend]
                if devs:
                    for d in cpref.devices:
                        d.use = (d.type == backend)
                    gpu_available_device = devs[0].name
                    selected_backend = backend
                    return
            except Exception as exc:
                gpu_init_errors.append(f"{backend}: {exc}")
                continue
    except Exception as exc:
        gpu_init_errors.append(f"cycles_prefs: {exc}")

def resolve_valid_engine(scene, requested):
    valid = [e.identifier for e in scene.render.bl_rna.properties["engine"].enum_items]
    for cls in bpy.types.RenderEngine.__subclasses__():
        bl_id = getattr(cls, "bl_idname", None)
        if bl_id and bl_id not in valid:
            valid.append(bl_id)
    if bpy.context.preferences.addons.get("cycles") is not None and "CYCLES" not in valid:
        valid.append("CYCLES")
    req = (requested or "").strip().upper()
    if not req:
        return None
    if req in valid:
        return req
    if req == "BLENDER_EEVEE" and "BLENDER_EEVEE_NEXT" in valid:
        return "BLENDER_EEVEE_NEXT"
    if req == "BLENDER_EEVEE_NEXT" and "BLENDER_EEVEE" in valid:
        return "BLENDER_EEVEE"
    raise ValueError(f"Unsupported render engine '{req}' for Blender {bpy.app.version_string}; valid={valid}")

def validate_export_path(raw_name):
    name = (raw_name or "scene.glb").strip()
    if not name.lower().endswith(".glb"):
        name += ".glb"
    if "/" in name or "\\" in name or ".." in name or name.startswith("."):
        raise ValueError(f"Invalid export_name: {raw_name!r}")
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", name):
        raise ValueError(f"Invalid export_name characters: {raw_name!r}")
    dest = (out_dir / name).resolve()
    if dest.parent != out_dir:
        raise ValueError(f"export_name escapes output directory: {raw_name!r}")
    return dest

try:
    probe_and_enable_cycles_gpu()
    scene = bpy.context.scene
    resolved_engine = resolve_valid_engine(scene, cfg.get("engine"))
    if resolved_engine:
        scene.render.engine = resolved_engine
    if scene.render.engine == "CYCLES":
        scene.cycles.device = "GPU" if gpu_available_device else "CPU"
        if cfg.get("samples"):
            scene.cycles.samples = int(cfg["samples"])
    if cfg.get("width"):
        scene.render.resolution_x = int(cfg["width"])
    if cfg.get("height"):
        scene.render.resolution_y = int(cfg["height"])
    scene.render.resolution_percentage = 100
    cam_name = (cfg.get("camera") or "").strip()
    if cam_name and cam_name in bpy.data.objects:
        scene.camera = bpy.data.objects[cam_name]

    script_file = (cfg.get("script_file") or "").strip()
    if script_file:
        script_args = [str(x) for x in (cfg.get("script_args") or [])]
        sys.argv = [script_file] + script_args
        runpy.run_path(script_file, run_name="__main__")

    scene = bpy.context.scene
    if mode == "export_glb":
        dest = validate_export_path(cfg.get("export_name") or "scene.glb")
        bpy.ops.export_scene.gltf(filepath=str(dest), export_format="GLB")
    elif mode == "render":
        req_frames = [int(f) for f in (cfg.get("frames") or [])]
        existing_imgs = [p for p in out_dir.iterdir() if p.is_file() and p.suffix.lower() in (".png", ".jpg", ".jpeg", ".webp")]
        if not req_frames and not existing_imgs:
            req_frames = [int(scene.frame_current)]
        scene.render.image_settings.file_format = "PNG"
        for fnum in req_frames:
            scene.frame_set(fnum)
            scene.render.filepath = str(out_dir / f"frame_{fnum:04d}.png")
            bpy.ops.render.render(write_still=True)
            frames_rendered.append(fnum)
except Exception as exc:
    errors.append(f"exec: {exc}")
    raise
finally:
    final_scene = getattr(bpy.context, "scene", None)
    active_engine = getattr(getattr(final_scene, "render", None), "engine", "") if final_scene else ""
    active_cycles_device = getattr(getattr(final_scene, "cycles", None), "device", "") if (final_scene and active_engine == "CYCLES") else ""
    active_gpu_enabled = False
    try:
        addon = bpy.context.preferences.addons.get("cycles")
        if addon is not None and selected_backend != "CPU":
            cpref = addon.preferences
            active_gpu_enabled = any(d.use and d.type == selected_backend for d in cpref.devices)
    except Exception:
        active_gpu_enabled = False

    output_imgs = [p.name for p in out_dir.iterdir() if p.is_file() and p.suffix.lower() in (".png", ".jpg", ".jpeg", ".webp")]
    if mode == "export_glb":
        is_hardware_gpu = False
        hardware_verification_status = "unverified_export"
    elif mode == "script":
        is_hardware_gpu = False
        hardware_verification_status = "unverified_script"
    elif active_engine == "CYCLES":
        if active_cycles_device == "GPU" and gpu_available_device and active_gpu_enabled and bool(frames_rendered):
            is_hardware_gpu = True
            hardware_verification_status = "verified_cycles_gpu"
        elif active_cycles_device == "CPU" or not gpu_available_device:
            is_hardware_gpu = False
            selected_backend = "CPU"
            hardware_verification_status = "cpu"
        else:
            is_hardware_gpu = False
            hardware_verification_status = "unverified_no_render_output"
    else:
        is_hardware_gpu = False
        hardware_verification_status = "unverified_non_cycles"

    meta = {
        "blender_version": bpy.app.version_string,
        "engine": active_engine,
        "cycles_device": active_cycles_device,
        "gpu_available_device": gpu_available_device,
        "gpu_device": gpu_available_device if is_hardware_gpu else None,
        "compute_backend": selected_backend if is_hardware_gpu else ("CPU" if active_engine == "CYCLES" else "UNVERIFIED"),
        "is_hardware_gpu": is_hardware_gpu,
        "hardware_verification_status": hardware_verification_status,
        "frames_rendered": frames_rendered,
        "output_images": output_imgs,
        "render_ms": int((time.monotonic() - t0) * 1000),
        "gpu_init_errors": gpu_init_errors[:8],
        "errors": errors,
    }
    meta_path.write_text(json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
"#;

pub const EMBEDDED_GODOT_PROBE_GD: &str = r#"extends SceneTree

var _out_dir: String = ""
var _scene_path: String = ""
var _warmup_frames: int = 20
var _sample_frames: int = 60
var _capture_count: int = 1
var _headless: bool = false
var _frame_idx: int = 0
var _last_usec: int = 0
var _dts: Array = []
var _captures_attempted: int = 0
var _captures_saved: int = 0
var _capture_requested: bool = false
var _post_draw_connected: bool = false
var _finished: bool = false
var _errors: Array = []
var _started_usec: int = 0

func _initialize() -> void:
	_started_usec = Time.get_ticks_usec()
	_out_dir = OS.get_environment("BOB_OUT_DIR")
	_scene_path = OS.get_environment("BOB_GODOT_SCENE")
	_warmup_frames = clampi(int(OS.get_environment("BOB_GODOT_WARMUP_FRAMES")), 2, 120)
	_sample_frames = clampi(int(OS.get_environment("BOB_GODOT_SAMPLE_FRAMES")), 5, 240)
	_capture_count = clampi(int(OS.get_environment("BOB_GODOT_CAPTURE_COUNT")), 0, 8)
	_headless = DisplayServer.get_name().to_lower() == "headless"

	if _scene_path == "":
		_scene_path = str(ProjectSettings.get_setting("application/run/main_scene", ""))
	if _scene_path == "":
		_errors.append("No main_scene or scene parameter provided")
		_finish_and_quit(1)
		return

	var packed = load(_scene_path)
	if packed == null or not (packed is PackedScene):
		_errors.append("Failed to load scene: " + _scene_path)
		_finish_and_quit(1)
		return

	var inst = packed.instantiate()
	if inst == null:
		_errors.append("Failed to instantiate scene: " + _scene_path)
		_finish_and_quit(1)
		return

	root.add_child(inst)
	current_scene = inst
	if not _headless and _capture_count > 0:
		RenderingServer.frame_post_draw.connect(_on_frame_post_draw)
		_post_draw_connected = true
	_last_usec = Time.get_ticks_usec()

func _on_frame_post_draw() -> void:
	if not _capture_requested or _finished:
		return
	_capture_requested = false
	_captures_attempted += 1
	var tex = root.get_texture()
	if tex == null:
		_errors.append("viewport texture unavailable on post-draw capture")
		return
	var img = tex.get_image()
	if img == null or img.is_empty():
		_errors.append("viewport image empty on post-draw capture")
		return
	var next_slot := _captures_saved + 1
	var fname := "%s/godot_frame_%02d.png" % [_out_dir, next_slot]
	var err := img.save_png(fname)
	if err == OK:
		_captures_saved = next_slot
	else:
		_errors.append("save_png error: " + str(err))

func _process(_delta: float) -> bool:
	if _finished:
		return true
	var now_usec := Time.get_ticks_usec()
	var dt_ms := float(now_usec - _last_usec) / 1000.0
	_last_usec = now_usec
	_frame_idx += 1

	if _frame_idx > _warmup_frames and _frame_idx <= (_warmup_frames + _sample_frames):
		if dt_ms > 0.0:
			_dts.append(dt_ms)
		if not _headless and _capture_count > 0 and not _capture_requested:
			var step := maxi(1, int(_sample_frames / _capture_count))
			var sample_pos := _frame_idx - _warmup_frames
			if _captures_saved < _capture_count and _captures_attempted < (_capture_count + 2) and (sample_pos == 1 or sample_pos % step == 0):
				_capture_requested = true

	if _frame_idx >= (_warmup_frames + _sample_frames):
		if _capture_requested and _frame_idx <= (_warmup_frames + _sample_frames + 3):
			return false
		var exit_code := 0
		if not _headless and _capture_count > 0 and _captures_saved < _capture_count:
			_errors.append("Requested %d captures but only saved %d" % [_capture_count, _captures_saved])
			exit_code = 2
		_finish_and_quit(exit_code)
		return true
	return false

func _finish_and_quit(code: int) -> void:
	if _finished:
		return
	_finished = true
	if _post_draw_connected and RenderingServer.frame_post_draw.is_connected(_on_frame_post_draw):
		RenderingServer.frame_post_draw.disconnect(_on_frame_post_draw)
		_post_draw_connected = false
	var total_ms := 0.0
	for d in _dts:
		total_ms += float(d)
	var avg_ms := (total_ms / float(_dts.size())) if _dts.size() > 0 else 0.0
	var fps := (1000.0 / avg_ms) if avg_ms > 0.0 else 0.0
	var sorted := _dts.duplicate()
	sorted.sort()
	var p95_ms := float(sorted[mini(sorted.size() - 1, int(floor(float(sorted.size()) * 0.95)))]) if sorted.size() > 0 else 0.0
	var low1_ms := float(sorted[mini(sorted.size() - 1, int(floor(float(sorted.size()) * 0.99)))]) if sorted.size() > 0 else 0.0
	var low1_fps := (1000.0 / low1_ms) if low1_ms > 0.0 else 0.0
	var adapter := RenderingServer.get_video_adapter_name()
	var vendor := RenderingServer.get_video_adapter_vendor()
	var vinfo := Engine.get_version_info()
	var visual_verified := (not _headless) and (_capture_count == 0 or _captures_saved >= _capture_count)
	var metrics := {
		"scene": _scene_path,
		"godot_version": str(vinfo.get("string", "")),
		"display_driver": DisplayServer.get_name(),
		"video_adapter": adapter,
		"video_vendor": vendor,
		"headless": _headless,
		"frames_sampled": _dts.size(),
		"captures_requested": _capture_count,
		"captures_attempted": _captures_attempted,
		"captures_saved": _captures_saved,
		"visual_verified": visual_verified,
		"avg_frame_ms": snapped(avg_ms, 0.01),
		"p95_frame_ms": snapped(p95_ms, 0.01),
		"fps": snapped(fps, 0.01),
		"low_1pct_fps": snapped(low1_fps, 0.01),
		"duration_ms": int((Time.get_ticks_usec() - _started_usec) / 1000),
		"errors": _errors,
	}
	if _out_dir != "":
		var f := FileAccess.open(_out_dir + "/_bob_godot_metrics.json", FileAccess.WRITE)
		if f != null:
			f.store_string(JSON.stringify(metrics, "  "))
			f.close()
	quit(code)
"#;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebglViewSpec {
    pub name: String,
    #[serde(default)]
    pub hash_or_query: String,
    #[serde(default = "default_warmup_ms")]
    pub warmup_ms: u64,
    #[serde(default = "default_sample_ms")]
    pub sample_ms: u64,
    #[serde(default = "default_true")]
    pub capture_screenshot: bool,
    #[serde(default)]
    pub capture_frames: u32,
}

fn default_warmup_ms() -> u64 {
    1500
}
fn default_sample_ms() -> u64 {
    3000
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OffloadArtifact {
    pub label: String,
    pub kind: String, // "image" | "video" | "file"
    pub filename: String,
    pub mime: String,
    pub size_bytes: u64,
    pub media_url: String,
    pub run_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OffloadManifest {
    pub run_id: String,
    pub job_type: OffloadJobType,
    pub status: String, // "running" | "completed" | "completed_fallback" | "failed"
    pub source_connection_id: String,
    pub source_workspace: Option<String>,
    pub target_connection_id: String,
    pub executor_node: String,
    pub gpu_used: Option<String>,
    pub is_hardware_gpu: bool,
    pub fallback_used: bool,
    pub fps_valid: bool,
    pub started_at: i64,
    pub finished_at: i64,
    pub duration_ms: i64,
    pub metrics: Value,
    pub artifacts: Vec<OffloadArtifact>,
    pub cleaned_up: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colab_receipt: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn validate_safe_id(raw: &str) -> Result<&str, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return Err("OFFLOAD_ID_INVALID");
    }
    let mut chars = trimmed.chars();
    let first = chars.next().ok_or("OFFLOAD_ID_INVALID")?;
    if !first.is_ascii_alphanumeric() {
        return Err("OFFLOAD_ID_INVALID");
    }
    if trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("OFFLOAD_ID_INVALID");
    }
    Ok(trimmed)
}

/// Strictly validates an internal Bob preview capability URL:
/// - `http://` only
/// - Loopback (`127.0.0.1`) or Tailscale CGNAT (`100.64.0.0/10`) IPv4 with explicit port >= 1024
/// - Exact 32-hex nonce path prefix (`/<32hex>/`) proving a Bob preview capability
pub fn validate_internal_preview_url(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err("OFFLOAD_PREVIEW_URL_INVALID");
    }
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or("OFFLOAD_PREVIEW_URL_SCHEME_FORBIDDEN")?;
    if rest.contains('@')
        || rest.contains('\\')
        || rest.contains('?')
        || rest.contains('#')
        || rest.chars().any(char::is_control)
    {
        return Err("OFFLOAD_PREVIEW_URL_INVALID");
    }
    let (authority, path_rest) = rest.split_once('/').ok_or("OFFLOAD_PREVIEW_URL_INVALID")?;
    let (host, port_str) = authority
        .split_once(':')
        .ok_or("OFFLOAD_PREVIEW_URL_INVALID")?;
    let port = port_str
        .parse::<u16>()
        .map_err(|_| "OFFLOAD_PREVIEW_URL_INVALID")?;
    if port < 1024 {
        return Err("OFFLOAD_PREVIEW_URL_HOST_FORBIDDEN");
    }
    let ip = host
        .parse::<std::net::Ipv4Addr>()
        .map_err(|_| "OFFLOAD_PREVIEW_URL_HOST_FORBIDDEN")?;
    let [a, b, _, _] = ip.octets();
    let allowed = a == 127 || (a == 100 && (64..=127).contains(&b));
    if !allowed {
        return Err("OFFLOAD_PREVIEW_URL_HOST_FORBIDDEN");
    }
    let nonce = path_rest.trim_end_matches('/');
    if nonce.len() != 32 || !nonce.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("OFFLOAD_PREVIEW_URL_INVALID");
    }
    Ok(format!("http://{ip}:{port}/{nonce}/"))
}

pub fn validate_colab_script(script: &str) -> Result<(), &'static str> {
    if script.trim().is_empty() {
        return Err("OFFLOAD_SCRIPT_REQUIRED");
    }
    if script.len() > MAX_COLAB_SCRIPT_BYTES {
        return Err("OFFLOAD_SCRIPT_TOO_LARGE");
    }
    Ok(())
}

pub fn validate_colab_gpu_tier(raw: &str) -> Result<String, &'static str> {
    let tier = raw.trim().to_ascii_uppercase();
    if VALID_COLAB_GPU_TIERS.contains(&tier.as_str()) {
        Ok(tier)
    } else {
        Err("OFFLOAD_GPU_TIER_INVALID")
    }
}

pub fn sanitize_webgl_views(args: &Value) -> Vec<WebglViewSpec> {
    let mut out = Vec::new();
    let mut remaining_frames = MAX_TOTAL_CAPTURE_FRAMES;
    if let Some(arr) = args.get("views").and_then(Value::as_array) {
        for (idx, item) in arr.iter().take(MAX_OFFLOAD_VIEWS).enumerate() {
            let raw_name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let clean_name: String = raw_name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(40)
                .collect();
            let name = if clean_name.is_empty() {
                format!("view-{}", idx + 1)
            } else {
                clean_name
            };
            let hash_or_query = item
                .get("hash_or_query")
                .or_else(|| item.get("hashOrQuery"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .chars()
                .take(160)
                .collect::<String>();
            let warmup_ms = item
                .get("warmup_ms")
                .or_else(|| item.get("warmupMs"))
                .and_then(Value::as_u64)
                .unwrap_or(1500)
                .clamp(200, 15_000);
            let sample_ms = item
                .get("sample_ms")
                .or_else(|| item.get("sampleMs"))
                .and_then(Value::as_u64)
                .unwrap_or(3000)
                .clamp(500, 15_000);
            let capture_screenshot = item
                .get("capture_screenshot")
                .or_else(|| item.get("captureScreenshot"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let req_frames = item
                .get("capture_frames")
                .or_else(|| item.get("captureFrames"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            let capture_frames = req_frames.min(remaining_frames);
            remaining_frames = remaining_frames.saturating_sub(capture_frames);
            out.push(WebglViewSpec {
                name,
                hash_or_query,
                warmup_ms,
                sample_ms,
                capture_screenshot,
                capture_frames,
            });
        }
    }
    if out.is_empty() {
        out.push(WebglViewSpec {
            name: "default".to_string(),
            hash_or_query: String::new(),
            warmup_ms: 1500,
            sample_ms: 3000,
            capture_screenshot: true,
            capture_frames: 16,
        });
    }
    out
}

pub fn offload_runs_root(data_dir: &Path) -> PathBuf {
    data_dir.join("offload_runs")
}

pub fn offload_run_dir(data_dir: &Path, run_id: &str) -> Result<PathBuf, &'static str> {
    let clean = validate_safe_id(run_id)?;
    Ok(offload_runs_root(data_dir).join(clean))
}

pub fn save_offload_manifest(
    data_dir: &Path,
    manifest: &OffloadManifest,
) -> Result<PathBuf, &'static str> {
    let lock = offload_lock_for(data_dir);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let run_dir = offload_run_dir(data_dir, &manifest.run_id)?;
    std::fs::create_dir_all(&run_dir).map_err(|_| "OFFLOAD_STORE_IO_FAILED")?;
    let manifest_path = run_dir.join("manifest.json");
    let seq = OFFLOAD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = run_dir.join(format!("manifest.json.tmp.{seq}"));
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|_| "OFFLOAD_SERIALIZE_FAILED")?;
    {
        let mut f = std::fs::File::create(&tmp_path).map_err(|_| "OFFLOAD_STORE_IO_FAILED")?;
        f.write_all(&bytes).map_err(|_| "OFFLOAD_STORE_IO_FAILED")?;
        let _ = f.sync_all();
    }
    std::fs::rename(&tmp_path, &manifest_path).map_err(|_| "OFFLOAD_STORE_IO_FAILED")?;
    Ok(manifest_path)
}

pub fn load_offload_manifest(
    data_dir: &Path,
    run_id: &str,
) -> Result<OffloadManifest, &'static str> {
    let run_dir = offload_run_dir(data_dir, run_id)?;
    let raw = std::fs::read(run_dir.join("manifest.json")).map_err(|_| "OFFLOAD_RUN_NOT_FOUND")?;
    serde_json::from_slice(&raw).map_err(|_| "OFFLOAD_MANIFEST_CORRUPT")
}

pub fn list_offload_manifests(data_dir: &Path, limit: usize) -> Vec<OffloadManifest> {
    let root = offload_runs_root(data_dir);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut manifests = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path().join("manifest.json");
        if let Ok(raw) = std::fs::read(&p) {
            if let Ok(m) = serde_json::from_slice::<OffloadManifest>(&raw) {
                manifests.push(m);
            }
        }
    }
    manifests.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    manifests.truncate(limit.clamp(1, 50));
    manifests
}

/// Builds a rich `StructuredCard` with inline image/video deliverables and objective metrics
/// that `<ActionCard />` can render natively in the main Bob conversation window.
pub fn build_offload_review_card(manifest: &OffloadManifest) -> StructuredCard {
    let gpu_label = manifest
        .gpu_used
        .clone()
        .unwrap_or_else(|| "CPU / Software".to_string());
    let status_label = match manifest.status.as_str() {
        "running" => "running",
        "completed" | "completed_fallback" => "completed",
        _ => "failed",
    };
    let mut fields = vec![
        CardField {
            label: "Executor".to_string(),
            value: if manifest.fallback_used {
                format!("{} (fallback)", manifest.executor_node)
            } else {
                manifest.executor_node.clone()
            },
        },
        CardField {
            label: "GPU".to_string(),
            value: if manifest.status == "running" {
                "Detecting...".to_string()
            } else if manifest.fps_valid {
                gpu_label
            } else {
                format!("{gpu_label} (FPS unverified/fallback)")
            },
        },
        CardField {
            label: "Duration".to_string(),
            value: format!("{:.1}s", (manifest.duration_ms as f64) / 1000.0),
        },
    ];

    if let Some(views) = manifest.metrics.get("views").and_then(Value::as_array) {
        for v in views.iter().take(4) {
            let name = v.get("name").and_then(Value::as_str).unwrap_or("view");
            let fps = v.get("fps").and_then(Value::as_f64).unwrap_or(0.0);
            let errs = v.get("error_count").and_then(Value::as_u64).unwrap_or(0);
            fields.push(CardField {
                label: format!("View: {name}"),
                value: format!("{fps:.1} FPS · {errs} errors"),
            });
        }
    }

    let card_artifacts: Vec<Value> = manifest
        .artifacts
        .iter()
        .map(|a| {
            json!({
                "label": a.label,
                "kind": a.kind,
                "path_or_url": a.media_url,
                "filename": a.filename,
                "mime": a.mime,
                "offload_run_id": a.run_id,
                "connection_id": "local",
                "session_id": "",
            })
        })
        .collect();

    let summary = if manifest.status == "running" {
        format!(
            "Offload {} is running on {}...",
            manifest.job_type.label(),
            manifest.executor_node
        )
    } else if let Some(err) = manifest.error.as_deref() {
        format!("Offload {} failed: {err}", manifest.job_type.label())
    } else if manifest.fallback_used {
        format!(
            "Offload {} finished with fallback on {} ({} artifacts).",
            manifest.job_type.label(),
            manifest.executor_node,
            manifest.artifacts.len()
        )
    } else {
        format!(
            "Offload {} completed on {} ({} artifacts).",
            manifest.job_type.label(),
            manifest.executor_node,
            manifest.artifacts.len()
        )
    };

    let detail = json!({
        "run_id": manifest.run_id,
        "job_type": manifest.job_type.label(),
        "executor_node": manifest.executor_node,
        "gpu_used": manifest.gpu_used,
        "is_hardware_gpu": manifest.is_hardware_gpu,
        "fallback_used": manifest.fallback_used,
        "fps_valid": manifest.fps_valid,
        "cleaned_up": manifest.cleaned_up,
        "metrics": manifest.metrics,
        "artifacts": card_artifacts,
        "can_continue": false,
        "can_accept": false,
    });

    StructuredCard {
        id: format!("offload-card-{}", manifest.run_id),
        kind: "offload_result".to_string(),
        icon: Some("spark".to_string()),
        title: format!(
            "Compute Offload · {}",
            match manifest.job_type {
                OffloadJobType::WebglVerify => "WebGL GPU Verification",
                OffloadJobType::ColabBatch => "Colab Batch GPU",
                OffloadJobType::BlenderRender => "Blender GPU Render",
                OffloadJobType::GodotRun => "Godot Engine Run & Verify",
            }
        ),
        summary,
        risk_level: ActionRiskLevel::ReadOnly,
        fields,
        items: Vec::new(),
        status: Some(status_label.to_string()),
        technical_detail: Some(detail.to_string()),
    }
}

// ---------------------------------------------------------------------------
// 4. Embedded Zero-Dependency Python 3 Stdlib CDP WebGL Verifier
// ---------------------------------------------------------------------------

pub const EMBEDDED_WEBGL_VERIFY_PY: &str = r#"import base64
import json
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request

MAX_WS_MESSAGE_BYTES = 16 * 1024 * 1024
MAX_CAPTURED_EVENTS = 200
MAX_AGGREGATE_B64_BYTES = 10 * 1024 * 1024


class MinimalWsClient:
    """Zero-dependency RFC 6455 text WebSocket client with monotonic deadlines and Fetch isolation."""

    def __init__(self, ws_url, allowed_prefix, timeout=30.0):
        parsed = urllib.parse.urlparse(ws_url)
        host = parsed.hostname or "127.0.0.1"
        port = parsed.port or 80
        path = parsed.path or "/"
        if parsed.query:
            path += "?" + parsed.query
        self.allowed_prefix = allowed_prefix
        self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(timeout)
        key = base64.b64encode(os.urandom(16)).decode("ascii")
        req = (
            f"GET {path} HTTP/1.1\r\n"
            f"Host: {host}:{port}\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n\r\n"
        )
        self.sock.sendall(req.encode("ascii"))
        buf = b""
        deadline = time.monotonic() + timeout
        while b"\r\n\r\n" not in buf:
            rem = deadline - time.monotonic()
            if rem <= 0:
                raise RuntimeError("CDP_WS_HANDSHAKE_TIMEOUT")
            self.sock.settimeout(min(5.0, rem))
            chunk = self.sock.recv(4096)
            if not chunk:
                raise RuntimeError("CDP_WS_HANDSHAKE_EOF")
            buf += chunk
        header_end = buf.index(b"\r\n\r\n") + 4
        head = buf[:header_end].decode("iso-8859-1", errors="replace")
        if " 101 " not in head.splitlines()[0]:
            raise RuntimeError(f"CDP_WS_HANDSHAKE_FAILED: {head.splitlines()[0]}")
        self._buf = bytearray(buf[header_end:])
        self._next_id = 1
        self.events = []
        self.blocked_requests = 0

    def _read_exact(self, n, deadline):
        while len(self._buf) < n:
            rem = deadline - time.monotonic()
            if rem <= 0:
                raise RuntimeError("CDP_CALL_TIMEOUT")
            self.sock.settimeout(min(5.0, rem))
            try:
                chunk = self.sock.recv(65536)
            except (socket.timeout, TimeoutError):
                continue
            if not chunk:
                raise RuntimeError("CDP_WS_EOF")
            self._buf.extend(chunk)
        out = bytes(self._buf[:n])
        del self._buf[:n]
        return out

    def _send_frame(self, payload_bytes, opcode=0x1):
        mask = os.urandom(4)
        length = len(payload_bytes)
        header = bytearray([0x80 | opcode])
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header.extend(struct.pack("!H", length))
        else:
            header.append(0x80 | 127)
            header.extend(struct.pack("!Q", length))
        header.extend(mask)
        masked = bytes(b ^ mask[i & 3] for i, b in enumerate(payload_bytes))
        self.sock.sendall(bytes(header) + masked)

    def _recv_message(self, deadline):
        chunks = []
        total = 0
        while True:
            b1, b2 = self._read_exact(2, deadline)
            frame_deadline = max(deadline, time.monotonic() + 10.0)
            fin = (b1 & 0x80) != 0
            opcode = b1 & 0x0F
            masked = (b2 & 0x80) != 0
            length = b2 & 0x7F
            if length == 126:
                length = struct.unpack("!H", self._read_exact(2, frame_deadline))[0]
            elif length == 127:
                length = struct.unpack("!Q", self._read_exact(8, frame_deadline))[0]
            if length > MAX_WS_MESSAGE_BYTES or total + length > MAX_WS_MESSAGE_BYTES:
                raise RuntimeError("CDP_WS_MESSAGE_TOO_LARGE")
            mask_key = self._read_exact(4, frame_deadline) if masked else None
            data = self._read_exact(length, frame_deadline) if length else b""
            if mask_key:
                data = bytes(b ^ mask_key[i & 3] for i, b in enumerate(data))
            if opcode == 0x8:
                raise RuntimeError("CDP_WS_CLOSED")
            if opcode == 0x9:
                self._send_frame(data, opcode=0xA)
                continue
            if opcode == 0xA:
                continue
            chunks.append(data)
            total += len(data)
            if fin:
                return b"".join(chunks).decode("utf-8", errors="replace")

    def _handle_event(self, obj):
        method = obj.get("method")
        if method == "Fetch.requestPaused":
            params = obj.get("params") or {}
            req_id = params.get("requestId")
            url = str((params.get("request") or {}).get("url") or "")
            parsed_allowed = urllib.parse.urlparse(self.allowed_prefix)
            same_origin = f"{parsed_allowed.scheme}://{parsed_allowed.netloc}"
            allowed = (
                url.startswith(self.allowed_prefix)
                or url.startswith("data:")
                or url.startswith("blob:")
                or url == "about:blank"
            )
            if req_id:
                reply_id = self._next_id
                self._next_id += 1
                if allowed:
                    msg = {"id": reply_id, "method": "Fetch.continueRequest", "params": {"requestId": req_id}}
                elif url == f"{same_origin}/favicon.ico":
                    msg = {
                        "id": reply_id,
                        "method": "Fetch.fulfillRequest",
                        "params": {"requestId": req_id, "responseCode": 204, "responseHeaders": []},
                    }
                else:
                    self.blocked_requests += 1
                    msg = {
                        "id": reply_id,
                        "method": "Fetch.failRequest",
                        "params": {"requestId": req_id, "errorReason": "BlockedByClient"},
                    }
                self._send_frame(json.dumps(msg).encode("utf-8"))
            return
        if method in ("Runtime.exceptionThrown", "Runtime.consoleAPICalled", "Network.responseReceived"):
            if len(self.events) >= MAX_CAPTURED_EVENTS:
                self.events.pop(0)
            self.events.append(obj)

    def drain(self, duration_sec):
        end = time.monotonic() + max(0.05, duration_sec)
        while True:
            rem = end - time.monotonic()
            if rem <= 0:
                break
            try:
                raw = self._recv_message(time.monotonic() + min(0.15, rem))
                obj = json.loads(raw)
                if "method" in obj:
                    self._handle_event(obj)
            except (socket.timeout, TimeoutError, RuntimeError) as exc:
                if "CDP_CALL_TIMEOUT" in str(exc) or isinstance(exc, (socket.timeout, TimeoutError)):
                    continue
                raise

    def call(self, method, params=None, timeout=30.0):
        deadline = time.monotonic() + timeout
        req_id = self._next_id
        self._next_id += 1
        msg = {"id": req_id, "method": method}
        if params:
            msg["params"] = params
        self._send_frame(json.dumps(msg).encode("utf-8"))
        while True:
            raw = self._recv_message(deadline)
            obj = json.loads(raw)
            if obj.get("id") == req_id:
                if "error" in obj:
                    raise RuntimeError(f"CDP_ERROR:{method}:{obj['error']}")
                return obj.get("result", {})
            if "method" in obj:
                self._handle_event(obj)

    def close(self):
        try:
            self.sock.close()
        except Exception:
            pass


def find_browser():
    if os.name == "nt":
        cands = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ]
    else:
        cands = [
            "/usr/bin/google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
            "/usr/bin/microsoft-edge",
        ]
    for p in cands:
        if os.path.isfile(p):
            return p
    for name in ("msedge", "google-chrome", "chromium", "chromium-browser"):
        found = shutil.which(name)
        if found:
            return found
    return None


def pick_free_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_cdp_target(port, timeout=20.0):
    deadline = time.monotonic() + timeout
    url = f"http://127.0.0.1:{port}/json/list"
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=2.0) as resp:
                data = json.loads(resp.read().decode("utf-8"))
                for item in data:
                    if item.get("type") == "page" and item.get("webSocketDebuggerUrl"):
                        return item["webSocketDebuggerUrl"]
        except Exception:
            pass
        time.sleep(0.2)
    raise RuntimeError("CDP_BROWSER_START_TIMEOUT")


def classify_hardware_gpu(gpu_renderer, software_fallback):
    if software_fallback:
        return False
    low = (gpu_renderer or "").strip().lower()
    if not low or low == "unknown":
        return False
    bad_tokens = ("swiftshader", "llvmpipe", "software", "no-webgl", "probe-error", "basic render driver", "subzero")
    if any(tok in low for tok in bad_tokens):
        return False
    hw_tokens = ("nvidia", "geforce", "gtx", "rtx", "quadro", "tesla", "amd", "radeon", "intel", "apple", "adreno", "mali", "direct3d", "d3d11", "vulkan", "metal")
    return any(tok in low for tok in hw_tokens)


def kill_process_tree(proc):
    if proc is None:
        return
    try:
        if os.name == "nt":
            subprocess.run(
                ["taskkill", "/F", "/T", "/PID", str(proc.pid)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=5,
            )
        else:
            proc.terminate()
            try:
                proc.wait(timeout=4)
            except Exception:
                proc.kill()
                proc.wait(timeout=3)
    except Exception:
        try:
            proc.kill()
        except Exception:
            pass


def run_job(spec):
    browser = find_browser()
    if not browser:
        raise RuntimeError("OFFLOAD_BROWSER_NOT_FOUND")
    port = pick_free_port()
    width = int(spec.get("width", 1280))
    height = int(spec.get("height", 720))
    software_fallback = bool(spec.get("software_fallback", False))
    preview_url = str(spec["preview_url"]).rstrip("/") + "/"
    entry_path = str(spec.get("entry_path") or "index.html").lstrip("/")
    views = spec.get("views") or [{"name": "default", "hash_or_query": "", "warmup_ms": 1500, "sample_ms": 3000, "capture_screenshot": True, "capture_frames": 0}]
    out_dir = spec["out_dir"]
    os.makedirs(out_dir, exist_ok=True)
    profile_dir = tempfile.mkdtemp(prefix="bob-cdp-prof-", dir=out_dir)

    cmd = [
        browser,
        f"--remote-debugging-port={port}",
        f"--user-data-dir={profile_dir}",
        "--headless=new",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-timer-throttling",
        "--disable-backgrounding-occluded-windows",
        "--disable-renderer-backgrounding",
        f"--window-size={width},{height}",
        "--enable-webgl",
        "--ignore-gpu-blocklist",
    ]
    if os.name != "nt":
        cmd.append("--disable-dev-shm-usage")
        if os.environ.get("BOB_OFFLOAD_ALLOW_NO_SANDBOX") == "1":
            cmd.append("--no-sandbox")
    if software_fallback:
        cmd.append("--use-gl=angle")
        cmd.append("--use-angle=swiftshader")
        cmd.append("--enable-unsafe-swiftshader")
    else:
        cmd.append("--use-gl=angle")
    cmd.append("about:blank")

    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    ws = None
    try:
        ws_url = wait_cdp_target(port, timeout=20.0)
        ws = MinimalWsClient(ws_url, allowed_prefix=preview_url, timeout=30.0)
        ws.call("Page.enable")
        ws.call("Network.enable")
        ws.call("Runtime.enable")
        ws.call("Log.enable")
        # Enforce strict origin+nonce network isolation inside Chromium
        ws.call("Fetch.enable", {"patterns": [{"urlPattern": "*"}]})
        ws.call(
            "Emulation.setDeviceMetricsOverride",
            {"width": width, "height": height, "deviceScaleFactor": 1, "mobile": False},
        )

        gpu_res = ws.call(
            "Runtime.evaluate",
            {
                "expression": """(() => {
                    try {
                        const c = document.createElement('canvas');
                        const gl = c.getContext('webgl2') || c.getContext('webgl');
                        if (!gl) return { renderer: 'no-webgl', vendor: '' };
                        const dbg = gl.getExtension('WEBGL_debug_renderer_info');
                        return {
                            renderer: dbg ? String(gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL)) : String(gl.getParameter(gl.RENDERER)),
                            vendor: dbg ? String(gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL)) : String(gl.getParameter(gl.VENDOR))
                        };
                    } catch (e) {
                        return { renderer: 'probe-error:' + String(e), vendor: '' };
                    }
                })()""",
                "returnByValue": True,
            },
        )
        gpu_val = gpu_res.get("result", {}).get("value") or {}
        gpu_renderer = str(gpu_val.get("renderer") or "")
        is_hardware_gpu = classify_hardware_gpu(gpu_renderer, software_fallback)

        view_metrics = []
        artifacts = []
        total_b64_bytes = 0
        all_views_verified = True

        for view in views:
            vname = str(view.get("name") or "view")
            hq = str(view.get("hash_or_query") or "")
            warmup_ms = int(view.get("warmup_ms") or 1500)
            sample_ms = int(view.get("sample_ms") or 3000)
            capture_shot = bool(view.get("capture_screenshot", True))
            capture_frames = int(view.get("capture_frames") or 0)

            target_url = preview_url + entry_path + hq
            ws.events.clear()
            nav = ws.call("Page.navigate", {"url": target_url})
            nav_error = nav.get("errorText")
            if nav_error:
                all_views_verified = False
                view_metrics.append(
                    {
                        "name": vname,
                        "url": target_url,
                        "width": width,
                        "height": height,
                        "navigation_error": str(nav_error),
                        "frames": 0,
                        "fps": 0.0,
                        "median_ms": 0.0,
                        "p95_ms": 0.0,
                        "p99_ms": 0.0,
                        "max_ms": 0.0,
                        "low_1pct_fps": 0.0,
                        "error_count": 1,
                        "error_samples": [f"navigation:{nav_error}"],
                        "verified": False,
                    }
                )
                continue

            # Wait until document.readyState === 'complete' (handles multi-MB 3D bundles over cross-WAN Tailscale)
            load_timeout = float(spec.get("load_timeout_secs") or 210.0)
            load_start = time.monotonic()
            load_deadline = load_start + max(15.0, min(240.0, load_timeout))
            ready_state = ""
            while time.monotonic() < load_deadline:
                ws.drain(0.35)
                rs_res = ws.call(
                    "Runtime.evaluate",
                    {"expression": "document.readyState", "returnByValue": True},
                    timeout=30.0,
                )
                ready_state = str((rs_res.get("result") or {}).get("value") or "")
                if ready_state == "complete":
                    break
            load_ms = int((time.monotonic() - load_start) * 1000)

            ws.drain(max(0.5, warmup_ms / 1000.0))

            perf_expr = f"""new Promise(resolve => {{
                const dts = [];
                let last = performance.now();
                const start = last;
                function tick(now) {{
                    const dt = now - last;
                    last = now;
                    if (dt > 0 && dt < 10000) dts.push(dt);
                    if (now - start >= {sample_ms}) {{
                        dts.sort((a, b) => a - b);
                        const n = dts.length;
                        const totalMs = dts.reduce((a, b) => a + b, 0);
                        const fps = totalMs > 0 ? (n * 1000) / totalMs : 0;
                        const median = n ? dts[Math.floor(n / 2)] : 0;
                        const p95 = n ? dts[Math.min(n - 1, Math.floor(n * 0.95))] : 0;
                        const p99 = n ? dts[Math.min(n - 1, Math.floor(n * 0.99))] : 0;
                        const maxDt = n ? dts[n - 1] : 0;
                        const low1 = p99 > 0 ? (1000 / p99) : 0;
                        resolve({{
                            readyState: document.readyState || '',
                            title: document.title || '',
                            frames: n,
                            fps: Number(fps.toFixed(2)),
                            median_ms: Number(median.toFixed(2)),
                            p95_ms: Number(p95.toFixed(2)),
                            p99_ms: Number(p99.toFixed(2)),
                            max_ms: Number(maxDt.toFixed(2)),
                            low_1pct_fps: Number(low1.toFixed(2))
                        }});
                        return;
                    }}
                    requestAnimationFrame(tick);
                }}
                requestAnimationFrame(tick);
            }})"""
            perf_res = ws.call(
                "Runtime.evaluate",
                {"expression": perf_expr, "awaitPromise": True, "returnByValue": True},
                timeout=max(20.0, sample_ms / 1000.0 + 15.0),
            )
            if "exceptionDetails" in perf_res:
                all_views_verified = False
                perf_val = {}
            else:
                perf_val = perf_res.get("result", {}).get("value") or {}

            err_count = 0
            err_samples = []
            http_status_ok = True
            for ev in ws.events:
                m = ev.get("method")
                if m == "Network.responseReceived":
                    resp = (ev.get("params") or {}).get("response") or {}
                    ev_type = (ev.get("params") or {}).get("type")
                    st = int(resp.get("status") or 200)
                    if ev_type == "Document" and st >= 400:
                        http_status_ok = False
                        err_count += 1
                        if len(err_samples) < 5:
                            err_samples.append(f"http:{st}")
                elif m == "Runtime.exceptionThrown":
                    err_count += 1
                    txt = (ev.get("params", {}).get("exceptionDetails", {}).get("text") or "exception")[:160]
                    if len(err_samples) < 5:
                        err_samples.append(txt)
                elif m == "Runtime.consoleAPICalled" and ev.get("params", {}).get("type") == "error":
                    err_count += 1
                    if len(err_samples) < 5:
                        cargs = ev.get("params", {}).get("args") or []
                        msg_txt = " ".join(str(a.get("value") or a.get("description") or "") for a in cargs).strip()
                        err_samples.append((msg_txt or "console.error")[:160])

            shot_ok = not capture_shot
            if capture_shot:
                shot = ws.call("Page.captureScreenshot", {"format": "png"}, timeout=20.0)
                b64 = shot.get("data", "")
                if b64 and (total_b64_bytes + len(b64) <= MAX_AGGREGATE_B64_BYTES):
                    total_b64_bytes += len(b64)
                    shot_ok = True
                    artifacts.append(
                        {
                            "label": f"{vname} ({width}x{height})",
                            "kind": "image",
                            "filename": f"{vname}.png",
                            "mime": "image/png",
                            "base64": b64,
                        }
                    )

            frames_ok = capture_frames == 0
            if capture_frames > 0:
                frame_interval = max(0.08, min(0.25, 2.5 / max(1, capture_frames)))
                frames_b64 = []
                for idx in range(capture_frames):
                    shot = ws.call(
                        "Page.captureScreenshot",
                        {"format": "jpeg", "quality": 76},
                        timeout=15.0,
                    )
                    b64 = shot.get("data", "")
                    if not b64 or (total_b64_bytes + len(b64) > MAX_AGGREGATE_B64_BYTES):
                        break
                    total_b64_bytes += len(b64)
                    frames_b64.append(b64)
                    if idx + 1 < capture_frames:
                        ws.drain(frame_interval)
                if len(frames_b64) == capture_frames:
                    frames_ok = True
                    artifacts.append(
                        {
                            "label": f"{vname} animation",
                            "kind": "frame_sequence",
                            "filename": f"{vname}_preview.mp4",
                            "mime": "video/mp4",
                            "fps": round(1.0 / frame_interval, 2),
                            "frames_jpeg_b64": frames_b64,
                        }
                    )

            frames_sampled = int(perf_val.get("frames") or 0)
            final_ready_state = str(perf_val.get("readyState") or ready_state)
            view_verified = (
                http_status_ok
                and final_ready_state == "complete"
                and frames_sampled >= 5
                and err_count == 0
                and shot_ok
                and frames_ok
            )
            if not view_verified:
                all_views_verified = False

            view_metrics.append(
                {
                    "name": vname,
                    "url": target_url,
                    "width": width,
                    "height": height,
                    "title": perf_val.get("title", ""),
                    "ready_state": perf_val.get("readyState", ""),
                    "load_ms": load_ms,
                    "frames": frames_sampled,
                    "fps": perf_val.get("fps", 0.0),
                    "median_ms": perf_val.get("median_ms", 0.0),
                    "p95_ms": perf_val.get("p95_ms", 0.0),
                    "p99_ms": perf_val.get("p99_ms", 0.0),
                    "max_ms": perf_val.get("max_ms", 0.0),
                    "low_1pct_fps": perf_val.get("low_1pct_fps", 0.0),
                    "error_count": err_count,
                    "error_samples": err_samples,
                    "verified": view_verified,
                }
            )

        return {
            "ok": all_views_verified and bool(view_metrics),
            "all_views_verified": all_views_verified,
            "blocked_external_requests": ws.blocked_requests,
            "browser": os.path.basename(browser),
            "gpu_renderer": gpu_renderer or "unknown",
            "is_hardware_gpu": is_hardware_gpu,
            "software_fallback": software_fallback,
            "width": width,
            "height": height,
            "views": view_metrics,
            "artifacts": artifacts,
        }
    finally:
        if ws is not None:
            ws.close()
        kill_process_tree(proc)
        shutil.rmtree(profile_dir, ignore_errors=True)


def main():
    if len(sys.argv) < 3:
        sys.stderr.write("usage: verify.py <spec.json> <result.json>\n")
        sys.exit(2)
    with open(sys.argv[1], "r", encoding="utf-8") as f:
        spec = json.load(f)
    res = run_job(spec)
    with open(sys.argv[2], "w", encoding="utf-8") as f:
        json.dump(res, f, ensure_ascii=False)


if __name__ == "__main__":
    main()
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_preview_url_requires_capability_nonce_and_blocks_public_ssrf() {
        let valid_nonce = "0123456789abcdef0123456789abcdef";
        assert!(validate_internal_preview_url(&format!("http://127.0.0.1:18080/{valid_nonce}/")).is_ok());
        assert!(validate_internal_preview_url(&format!("http://100.64.0.7:41234/{valid_nonce}/")).is_ok());

        // Reject missing nonce, non-Tailscale LAN, privileged ports, public IPs, non-http schemes
        assert_eq!(
            validate_internal_preview_url("http://127.0.0.1:18080/abc/"),
            Err("OFFLOAD_PREVIEW_URL_INVALID")
        );
        assert_eq!(
            validate_internal_preview_url(&format!("http://192.168.1.144:8080/{valid_nonce}/")),
            Err("OFFLOAD_PREVIEW_URL_HOST_FORBIDDEN")
        );
        assert_eq!(
            validate_internal_preview_url(&format!("http://127.0.0.1:80/{valid_nonce}/")),
            Err("OFFLOAD_PREVIEW_URL_HOST_FORBIDDEN")
        );
        assert_eq!(
            validate_internal_preview_url(&format!("https://100.64.0.7:8080/{valid_nonce}/")),
            Err("OFFLOAD_PREVIEW_URL_SCHEME_FORBIDDEN")
        );
        assert_eq!(
            validate_internal_preview_url("file:///etc/passwd"),
            Err("OFFLOAD_PREVIEW_URL_SCHEME_FORBIDDEN")
        );
        assert_eq!(
            validate_internal_preview_url(&format!("http://8.8.8.8:8080/{valid_nonce}/")),
            Err("OFFLOAD_PREVIEW_URL_HOST_FORBIDDEN")
        );
    }

    #[test]
    fn validate_safe_id_colab_script_and_tier_limits() {
        assert!(validate_safe_id("offload-20270101-abc123").is_ok());
        assert!(validate_safe_id("lunch.png").is_ok());
        assert!(validate_safe_id("../secret").is_err());
        assert!(validate_safe_id("a/b.png").is_err());
        assert!(validate_safe_id("").is_err());

        assert_eq!(validate_colab_script("   "), Err("OFFLOAD_SCRIPT_REQUIRED"));
        assert!(validate_colab_script("print('ok')").is_ok());
        let huge = "x".repeat(MAX_COLAB_SCRIPT_BYTES + 1);
        assert_eq!(validate_colab_script(&huge), Err("OFFLOAD_SCRIPT_TOO_LARGE"));

        assert_eq!(validate_colab_gpu_tier("t4"), Ok("T4".to_string()));
        assert_eq!(validate_colab_gpu_tier("l4"), Ok("L4".to_string()));
        assert_eq!(
            validate_colab_gpu_tier("T4; rm -rf /"),
            Err("OFFLOAD_GPU_TIER_INVALID")
        );
    }

    #[test]
    fn offload_manifest_roundtrip_and_review_card_includes_video_and_metrics() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = OffloadManifest {
            run_id: "offload-test-001".to_string(),
            job_type: OffloadJobType::WebglVerify,
            status: "completed".to_string(),
            source_connection_id: "vps3".to_string(),
            source_workspace: Some("/home/ubuntu/code/urban-commons".to_string()),
            target_connection_id: "bobbik-pc".to_string(),
            executor_node: "bobbik-pc".to_string(),
            gpu_used: Some("ANGLE (NVIDIA GeForce GTX 1660 Ti)".to_string()),
            is_hardware_gpu: true,
            fallback_used: false,
            fps_valid: true,
            started_at: 1_798_700_000_000,
            finished_at: 1_798_700_008_500,
            duration_ms: 8500,
            metrics: json!({
                "views": [
                    {"name": "lunch", "fps": 58.4, "error_count": 0}
                ]
            }),
            artifacts: vec![
                OffloadArtifact {
                    label: "lunch (1280x720)".to_string(),
                    kind: "image".to_string(),
                    filename: "lunch.png".to_string(),
                    mime: "image/png".to_string(),
                    size_bytes: 120_000,
                    media_url: "/api/offload/media/offload-test-001/lunch.png".to_string(),
                    run_id: "offload-test-001".to_string(),
                },
                OffloadArtifact {
                    label: "lunch animation".to_string(),
                    kind: "video".to_string(),
                    filename: "lunch_preview.mp4".to_string(),
                    mime: "video/mp4".to_string(),
                    size_bytes: 950_000,
                    media_url: "/api/offload/media/offload-test-001/lunch_preview.mp4".to_string(),
                    run_id: "offload-test-001".to_string(),
                },
            ],
            cleaned_up: true,
            colab_receipt: None,
            error: None,
        };
        save_offload_manifest(tmp.path(), &manifest).unwrap();
        let loaded = load_offload_manifest(tmp.path(), "offload-test-001").unwrap();
        assert_eq!(loaded, manifest);
        assert_eq!(list_offload_manifests(tmp.path(), 10).len(), 1);

        let card = build_offload_review_card(&loaded);
        assert_eq!(card.kind, "offload_result");
        let detail: Value = serde_json::from_str(card.technical_detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["artifacts"].as_array().unwrap().len(), 2);
        assert_eq!(detail["artifacts"][1]["kind"], "video");
        assert!(card.fields.iter().any(|f| f.value.contains("58.4 FPS")));
    }

    #[test]
    fn inspect_project_workspace_local_requires_grant_and_rejects_ungranted_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let proj = tmp.path().join("demo-game");
        let ungranted = tmp.path().join("other-dir");
        std::fs::create_dir_all(proj.join("docs")).unwrap();
        std::fs::create_dir_all(&ungranted).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::write(proj.join("docs/CURRENT_STAGE.md"), "# Demo Stage\nReady").unwrap();
        std::fs::write(proj.join("todo.md"), "- [ ] Add coffee carts").unwrap();

        // Before grant -> strictly denied
        assert_eq!(
            inspect_project_workspace_local(&data_dir, &json!({"workspace": proj.to_str().unwrap()})),
            Err("HOST_WORKSPACE_DENIED")
        );

        let mut grant_store = WorkspaceGrantStore::open(&data_dir).unwrap();
        grant_store
            .authorize_workspace(proj.to_str().unwrap(), "demo", false, 1_798_700_000_000)
            .unwrap();

        let val = inspect_project_workspace_local(&data_dir, &json!({"workspace": proj.to_str().unwrap()})).unwrap();
        assert_eq!(val["exists"], true);
        assert_eq!(val["status_known"], true);
        assert!(val["current_stage_excerpt"].as_str().unwrap().contains("Demo Stage"));
        assert!(val["todo_excerpt"].as_str().unwrap().contains("coffee carts"));

        // Ungranted sibling still denied
        assert_eq!(
            inspect_project_workspace_local(&data_dir, &json!({"workspace": ungranted.to_str().unwrap()})),
            Err("HOST_WORKSPACE_DENIED")
        );
        // Traversal rejected
        assert_eq!(
            inspect_project_workspace_local(&data_dir, &json!({"workspace": "../etc"})),
            Err("HOST_PATH_FORBIDDEN")
        );
    }

    #[test]
    fn sanitize_webgl_views_enforces_aggregate_frame_cap() {
        let views = sanitize_webgl_views(&json!({
            "views": [
                {"name": "a", "capture_frames": 20},
                {"name": "b", "capture_frames": 20},
                {"name": "c", "capture_frames": 20}
            ]
        }));
        let total: u32 = views.iter().map(|v| v.capture_frames).sum();
        assert_eq!(total, MAX_TOTAL_CAPTURE_FRAMES);
        assert_eq!(views[0].capture_frames, 20);
        assert_eq!(views[1].capture_frames, 10);
        assert_eq!(views[2].capture_frames, 0);
    }

    #[test]
    fn project_routes_and_connection_aliases_resolve_automatically() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let proj_dir = tmp.path().join("urban-commons");
        std::fs::create_dir_all(proj_dir.join("docs")).unwrap();
        std::fs::write(proj_dir.join("docs/CURRENT_STAGE.md"), "# V05\nActive").unwrap();

        let mut grant_store = WorkspaceGrantStore::open(&data_dir).unwrap();
        grant_store
            .authorize_workspace(proj_dir.to_str().unwrap(), "urban-commons", false, 1000)
            .unwrap();

        // Inspect by spaced display name ("Urban Commons") matches authorized "urban-commons"
        let inspected =
            inspect_project_workspace_local(&data_dir, &json!({"project": "Urban Commons"}))
                .unwrap();
        assert_eq!(inspected["exists"], true);
        assert!(inspected["current_stage_excerpt"]
            .as_str()
            .unwrap()
            .contains("V05"));
        assert_eq!(
            inspect_project_workspace_local(&data_dir, &json!({"project": "../escape"})),
            Err("BOOTSTRAP_SLUG_INVALID")
        );

        std::fs::write(
            data_dir.join("model_hub_state.json"),
            json!({
                "remoteNodes": [
                    { "id": "node-aaa111112222", "label": "DevNode", "name": "dev-linux", "enabled": true },
                    { "id": "node-bbb333334444", "label": "GpuPc", "name": "gpu-win", "enabled": true },
                    { "id": "node-off999990000", "label": "OldNode", "name": "old", "enabled": false }
                ]
            })
            .to_string(),
        )
        .unwrap();

        assert_eq!(resolve_connection_alias(&data_dir, "devnode"), "node-aaa111112222");
        assert_eq!(resolve_connection_alias(&data_dir, "gpu_pc"), "node-bbb333334444");
        assert_eq!(resolve_connection_alias(&data_dir, "node-aaa1"), "node-aaa111112222");
        assert_eq!(resolve_connection_alias(&data_dir, "auto"), "auto");
        assert_eq!(resolve_connection_alias(&data_dir, "local"), "local");
        // Disabled node alias must NOT resolve by label
        assert_eq!(resolve_connection_alias(&data_dir, "OldNode"), "OldNode");

        // Save an offload manifest to verify last_preview_workspace inheritance
        let mf = OffloadManifest {
            run_id: "offload-test-route".to_string(),
            job_type: OffloadJobType::WebglVerify,
            status: "completed".to_string(),
            source_connection_id: "node-aaa111112222".to_string(),
            source_workspace: Some("/srv/code/urban-commons/graybox".to_string()),
            target_connection_id: "node-bbb333334444".to_string(),
            executor_node: "node-bbb333334444".to_string(),
            gpu_used: Some("Demo GPU".to_string()),
            is_hardware_gpu: true,
            fallback_used: false,
            fps_valid: true,
            started_at: 100,
            finished_at: 200,
            duration_ms: 100,
            metrics: json!({}),
            artifacts: Vec::new(),
            cleaned_up: true,
            colab_receipt: None,
            error: None,
        };
        save_offload_manifest(&data_dir, &mf).unwrap();

        let catalog = vec![
            ("direct-project:noise".to_string(), "one-off chat".to_string()),
            ("proj-dup".to_string(), "urban-commons".to_string()),
            ("urban_commons".to_string(), "Urban Commons".to_string()),
        ];
        let links = vec![json!({
            "connection_id": "node-aaa111112222",
            "harness": "codex",
            "session_id": "codex:sess-1",
            "project_id": "urban_commons",
            "updated_at": 9000
        })];

        let routes = build_project_routes(&data_dir, &catalog, &links);
        assert!(!routes.iter().any(|r| r.project_id.starts_with("direct-project:")));
        let matched = match_project_route(&routes, "Urban Commons").unwrap();
        assert_eq!(matched.project_id, "urban_commons");
        assert_eq!(matched.primary_connection_id.as_deref(), Some("node-aaa111112222"));
        assert_eq!(matched.primary_node_label.as_deref(), Some("DevNode"));
        assert_eq!(matched.latest_session_id.as_deref(), Some("codex:sess-1"));
        assert_eq!(matched.latest_harness.as_deref(), Some("codex"));
        assert_eq!(
            matched.last_preview_workspace.as_deref(),
            Some("/srv/code/urban-commons/graybox")
        );
        // Even querying with hyphenated slug matches the routed entry over unrouted duplicate
        let matched_slug = match_project_route(&routes, "urban-commons").unwrap();
        assert_eq!(matched_slug.project_id, "urban_commons");
    }

    #[test]
    fn blender_and_godot_job_types_and_validators() {
        assert_eq!(OffloadJobType::parse("blender").unwrap(), OffloadJobType::BlenderRender);
        assert_eq!(OffloadJobType::parse("blender_render").unwrap(), OffloadJobType::BlenderRender);
        assert_eq!(OffloadJobType::parse("godot").unwrap(), OffloadJobType::GodotRun);
        assert_eq!(OffloadJobType::parse("godot_verify").unwrap(), OffloadJobType::GodotRun);
        assert_eq!(validate_relative_workspace_file("godot/scenes/main.tscn").unwrap(), "godot/scenes/main.tscn");
        assert!(validate_relative_workspace_file("../escape.blend").is_err());
        assert!(validate_relative_workspace_file(".git/config").is_err());
        assert!(validate_relative_workspace_file(".env").is_err());
        assert_eq!(validate_godot_res_path("res://scenes/north.tscn").unwrap(), "res://scenes/north.tscn");
        assert_eq!(validate_godot_res_path("scenes/north.tscn").unwrap(), "res://scenes/north.tscn");
        assert!(validate_godot_res_path("res://../evil.gd").is_err());
        assert_eq!(sanitize_blender_frames(&json!({"frames": "1,5..7"})), vec![1, 5, 6, 7]);
        // Backward-compatible deserialization of older HostResourceSnapshot without blender/godot fields
        let old: HostResourceSnapshot = serde_json::from_value(json!({
            "os": "linux", "arch": "x86_64", "cpu_cores": 4,
            "mem_total_mb": null, "mem_available_mb": null, "disk_free_gb": null,
            "has_node": true, "has_python": true, "has_ffmpeg": true,
            "has_browser": true, "has_colab_cli": false, "has_gpu": false
        })).unwrap();
        assert!(!old.has_blender);
        assert!(!old.has_godot);
    }
}
