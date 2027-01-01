//! Cross-Node Cluster Compute Status, Project Workspace Probe & Stateless Compute Offload Engine.
//!
//! Security & Reliability Guarantees (`BOB-D-018 v2` hardened):
//! 1. `execute_cluster_compute_status`: probes enabled paired Bob nodes (`protocol == "bob-node-v1"`)
//!    in parallel (4s timeout) using cached host resource snapshots.
//! 2. Ephemeral read-only preview server (`rpc_preview_start` / `rpc_preview_stop`):
//!    - Binds strictly to `127.0.0.1:0` (same-node) or verified Tailscale IPv4 `100.64.0.0/10`
//!      (remote), never `0.0.0.0`.
//!    - Enforces 32-hex CSPRNG URL nonce, post-canonicalization containment, hidden-component
//!      rejection, server/connection caps (4 servers, 16 conns), streaming 64 KiB reads, and 32 MiB cap.
//! 3. `rpc_webgl_worker`: zero-dependency Python 3 stdlib CDP WebGL verifier with Fetch origin
//!    isolation, process-tree kill on timeout, and verified temp-dir cleanup before `cleaned_up=true`.
//! 4. `start_offload_compute_job_async`: non-blocking background execution (max 2 concurrent jobs),
//!    returns immediately so `NodeContext` mutex is never held, and persists the completed
//!    `offload_result` card to `kernel.sqlite` `messages` for reload recovery.
//! 5. `colab_batch`: strict GPU tier enum, bounded subprocess timeouts, per-session teardown
//!    (`stop -s <session>` ONLY — never `stop --all`), and verified teardown status.

use crate::now_millis;
use bob_runtime::base64::{self, Engine};
use bob_runtime::offload::{
    build_offload_review_card, build_project_routes, find_colab_cli_path,
    has_hidden_relative_component, has_symlink_or_hidden_under, inspect_project_workspace_local,
    list_offload_manifests, load_offload_manifest, match_project_route, offload_run_dir,
    probe_host_resources, resolve_connection_alias, sanitize_webgl_views, save_offload_manifest,
    validate_authorized_workspace_dir, validate_colab_gpu_tier, validate_colab_script,
    validate_internal_preview_url, validate_safe_id, OffloadArtifact, OffloadJobType,
    OffloadManifest, ProjectRouteSummary, DEFAULT_PREVIEW_TTL_SECS, EMBEDDED_WEBGL_VERIFY_PY,
    MAX_OFFLOAD_MEDIA_BYTES, MAX_PREVIEW_TTL_SECS,
};
use bob_runtime::orchestrator::{discover_compute_nodes, probe_local_gpus};
use bob_runtime::ModelHubRuntime;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

const MAX_ACTIVE_PREVIEW_SERVERS: usize = 4;
const MAX_PREVIEW_CONCURRENT_CONNS: usize = 16;
const MAX_PREVIEW_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CONCURRENT_OFFLOAD_JOBS: usize = 2;

static ACTIVE_OFFLOAD_JOBS: AtomicUsize = AtomicUsize::new(0);

struct ActiveJobGuard;
impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        ACTIVE_OFFLOAD_JOBS.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_offload_slot() -> Result<ActiveJobGuard, &'static str> {
    let mut cur = ACTIVE_OFFLOAD_JOBS.load(Ordering::Acquire);
    loop {
        if cur >= MAX_CONCURRENT_OFFLOAD_JOBS {
            return Err("OFFLOAD_BUSY");
        }
        match ACTIVE_OFFLOAD_JOBS.compare_exchange_weak(
            cur,
            cur + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Ok(ActiveJobGuard),
            Err(next) => cur = next,
        }
    }
}

struct ActiveConnGuard(Arc<AtomicUsize>);
impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn cleanup_and_verify(&self) -> bool {
        let _ = std::fs::remove_dir_all(&self.0);
        !self.0.exists()
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn random_hex(bytes_len: usize) -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut b = vec![0u8; bytes_len];
    let _ = SystemRandom::new().fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn generate_offload_run_id() -> String {
    format!("offload-{}-{}", now_millis(), random_hex(4))
}

fn kill_child_tree(child: &mut std::process::Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("pkill")
            .args(["-9", "-P", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run_command_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<(bool, String, String), &'static str> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;

    // Drain stdout and stderr concurrently on reader threads so verbose subprocesses never
    // deadlock on full OS pipe buffers while waiting for exit.
    let stdout_handle = child.stdout.take().map(|out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(max_output_bytes as u64).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).to_string()
        })
    });
    let stderr_handle = child.stderr.take().map(|err| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.take(max_output_bytes as u64).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).to_string()
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_child_tree(&mut child);
                    let _ = stdout_handle.map(|h| h.join());
                    let _ = stderr_handle.map(|h| h.join());
                    return Err("OFFLOAD_WORKER_TIMEOUT");
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(_) => {
                kill_child_tree(&mut child);
                let _ = stdout_handle.map(|h| h.join());
                let _ = stderr_handle.map(|h| h.join());
                return Err("OFFLOAD_WORKER_EXEC_FAILED");
            }
        }
    };
    let out_str = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let err_str = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status.success(), out_str, err_str))
}

fn route_peer_rpc(
    data_dir: &Path,
    connection_id: &str,
    command: &str,
    args: &Value,
) -> Result<Value, String> {
    if connection_id == "local" {
        return match command {
            "app_node_project_status" => {
                inspect_project_workspace_local(data_dir, args).map_err(ToString::to_string)
            }
            "app_node_offload_preview_start" => {
                rpc_preview_start(data_dir, args).map_err(ToString::to_string)
            }
            "app_node_offload_preview_stop" => {
                rpc_preview_stop(args).map_err(ToString::to_string)
            }
            "app_node_offload_webgl_worker" => {
                rpc_webgl_worker(args).map_err(ToString::to_string)
            }
            _ => Err(format!("UNSUPPORTED_LOCAL_OFFLOAD_RPC: {command}")),
        };
    }

    let runtime =
        ModelHubRuntime::with_file_vault(data_dir.to_path_buf()).map_err(|e| e.to_string())?;
    match bob_runtime::node_pairing::route_paired_node_rpc(&runtime, connection_id, command, args) {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Err(format!("NODE_NOT_PAIRED_BOB_NODE: {connection_id}")),
        Err(e) => Err(e.to_string()),
    }
}

fn persist_offload_card_message(
    data_dir: &Path,
    conv_id: &str,
    run_id: &str,
    text: &str,
    card: &Value,
) {
    let db_path = data_dir.join("kernel.sqlite");
    if !db_path.is_file() {
        return;
    }
    let Ok(conn) = rusqlite::Connection::open(&db_path) else {
        return;
    };
    let _ = conn.busy_timeout(Duration::from_secs(5));
    let origin: String = conn
        .query_row(
            "SELECT origin_device_id FROM app_local_identity WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "local".to_owned());
    let payload = json!({
        "text": text,
        "source": "jarvis_offload",
        "orchestration_card": card,
    });
    let msg_id = format!("offload-msg:{run_id}");
    let _ = conn.execute(
        "INSERT OR REPLACE INTO messages(id, conversation_id, origin_device_id, role, content_json, acceptance, created_at)
         VALUES(?1, ?2, ?3, 'assistant', ?4, 'local', ?5)",
        params![
            msg_id,
            conv_id,
            origin,
            serde_json::to_string(&payload).unwrap_or_default(),
            now_millis()
        ],
    );
}

// ---------------------------------------------------------------------------
// 1. Live Cluster Compute Status & Project Workspace Status
// ---------------------------------------------------------------------------

fn probe_remote_node_info(url: &str) -> (bool, u64, Value) {
    let started = Instant::now();
    let trimmed = url.trim().trim_end_matches('/');
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return (false, 0, json!({"error": "INVALID_URL"}));
    }
    let Ok(client) = bob_runtime::reqwest::blocking::Client::builder()
        .redirect(bob_runtime::reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(4))
        .build()
    else {
        return (false, 0, json!({"error": "CLIENT_BUILD_FAILED"}));
    };
    let resp = client.get(format!("{trimmed}/api/node/v1/info")).send();
    let elapsed = started.elapsed().as_millis() as u64;
    match resp {
        Ok(r) if r.status().is_success() => match r.json::<Value>() {
            Ok(v) if v["protocol"].as_str() == Some("bob-node-v1") => (true, elapsed, v),
            Ok(_) => (false, elapsed, json!({"error": "PROTOCOL_MISMATCH"})),
            Err(_) => (false, elapsed, json!({"error": "INVALID_JSON"})),
        },
        Ok(r) => (false, elapsed, json!({"http_status": r.status().as_u16()})),
        Err(_) => (false, elapsed, json!({"error": "UNREACHABLE"})),
    }
}

pub fn execute_cluster_compute_status(data_dir: &Path) -> Result<Value, String> {
    let local_gpus = probe_local_gpus();
    let local_res = probe_host_resources(data_dir);
    let local_colab = find_colab_cli_path();

    let mut local_label = "local".to_string();
    let mut remote_specs: Vec<(String, String, String)> = Vec::new();
    if let Ok(raw) = std::fs::read(data_dir.join("model_hub_state.json")) {
        if let Ok(hub) = serde_json::from_slice::<Value>(&raw) {
            if let Some(arr) = hub["remoteNodes"].as_array() {
                for n in arr {
                    if n["enabled"].as_bool() == Some(false) {
                        continue;
                    }
                    let id = n["id"].as_str().unwrap_or("").trim().to_string();
                    let label = n["label"]
                        .as_str()
                        .or_else(|| n["name"].as_str())
                        .unwrap_or(&id)
                        .trim()
                        .to_string();
                    if id == "local" {
                        if !label.is_empty() {
                            local_label = label;
                        }
                        continue;
                    }
                    let url = n["url"]
                        .as_str()
                        .or_else(|| n["baseUrl"].as_str())
                        .or_else(|| n["endpoint"].as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if !id.is_empty() && !url.is_empty() {
                        remote_specs.push((id, label, url));
                    }
                }
            }
        }
    }

    let mut handles = Vec::new();
    for (id, label, url) in remote_specs {
        handles.push(std::thread::spawn(move || {
            let (online, latency_ms, info) = probe_remote_node_info(&url);
            (id, label, url, online, latency_ms, info)
        }));
    }

    let mut nodes: Vec<Value> = Vec::new();
    nodes.push(json!({
        "id": "local",
        "label": local_label,
        "online": true,
        "latency_ms": 0,
        "gpus": local_gpus,
        "resources": local_res,
    }));

    let mut webgl_gpu_node: Option<String> =
        if !local_gpus.is_empty() && local_res.has_browser && local_res.has_python {
            Some("local".to_string())
        } else {
            None
        };
    let mut colab_host_node: Option<String> = if local_colab.is_some() {
        Some("local".to_string())
    } else {
        None
    };
    let mut coding_node: Option<String> = None;

    for h in handles {
        let Ok((id, label, url, online, latency_ms, info)) = h.join() else {
            continue;
        };
        let gpus = info
            .get("gpus")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let res = info.get("resources").cloned().unwrap_or(Value::Null);
        let has_browser = res
            .get("has_browser")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_python = res
            .get("has_python")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_colab = res
            .get("has_colab_cli")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cpu_cores = res.get("cpu_cores").and_then(Value::as_u64).unwrap_or(0);
        let os_str = res.get("os").and_then(Value::as_str).unwrap_or("");

        if online {
            if webgl_gpu_node.is_none() && !gpus.is_empty() && has_browser && has_python {
                webgl_gpu_node = Some(id.clone());
            }
            if colab_host_node.is_none() && has_colab {
                colab_host_node = Some(id.clone());
            }
            if coding_node.is_none() && os_str == "linux" && cpu_cores >= 4 {
                coding_node = Some(id.clone());
            }
        }

        nodes.push(json!({
            "id": id,
            "label": label,
            "url": url,
            "online": online,
            "latency_ms": latency_ms,
            "gpus": gpus,
            "resources": res,
        }));
    }

    if coding_node.is_none() {
        coding_node = Some("local".to_string());
    }

    let ssot_compute_nodes = discover_compute_nodes(data_dir);
    let batch_gpu_node = if colab_host_node.is_some() {
        Some("colab".to_string())
    } else {
        webgl_gpu_node.clone()
    };

    Ok(json!({
        "ok": true,
        "probed_at": now_millis(),
        "nodes": nodes,
        "colab": {
            "available": colab_host_node.is_some(),
            "host_node": colab_host_node,
            "local_cli_path": local_colab.as_ref().map(|p| p.to_string_lossy().to_string()),
        },
        "recommended": {
            "coding_node": coding_node,
            "webgl_gpu_node": webgl_gpu_node,
            "batch_gpu_node": batch_gpu_node,
            "fallback_note": if webgl_gpu_node.is_none() {
                "No online hardware GPU node with browser+python detected; webgl_verify will fall back to CPU with fps_valid=false."
            } else {
                "Hardware GPU node online and ready for stateless webgl_verify."
            },
        },
        "ssot_compute_nodes": ssot_compute_nodes,
    }))
}

/// Reads active projects and project_session_links read-only from `kernel.sqlite` and builds
/// the live automatic `project -> node / workspace / session / preview` routing table.
pub fn load_project_routes_from_dir(data_dir: &Path) -> Vec<ProjectRouteSummary> {
    let db_path = data_dir.join("kernel.sqlite");
    let mut catalog_projects: Vec<(String, String)> = Vec::new();
    let mut session_links: Vec<Value> = Vec::new();
    if db_path.is_file() {
        if let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            let _ = conn.busy_timeout(Duration::from_secs(3));
            if let Ok(mut stmt) = conn.prepare(
                "SELECT id, COALESCE(title, id) FROM projects WHERE COALESCE(status, 'active') != 'archived'",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                }) {
                    for row in rows.flatten() {
                        catalog_projects.push(row);
                    }
                }
            }
            if let Ok(mut stmt) = conn.prepare(
                "SELECT connection_id, harness, native_session_id, project_id, updated_at FROM project_session_links ORDER BY updated_at DESC",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok(json!({
                        "connection_id": r.get::<_, String>(0)?,
                        "harness": r.get::<_, String>(1)?,
                        "session_id": r.get::<_, String>(2)?,
                        "project_id": r.get::<_, Option<String>>(3)?,
                        "updated_at": r.get::<_, i64>(4)?,
                    }))
                }) {
                    for row in rows.flatten() {
                        session_links.push(row);
                    }
                }
            }
        }
    }
    build_project_routes(data_dir, &catalog_projects, &session_links)
}

pub fn resolve_project_route(data_dir: &Path, query: &str) -> Option<ProjectRouteSummary> {
    let routes = load_project_routes_from_dir(data_dir);
    match_project_route(&routes, query).cloned()
}

pub fn execute_project_workspace_status(data_dir: &Path, args: &Value) -> Result<Value, String> {
    let proj_query = args
        .get("project")
        .or_else(|| args.get("project_id"))
        .or_else(|| args.get("projectId"))
        .or_else(|| args.get("slug"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let resolved_route = proj_query.and_then(|q| resolve_project_route(data_dir, q));

    let raw_conn = args
        .get("connection_id")
        .or_else(|| args.get("connectionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let conn_id = if let Some(rc) = raw_conn {
        resolve_connection_alias(data_dir, rc)
    } else if let Some(cid) = resolved_route
        .as_ref()
        .and_then(|r| r.primary_connection_id.as_deref())
    {
        resolve_connection_alias(data_dir, cid)
    } else {
        "local".to_string()
    };

    let mut forward = args.clone();
    if let Some(obj) = forward.as_object_mut() {
        obj.insert("connectionId".to_string(), json!(conn_id));
        let has_ws = obj
            .get("workspace")
            .or_else(|| obj.get("path"))
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if !has_ws {
            if let Some(ws) = resolved_route
                .as_ref()
                .and_then(|r| r.workspace_path.as_deref())
            {
                obj.insert("workspace".to_string(), json!(ws));
            }
        }
    }
    let mut out = route_peer_rpc(data_dir, &conn_id, "app_node_project_status", &forward)?;
    if let Some(obj) = out.as_object_mut() {
        obj.insert("connection_id".to_string(), json!(conn_id));
        if let Some(r) = resolved_route {
            obj.insert("resolved_project_id".to_string(), json!(r.project_id));
            if let Some(lbl) = r.primary_node_label {
                obj.insert("resolved_node_label".to_string(), json!(lbl));
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 2. Ephemeral Nonce-Guarded Read-Only Tailscale/Loopback Preview Server
// ---------------------------------------------------------------------------

struct ActivePreviewServer {
    stop: Arc<AtomicBool>,
    bind_addr: SocketAddr,
}

fn preview_registry() -> &'static Mutex<HashMap<String, ActivePreviewServer>> {
    static REG: OnceLock<Mutex<HashMap<String, ActivePreviewServer>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

fn is_tailscale_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

fn detect_tailscale_ipv4() -> Option<Ipv4Addr> {
    let mut cmd = Command::new("tailscale");
    cmd.args(["ip", "-4"]);
    let (ok, stdout, _) = run_command_with_timeout(&mut cmd, Duration::from_secs(3), 4096).ok()?;
    if !ok {
        return None;
    }
    let first = stdout.lines().next()?.trim();
    let ip = first.parse::<Ipv4Addr>().ok()?;
    if is_tailscale_ipv4(ip) {
        Some(ip)
    } else {
        None
    }
}

fn guess_static_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("wasm") => "application/wasm",
        Some("glb") => "model/gltf-binary",
        Some("gltf") => "model/gltf+json",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn is_compressible_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || mime.starts_with("application/javascript")
        || mime.starts_with("application/json")
        || mime == "image/svg+xml"
        || mime == "model/gltf+json"
}

fn handle_preview_http_conn(
    mut stream: TcpStream,
    root: &Path,
    nonce: &str,
    _conn_guard: ActiveConnGuard,
) {
    let req_deadline = Instant::now() + Duration::from_secs(240);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut buf = [0u8; 8192];
    let Ok(n) = stream.read(&mut buf) else {
        return;
    };
    if n == 0 {
        return;
    }
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let accepts_gzip = req_str.lines().skip(1).any(|line| {
        if let Some((k, v)) = line.split_once(':') {
            k.trim().eq_ignore_ascii_case("accept-encoding")
                && v.to_ascii_lowercase().contains("gzip")
        } else {
            false
        }
    });
    let first_line = req_str.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");
    if method != "GET" && method != "HEAD" {
        let _ = stream.write_all(
            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let path_only = raw_target.split('?').next().unwrap_or("");
    let prefix = format!("/{nonce}/");
    let Some(rel_raw) = path_only.strip_prefix(&prefix) else {
        let _ = stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let rel_clean = if rel_raw.is_empty() {
        "index.html"
    } else {
        rel_raw
    };
    if rel_clean.contains("..")
        || rel_clean.contains('\\')
        || rel_clean.starts_with('/')
        || rel_clean.split('/').any(|seg| seg.starts_with('.'))
    {
        let _ = stream.write_all(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }

    let joined = root.join(rel_clean);
    let target = if joined.is_dir() {
        joined.join("index.html")
    } else {
        joined
    };
    if has_symlink_or_hidden_under(root, &target) {
        let _ = stream.write_all(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let Ok(canon) = std::fs::canonicalize(&target) else {
        let _ = stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    // Post-canonicalization containment AND hidden-component check
    if !canon.starts_with(root) || !canon.is_file() || has_hidden_relative_component(root, &canon) {
        let _ = stream.write_all(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let Ok(meta) = std::fs::metadata(&canon) else {
        let _ = stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let file_len = meta.len();
    if file_len > MAX_PREVIEW_FILE_BYTES {
        let _ = stream.write_all(
            b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let mime = guess_static_mime(&canon);
    if method == "GET" && accepts_gzip && file_len > 4096 && is_compressible_mime(mime) {
        if let Ok(raw_bytes) = std::fs::read(&canon) {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            if enc.write_all(&raw_bytes).is_ok() {
                if let Ok(gz_bytes) = enc.finish() {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Encoding: gzip\r\nVary: Accept-Encoding\r\nContent-Length: {}\r\nCache-Control: private, max-age=600\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                        gz_bytes.len()
                    );
                    if stream.write_all(header.as_bytes()).is_ok() {
                        for chunk in gz_bytes.chunks(64 * 1024) {
                            if Instant::now() >= req_deadline || stream.write_all(chunk).is_err() {
                                break;
                            }
                        }
                    }
                    return;
                }
            }
        }
    }
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {file_len}\r\nCache-Control: private, max-age=600\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() || method == "HEAD" {
        return;
    }
    let Ok(mut f) = std::fs::File::open(&canon) else {
        return;
    };
    let mut chunk = [0u8; 64 * 1024];
    let mut sent = 0u64;
    while sent < file_len && Instant::now() < req_deadline {
        let Ok(read_n) = f.read(&mut chunk) else {
            break;
        };
        if read_n == 0 {
            break;
        }
        let to_send = read_n.min((file_len - sent) as usize);
        if stream.write_all(&chunk[..to_send]).is_err() {
            break;
        }
        sent += to_send as u64;
    }
}

pub fn rpc_preview_start(data_dir: &Path, args: &Value) -> Result<Value, &'static str> {
    let raw_ws = args
        .get("workspace")
        .or_else(|| args.get("source_workspace"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let root = validate_authorized_workspace_dir(data_dir, raw_ws)?;
    let ttl_secs = args
        .get("ttl_secs")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PREVIEW_TTL_SECS)
        .clamp(30, MAX_PREVIEW_TTL_SECS);
    let loopback_only = args
        .get("loopback_only")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    {
        let reg = preview_registry().lock().unwrap_or_else(|e| e.into_inner());
        if reg.len() >= MAX_ACTIVE_PREVIEW_SERVERS {
            return Err("OFFLOAD_PREVIEW_LIMIT");
        }
    }

    // Strict interface binding: loopback for local jobs, verified Tailscale IPv4 for remote jobs (never 0.0.0.0)
    let bind_ip: Ipv4Addr = if loopback_only {
        Ipv4Addr::LOCALHOST
    } else {
        detect_tailscale_ipv4().ok_or("OFFLOAD_TAILSCALE_UNAVAILABLE")?
    };

    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(bind_ip), 0))
        .map_err(|_| "OFFLOAD_PREVIEW_START_FAILED")?;
    let local_addr = listener
        .local_addr()
        .map_err(|_| "OFFLOAD_PREVIEW_START_FAILED")?;
    let port = local_addr.port();
    let _ = listener.set_nonblocking(true);

    let server_id = format!("prev-{}", random_hex(8));
    let nonce = random_hex(16);
    let stop = Arc::new(AtomicBool::new(false));
    let active_conns = Arc::new(AtomicUsize::new(0));

    {
        let mut reg = preview_registry().lock().unwrap_or_else(|e| e.into_inner());
        if reg.len() >= MAX_ACTIVE_PREVIEW_SERVERS {
            return Err("OFFLOAD_PREVIEW_LIMIT");
        }
        reg.insert(
            server_id.clone(),
            ActivePreviewServer {
                stop: Arc::clone(&stop),
                bind_addr: local_addr,
            },
        );
    }

    let stop_bg = Arc::clone(&stop);
    let nonce_bg = nonce.clone();
    let root_bg = root.clone();
    let sid_bg = server_id.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(ttl_secs);
        while !stop_bg.load(Ordering::Relaxed) && Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let cur = active_conns.fetch_add(1, Ordering::AcqRel);
                    if cur >= MAX_PREVIEW_CONCURRENT_CONNS {
                        active_conns.fetch_sub(1, Ordering::AcqRel);
                        let _ = stream.write_all(
                            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        continue;
                    }
                    let guard = ActiveConnGuard(Arc::clone(&active_conns));
                    let _ = stream.set_nonblocking(false);
                    let r = root_bg.clone();
                    let n = nonce_bg.clone();
                    std::thread::spawn(move || handle_preview_http_conn(stream, &r, &n, guard));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }
        let mut reg = preview_registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.remove(&sid_bg);
    });

    let preview_url = format!("http://{bind_ip}:{port}/{nonce}/");
    Ok(json!({
        "ok": true,
        "server_id": server_id,
        "port": port,
        "bind_ip": bind_ip.to_string(),
        "preview_url": preview_url,
        "local_url": preview_url,
        "ttl_secs": ttl_secs,
        "workspace": root.to_string_lossy().to_string(),
    }))
}

pub fn rpc_preview_stop(args: &Value) -> Result<Value, &'static str> {
    let server_id = args
        .get("server_id")
        .or_else(|| args.get("serverId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("OFFLOAD_PREVIEW_NOT_FOUND")?;
    let entry = {
        let mut reg = preview_registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.remove(server_id)
    };
    let Some(active) = entry else {
        return Ok(json!({ "ok": true, "already_stopped": true }));
    };
    active.stop.store(true, Ordering::Relaxed);
    let _ = TcpStream::connect_timeout(&active.bind_addr, Duration::from_millis(200));
    Ok(json!({ "ok": true, "stopped": server_id }))
}

// ---------------------------------------------------------------------------
// 3. Stateless Worker RPC (Runs on GPU Node e.g. bobbik-pc or CPU Fallback)
// ---------------------------------------------------------------------------

fn find_python_bin() -> Option<&'static str> {
    for bin in ["python3", "python"] {
        if let Ok(out) = Command::new(bin).arg("--version").output() {
            if out.status.success() {
                return Some(bin);
            }
        }
    }
    None
}

enum WorkerJobState {
    Running { started_at: Instant },
    Completed { result: Value, finished_at: Instant },
    Failed { error: &'static str, finished_at: Instant },
}

const MAX_ACTIVE_WORKER_JOBS: usize = 2;

fn worker_job_registry() -> &'static Mutex<HashMap<String, WorkerJobState>> {
    static REG: OnceLock<Mutex<HashMap<String, WorkerJobState>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

fn prune_finished_worker_jobs(map: &mut HashMap<String, WorkerJobState>) {
    let now = Instant::now();
    map.retain(|_, st| match st {
        WorkerJobState::Running { started_at } => now.duration_since(*started_at) < Duration::from_secs(600),
        WorkerJobState::Completed { finished_at, .. }
        | WorkerJobState::Failed { finished_at, .. } => now.duration_since(*finished_at) < Duration::from_secs(300),
    });
}

fn run_webgl_worker_sync(args: &Value) -> Result<Value, &'static str> {
    let raw_url = args
        .get("preview_url")
        .or_else(|| args.get("previewUrl"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let preview_url = validate_internal_preview_url(raw_url)?;
    let python_bin = find_python_bin().ok_or("OFFLOAD_PYTHON_UNAVAILABLE")?;

    let width = args
        .get("width")
        .and_then(Value::as_u64)
        .unwrap_or(1280)
        .clamp(320, 2560);
    let height = args
        .get("height")
        .and_then(Value::as_u64)
        .unwrap_or(720)
        .clamp(240, 1440);
    let entry_path = args
        .get("entry_path")
        .or_else(|| args.get("entryPath"))
        .and_then(Value::as_str)
        .unwrap_or("index.html")
        .trim()
        .trim_start_matches('/')
        .to_string();
    let software_fallback = args
        .get("software_fallback")
        .or_else(|| args.get("softwareFallback"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let views = sanitize_webgl_views(args);

    let temp_dir = std::env::temp_dir().join(format!("bob-offload-{}", random_hex(8)));
    std::fs::create_dir_all(&temp_dir).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let cleanup = TempDirGuard(temp_dir.clone());

    let script_path = temp_dir.join("verify.py");
    let spec_path = temp_dir.join("spec.json");
    let result_path = temp_dir.join("result.json");
    let out_dir = temp_dir.join("out");

    std::fs::write(&script_path, EMBEDDED_WEBGL_VERIFY_PY)
        .map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let spec = json!({
        "preview_url": preview_url,
        "entry_path": entry_path,
        "width": width,
        "height": height,
        "software_fallback": software_fallback,
        "views": views,
        "out_dir": out_dir.to_string_lossy().to_string(),
    });
    std::fs::write(
        &spec_path,
        serde_json::to_vec_pretty(&spec).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?,
    )
    .map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;

    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(270)
        .clamp(30, 360);
    let mut cmd = Command::new(python_bin);
    cmd.arg("-X")
        .arg("utf8")
        .arg(&script_path)
        .arg(&spec_path)
        .arg(&result_path);

    let (ok, _stdout, stderr_buf) =
        run_command_with_timeout(&mut cmd, Duration::from_secs(timeout_secs), 64 * 1024)?;
    if !ok {
        if stderr_buf.contains("OFFLOAD_BROWSER_NOT_FOUND") {
            return Err("OFFLOAD_BROWSER_NOT_FOUND");
        }
        return Err("OFFLOAD_WORKER_EXEC_FAILED");
    }

    let raw = std::fs::read(&result_path).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let mut parsed: Value =
        serde_json::from_slice(&raw).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let cleaned_up = cleanup.cleanup_and_verify();
    if let Some(obj) = parsed.as_object_mut() {
        obj.insert("cleaned_up".to_string(), json!(cleaned_up));
        obj.insert("host_gpus".to_string(), json!(probe_local_gpus()));
    }
    Ok(parsed)
}

pub fn rpc_webgl_worker(args: &Value) -> Result<Value, &'static str> {
    // Poll mode: short-poll an async worker job (prevents Cloudflare/reverse-proxy 100s timeouts)
    if let Some(poll_id) = args
        .get("poll_job_id")
        .or_else(|| args.get("pollJobId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let mut reg = worker_job_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        prune_finished_worker_jobs(&mut reg);
        match reg.get(poll_id) {
            None => return Err("OFFLOAD_RUN_NOT_FOUND"),
            Some(WorkerJobState::Running { .. }) => {
                return Ok(json!({ "ok": true, "status": "running", "job_id": poll_id }));
            }
            Some(WorkerJobState::Completed { .. }) | Some(WorkerJobState::Failed { .. }) => {}
        }
        return match reg.remove(poll_id) {
            Some(WorkerJobState::Completed { result, .. }) => {
                Ok(json!({ "ok": true, "status": "completed", "job_id": poll_id, "result": result }))
            }
            Some(WorkerJobState::Failed { error, .. }) => Err(error),
            _ => Err("OFFLOAD_RUN_NOT_FOUND"),
        };
    }

    if args.get("async").and_then(Value::as_bool).unwrap_or(false) {
        let raw_url = args
            .get("preview_url")
            .or_else(|| args.get("previewUrl"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let _ = validate_internal_preview_url(raw_url)?;
        let _ = find_python_bin().ok_or("OFFLOAD_PYTHON_UNAVAILABLE")?;

        let job_id = format!("wjob-{}", random_hex(8));
        {
            let mut reg = worker_job_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            prune_finished_worker_jobs(&mut reg);
            let running = reg
                .values()
                .filter(|s| matches!(s, WorkerJobState::Running { .. }))
                .count();
            if running >= MAX_ACTIVE_WORKER_JOBS {
                return Err("OFFLOAD_BUSY");
            }
            reg.insert(
                job_id.clone(),
                WorkerJobState::Running {
                    started_at: Instant::now(),
                },
            );
        }
        let bg_id = job_id.clone();
        let bg_args = args.clone();
        std::thread::spawn(move || {
            let outcome = run_webgl_worker_sync(&bg_args);
            let mut reg = worker_job_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match outcome {
                Ok(result) => {
                    reg.insert(
                        bg_id,
                        WorkerJobState::Completed {
                            result,
                            finished_at: Instant::now(),
                        },
                    );
                }
                Err(error) => {
                    reg.insert(
                        bg_id,
                        WorkerJobState::Failed {
                            error,
                            finished_at: Instant::now(),
                        },
                    );
                }
            }
        });
        return Ok(json!({ "ok": true, "status": "running", "job_id": job_id }));
    }

    run_webgl_worker_sync(args)
}

// ---------------------------------------------------------------------------
// 4. Hub Orchestrator (`webgl_verify` & `colab_batch`) + Async Runner
// ---------------------------------------------------------------------------

struct PreviewStopGuard {
    data_dir: PathBuf,
    source_conn: String,
    server_id: String,
}

impl Drop for PreviewStopGuard {
    fn drop(&mut self) {
        let _ = route_peer_rpc(
            &self.data_dir,
            &self.source_conn,
            "app_node_offload_preview_stop",
            &json!({ "server_id": self.server_id }),
        );
    }
}

fn encode_frames_to_mp4(
    frames_b64: &[String],
    fps: f64,
    out_mp4: &Path,
) -> Result<u64, &'static str> {
    if frames_b64.is_empty() {
        return Err("OFFLOAD_WORKER_EXEC_FAILED");
    }
    let tmp = std::env::temp_dir().join(format!("bob-ff-{}", random_hex(6)));
    std::fs::create_dir_all(&tmp).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let _guard = TempDirGuard(tmp.clone());

    for (idx, b64) in frames_b64.iter().enumerate() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
        let frame_path = tmp.join(format!("frame_{idx:04}.jpg"));
        std::fs::write(&frame_path, bytes).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    }

    let safe_fps = fps.clamp(2.0, 30.0);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-framerate", &format!("{safe_fps:.2}"), "-i"])
        .arg(tmp.join("frame_%04d.jpg"))
        .args([
            "-vf",
            "scale=trunc(iw/2)*2:trunc(ih/2)*2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-crf",
            "24",
        ])
        .arg(out_mp4);

    let (ok, _, _) = run_command_with_timeout(&mut cmd, Duration::from_secs(60), 16 * 1024)?;
    if !ok {
        return Err("OFFLOAD_WORKER_EXEC_FAILED");
    }
    let meta = std::fs::metadata(out_mp4).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    if meta.len() == 0 || meta.len() as usize > MAX_OFFLOAD_MEDIA_BYTES {
        let _ = std::fs::remove_file(out_mp4);
        return Err("OFFLOAD_MEDIA_TOO_LARGE");
    }
    Ok(meta.len())
}

fn execute_webgl_verify_job_with_id(
    data_dir: &Path,
    run_id: &str,
    started_at: i64,
    args: &Value,
) -> Result<OffloadManifest, String> {
    let source_conn = args
        .get("source_connection_id")
        .or_else(|| args.get("sourceConnectionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local")
        .to_string();
    let source_workspace = args
        .get("source_workspace")
        .or_else(|| args.get("sourceWorkspace"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "OFFLOAD_WORKSPACE_REQUIRED".to_string())?
        .to_string();
    let allow_fallback = args
        .get("allow_fallback")
        .or_else(|| args.get("allowFallback"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let requested_target = args
        .get("target_connection_id")
        .or_else(|| args.get("targetConnectionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();

    let mut target_conn = if requested_target.eq_ignore_ascii_case("auto") {
        let cluster = execute_cluster_compute_status(data_dir)?;
        cluster["recommended"]["webgl_gpu_node"]
            .as_str()
            .map(ToString::to_string)
            .unwrap_or_default()
    } else {
        requested_target.clone()
    };

    let mut fallback_used = false;
    if target_conn.is_empty() {
        if !allow_fallback {
            return Err("OFFLOAD_NO_GPU_NODE_ONLINE".to_string());
        }
        target_conn = source_conn.clone();
        fallback_used = true;
    }

    let same_node = source_conn == target_conn;
    let preview_info = route_peer_rpc(
        data_dir,
        &source_conn,
        "app_node_offload_preview_start",
        &json!({
            "workspace": source_workspace,
            "ttl_secs": DEFAULT_PREVIEW_TTL_SECS,
            "loopback_only": same_node,
        }),
    )?;
    let server_id = preview_info["server_id"]
        .as_str()
        .ok_or_else(|| "OFFLOAD_PREVIEW_START_FAILED".to_string())?
        .to_string();
    let _stop_guard = PreviewStopGuard {
        data_dir: data_dir.to_path_buf(),
        source_conn: source_conn.clone(),
        server_id,
    };

    let preview_url = preview_info["preview_url"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let width = args.get("width").and_then(Value::as_u64).unwrap_or(1280);
    let height = args.get("height").and_then(Value::as_u64).unwrap_or(720);
    let entry_path = args
        .get("entry_path")
        .or_else(|| args.get("entryPath"))
        .and_then(Value::as_str)
        .unwrap_or("index.html");
    let views = sanitize_webgl_views(args);

    let mut executor_node = target_conn.clone();
    let invoke_worker = |node: &str, mut w_args: Value| -> Result<Value, String> {
        if let Some(obj) = w_args.as_object_mut() {
            obj.insert("async".to_string(), json!(true));
        }
        let started = route_peer_rpc(data_dir, node, "app_node_offload_webgl_worker", &w_args)?;
        if started["status"].as_str() == Some("running") {
            let job_id = started["job_id"]
                .as_str()
                .ok_or_else(|| "OFFLOAD_WORKER_EXEC_FAILED".to_string())?
                .to_string();
            let poll_deadline = Instant::now() + Duration::from_secs(340);
            while Instant::now() < poll_deadline {
                std::thread::sleep(Duration::from_secs(3));
                let polled = route_peer_rpc(
                    data_dir,
                    node,
                    "app_node_offload_webgl_worker",
                    &json!({ "poll_job_id": job_id }),
                )?;
                match polled["status"].as_str() {
                    Some("running") => continue,
                    Some("completed") => return Ok(polled["result"].clone()),
                    _ => return Err("OFFLOAD_WORKER_EXEC_FAILED".to_string()),
                }
            }
            return Err("OFFLOAD_WORKER_TIMEOUT".to_string());
        }
        Ok(started)
    };
    let worker_args = json!({
        "preview_url": preview_url,
        "entry_path": entry_path,
        "width": width,
        "height": height,
        "views": views,
        "software_fallback": fallback_used,
    });
    let worker_res = match invoke_worker(&executor_node, worker_args) {
        Ok(v) => v,
        Err(first_err) => {
            if allow_fallback && executor_node != source_conn {
                // Start a fresh loopback-only preview on source for safe local fallback
                let fb_prev = route_peer_rpc(
                    data_dir,
                    &source_conn,
                    "app_node_offload_preview_start",
                    &json!({
                        "workspace": source_workspace,
                        "ttl_secs": DEFAULT_PREVIEW_TTL_SECS,
                        "loopback_only": true,
                    }),
                )?;
                let fb_sid = fb_prev["server_id"]
                    .as_str()
                    .ok_or_else(|| "OFFLOAD_PREVIEW_START_FAILED".to_string())?
                    .to_string();
                let _fb_stop = PreviewStopGuard {
                    data_dir: data_dir.to_path_buf(),
                    source_conn: source_conn.clone(),
                    server_id: fb_sid,
                };
                executor_node = source_conn.clone();
                fallback_used = true;
                let fb_args = json!({
                    "preview_url": fb_prev["preview_url"],
                    "entry_path": entry_path,
                    "width": width,
                    "height": height,
                    "views": views,
                    "software_fallback": true,
                });
                invoke_worker(&executor_node, fb_args)
                    .map_err(|fb_err| format!("{first_err}; fallback_failed: {fb_err}"))?
            } else {
                return Err(first_err);
            }
        }
    };

    let run_dir = offload_run_dir(data_dir, run_id).map_err(ToString::to_string)?;
    std::fs::create_dir_all(&run_dir).map_err(|_| "OFFLOAD_STORE_IO_FAILED".to_string())?;

    let mut saved_artifacts: Vec<OffloadArtifact> = Vec::new();
    let mut mp4_failed = false;
    if let Some(raw_arts) = worker_res.get("artifacts").and_then(Value::as_array) {
        for art in raw_arts {
            let kind = art["kind"].as_str().unwrap_or("");
            let raw_fname = art["filename"].as_str().unwrap_or("");
            let Ok(fname) = validate_safe_id(raw_fname) else {
                continue;
            };
            let label = art["label"].as_str().unwrap_or(fname).to_string();
            if kind == "image" {
                if let Some(b64) = art["base64"].as_str() {
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                        if bytes.len() <= MAX_OFFLOAD_MEDIA_BYTES {
                            let out_path = run_dir.join(fname);
                            if std::fs::write(&out_path, &bytes).is_ok() {
                                saved_artifacts.push(OffloadArtifact {
                                    label,
                                    kind: "image".to_string(),
                                    filename: fname.to_string(),
                                    mime: art["mime"].as_str().unwrap_or("image/png").to_string(),
                                    size_bytes: bytes.len() as u64,
                                    media_url: format!("/api/offload/media/{run_id}/{fname}"),
                                    run_id: run_id.to_string(),
                                });
                            }
                        }
                    }
                }
            } else if kind == "frame_sequence" {
                let frames: Vec<String> = art["frames_jpeg_b64"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let fps = art["fps"].as_f64().unwrap_or(8.0);
                let out_mp4 = run_dir.join(fname);
                match encode_frames_to_mp4(&frames, fps, &out_mp4) {
                    Ok(size_bytes) => {
                        saved_artifacts.push(OffloadArtifact {
                            label,
                            kind: "video".to_string(),
                            filename: fname.to_string(),
                            mime: "video/mp4".to_string(),
                            size_bytes,
                            media_url: format!("/api/offload/media/{run_id}/{fname}"),
                            run_id: run_id.to_string(),
                        });
                    }
                    Err(_) => {
                        mp4_failed = true;
                    }
                }
            }
        }
    }

    let gpu_renderer = worker_res["gpu_renderer"]
        .as_str()
        .map(ToString::to_string);
    let is_hardware_gpu = worker_res["is_hardware_gpu"].as_bool().unwrap_or(false);
    let all_views_verified = worker_res["all_views_verified"].as_bool().unwrap_or(false);
    let cleaned_up = worker_res["cleaned_up"].as_bool().unwrap_or(false);
    let fps_valid = is_hardware_gpu && !fallback_used && all_views_verified;

    let metrics = json!({
        "browser": worker_res["browser"],
        "gpu_renderer": gpu_renderer,
        "is_hardware_gpu": is_hardware_gpu,
        "all_views_verified": all_views_verified,
        "blocked_external_requests": worker_res["blocked_external_requests"],
        "mp4_encode_failed": mp4_failed,
        "width": worker_res["width"],
        "height": worker_res["height"],
        "views": worker_res["views"],
    });
    let _ = std::fs::write(
        run_dir.join("perf.json"),
        serde_json::to_vec_pretty(&metrics).unwrap_or_default(),
    );

    let finished_at = now_millis();
    let status = if !all_views_verified {
        "failed"
    } else if fallback_used {
        "completed_fallback"
    } else {
        "completed"
    };
    let manifest = OffloadManifest {
        run_id: run_id.to_string(),
        job_type: OffloadJobType::WebglVerify,
        status: status.to_string(),
        source_connection_id: source_conn,
        source_workspace: Some(source_workspace),
        target_connection_id: requested_target,
        executor_node,
        gpu_used: gpu_renderer,
        is_hardware_gpu,
        fallback_used,
        fps_valid,
        started_at,
        finished_at,
        duration_ms: (finished_at - started_at).max(0),
        metrics,
        artifacts: saved_artifacts,
        cleaned_up,
        colab_receipt: None,
        error: if !all_views_verified {
            Some("OFFLOAD_VERIFICATION_INCOMPLETE".to_string())
        } else {
            None
        },
    };
    save_offload_manifest(data_dir, &manifest).map_err(ToString::to_string)?;
    Ok(manifest)
}

/// Strictly tears down ONLY the session created by this job (`stop -s <session>`).
/// Never runs account-wide `stop --all`, protecting concurrent or interactive Colab sessions.
struct ColabSessionGuard {
    cli: PathBuf,
    session_name: String,
    created: bool,
    stopped: bool,
}

impl ColabSessionGuard {
    fn stop_now(&mut self) -> bool {
        if !self.created || self.stopped {
            self.stopped = true;
            return true;
        }
        let mut cmd = Command::new(&self.cli);
        cmd.args(["stop", "-s", &self.session_name]);
        let ok = run_command_with_timeout(&mut cmd, Duration::from_secs(30), 16 * 1024)
            .map(|(s, _, _)| s)
            .unwrap_or(false);
        self.stopped = true;
        ok
    }
}

impl Drop for ColabSessionGuard {
    fn drop(&mut self) {
        if self.created && !self.stopped {
            let _ = self.stop_now();
        }
    }
}

fn execute_colab_batch_job_with_id(
    data_dir: &Path,
    run_id: &str,
    started_at: i64,
    args: &Value,
) -> Result<OffloadManifest, String> {
    let script_content = args
        .get("script_content")
        .or_else(|| args.get("scriptContent"))
        .and_then(Value::as_str)
        .unwrap_or("");
    validate_colab_script(script_content).map_err(ToString::to_string)?;

    let raw_tier = args
        .get("gpu_tier")
        .or_else(|| args.get("gpuTier"))
        .and_then(Value::as_str)
        .unwrap_or("T4");
    let gpu_tier = validate_colab_gpu_tier(raw_tier).map_err(ToString::to_string)?;

    let Some(cli_path) = find_colab_cli_path() else {
        return Err("OFFLOAD_COLAB_CLI_UNAVAILABLE".to_string());
    };

    let session_name = format!("bob-{}", random_hex(5));
    let high_mem = args
        .get("high_mem")
        .or_else(|| args.get("highMem"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let output_paths: Vec<String> = args
        .get("output_paths")
        .or_else(|| args.get("outputPaths"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| s.starts_with("/content/") && !s.contains(".."))
                .map(ToString::to_string)
                .take(8)
                .collect()
        })
        .unwrap_or_default();

    let run_dir = offload_run_dir(data_dir, run_id).map_err(ToString::to_string)?;
    std::fs::create_dir_all(&run_dir).map_err(|_| "OFFLOAD_STORE_IO_FAILED".to_string())?;
    let tmp_dir = std::env::temp_dir().join(format!("bob-colab-{}", random_hex(6)));
    std::fs::create_dir_all(&tmp_dir).map_err(|_| "OFFLOAD_COLAB_EXEC_FAILED".to_string())?;
    let _tmp_guard = TempDirGuard(tmp_dir.clone());
    let script_path = tmp_dir.join("job.py");
    std::fs::write(&script_path, script_content)
        .map_err(|_| "OFFLOAD_COLAB_EXEC_FAILED".to_string())?;

    let mut new_cmd = Command::new(&cli_path);
    new_cmd.args(["new", "-s", &session_name]);
    if gpu_tier != "CPU" {
        new_cmd.args(["--gpu", &gpu_tier]);
    }
    if high_mem {
        new_cmd.arg("--high-mem");
    }

    // Arm teardown BEFORE running `new` so even a timeout after remote allocation
    // triggers per-session `stop -s <session_name>` cleanup on drop.
    let mut guard = ColabSessionGuard {
        cli: cli_path.clone(),
        session_name: session_name.clone(),
        created: true,
        stopped: false,
    };

    let (new_ok, _, _) =
        run_command_with_timeout(&mut new_cmd, Duration::from_secs(60), 32 * 1024)
            .map_err(ToString::to_string)?;
    if !new_ok {
        return Err("OFFLOAD_COLAB_EXEC_FAILED".to_string());
    }

    let exec_timeout = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(600)
        .clamp(30, 1200);
    let mut exec_cmd = Command::new(&cli_path);
    exec_cmd
        .args(["exec", "-s", &session_name, "-f"])
        .arg(&script_path);
    let (exec_ok, stdout_raw, stderr_raw) =
        run_command_with_timeout(&mut exec_cmd, Duration::from_secs(exec_timeout), 64 * 1024)
            .unwrap_or((false, String::new(), "OFFLOAD_WORKER_TIMEOUT".to_string()));
    let stdout_excerpt: String = stdout_raw.chars().take(2000).collect();
    let stderr_excerpt: String = stderr_raw.chars().take(1000).collect();

    let mut saved_artifacts: Vec<OffloadArtifact> = Vec::new();
    for remote_p in &output_paths {
        let Some(base_name) = remote_p.rsplit('/').next() else {
            continue;
        };
        let Ok(clean_name) = validate_safe_id(base_name) else {
            continue;
        };
        let local_dest = run_dir.join(clean_name);
        let mut dl_cmd = Command::new(&cli_path);
        dl_cmd
            .args(["download", "-s", &session_name, remote_p])
            .arg(&local_dest);
        if let Ok((true, _, _)) =
            run_command_with_timeout(&mut dl_cmd, Duration::from_secs(60), 16 * 1024)
        {
            if let Ok(meta) = std::fs::metadata(&local_dest) {
                if meta.len() as usize <= MAX_OFFLOAD_MEDIA_BYTES {
                    let mime = guess_static_mime(&local_dest).to_string();
                    let kind = if mime.starts_with("image/") {
                        "image"
                    } else if mime.starts_with("video/") {
                        "video"
                    } else {
                        "file"
                    };
                    saved_artifacts.push(OffloadArtifact {
                        label: clean_name.to_string(),
                        kind: kind.to_string(),
                        filename: clean_name.to_string(),
                        mime,
                        size_bytes: meta.len(),
                        media_url: format!("/api/offload/media/{run_id}/{clean_name}"),
                        run_id: run_id.to_string(),
                    });
                } else {
                    let _ = std::fs::remove_file(&local_dest);
                }
            }
        }
    }

    // Teardown ONLY this session and verify it no longer appears in `sessions`
    let stop_ok = guard.stop_now();
    let mut sess_cmd = Command::new(&cli_path);
    sess_cmd.arg("sessions");
    let (sess_ok, sessions_txt, _) =
        run_command_with_timeout(&mut sess_cmd, Duration::from_secs(20), 32 * 1024)
            .unwrap_or((false, String::new(), String::new()));
    let session_gone = stop_ok && sess_ok && !sessions_txt.contains(&session_name);

    let mut usage_cmd = Command::new(&cli_path);
    usage_cmd.arg("usage");
    let usage_txt = run_command_with_timeout(&mut usage_cmd, Duration::from_secs(20), 16 * 1024)
        .map(|(_, s, _)| s.trim().to_string())
        .unwrap_or_default();

    let finished_at = now_millis();
    let overall_ok = exec_ok && session_gone;
    let manifest = OffloadManifest {
        run_id: run_id.to_string(),
        job_type: OffloadJobType::ColabBatch,
        status: if overall_ok {
            "completed".to_string()
        } else {
            "failed".to_string()
        },
        source_connection_id: "local".to_string(),
        source_workspace: None,
        target_connection_id: format!("colab:{gpu_tier}"),
        executor_node: format!("colab:{gpu_tier}"),
        gpu_used: Some(format!("Colab {gpu_tier}")),
        is_hardware_gpu: gpu_tier != "CPU",
        fallback_used: false,
        fps_valid: false,
        started_at,
        finished_at,
        duration_ms: (finished_at - started_at).max(0),
        metrics: json!({
            "session_name": session_name,
            "stdout_excerpt": stdout_excerpt,
            "stderr_excerpt": stderr_excerpt,
            "exit_ok": exec_ok,
            "session_stopped": session_gone,
        }),
        artifacts: saved_artifacts,
        cleaned_up: session_gone,
        colab_receipt: Some(json!({
            "session_name": session_name,
            "session_removed": session_gone,
            "usage": usage_txt,
            "sessions": sessions_txt.trim(),
        })),
        error: if !session_gone {
            Some("OFFLOAD_COLAB_CLEANUP_FAILED".to_string())
        } else if !exec_ok {
            Some("OFFLOAD_COLAB_EXEC_FAILED".to_string())
        } else {
            None
        },
    };
    save_offload_manifest(data_dir, &manifest).map_err(ToString::to_string)?;
    Ok(manifest)
}

/// Starts a stateless offload job asynchronously (non-blocking, safe to call from `BobToolBus`
/// without holding `NodeContext` mutex), persisting the final result card to `kernel.sqlite`.
/// Pass `sync: true` only from unlocked HTTP/RPC callers that explicitly want to wait inline.
fn enrich_offload_args_from_project_route(data_dir: &Path, args: &Value) -> Value {
    let mut enriched = args.clone();
    let Some(obj) = enriched.as_object_mut() else {
        return enriched;
    };
    let proj_query = obj
        .get("project")
        .or_else(|| obj.get("project_id"))
        .or_else(|| obj.get("projectId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let route = proj_query
        .as_deref()
        .and_then(|q| resolve_project_route(data_dir, q));

    // Resolve source_connection_id (alias or project route)
    let explicit_src = obj
        .get("source_connection_id")
        .or_else(|| obj.get("sourceConnectionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let resolved_src = if let Some(s) = explicit_src {
        Some(resolve_connection_alias(data_dir, &s))
    } else {
        route
            .as_ref()
            .and_then(|r| r.primary_connection_id.as_deref())
            .map(|c| resolve_connection_alias(data_dir, c))
    };
    if let Some(src) = resolved_src {
        obj.insert("source_connection_id".to_string(), json!(src));
    }

    // Resolve target_connection_id alias (preserving "auto" and "local")
    if let Some(tgt) = obj
        .get("target_connection_id")
        .or_else(|| obj.get("targetConnectionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
    {
        obj.insert(
            "target_connection_id".to_string(),
            json!(resolve_connection_alias(data_dir, &tgt)),
        );
    }

    // Resolve source_workspace from project route (preferring last WebGL preview workspace)
    let has_ws = obj
        .get("source_workspace")
        .or_else(|| obj.get("sourceWorkspace"))
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_ws {
        if let Some(ws) = route
            .as_ref()
            .and_then(|r| r.last_preview_workspace.as_deref().or(r.workspace_path.as_deref()))
        {
            obj.insert("source_workspace".to_string(), json!(ws));
        }
    }
    enriched
}

pub fn execute_offload_compute_job(data_dir: &Path, args: &Value) -> Result<Value, String> {
    let resolved_args = enrich_offload_args_from_project_route(data_dir, args);
    let args = &resolved_args;
    let raw_type = args
        .get("job_type")
        .or_else(|| args.get("jobType"))
        .and_then(Value::as_str)
        .unwrap_or("webgl_verify");
    let job_type = OffloadJobType::parse(raw_type).map_err(ToString::to_string)?;

    // Fast synchronous input validation before spawning background thread
    match job_type {
        OffloadJobType::WebglVerify => {
            let ws = args
                .get("source_workspace")
                .or_else(|| args.get("sourceWorkspace"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if ws.is_empty() {
                return Err("OFFLOAD_WORKSPACE_REQUIRED".to_string());
            }
        }
        OffloadJobType::ColabBatch => {
            let script = args
                .get("script_content")
                .or_else(|| args.get("scriptContent"))
                .and_then(Value::as_str)
                .unwrap_or("");
            validate_colab_script(script).map_err(ToString::to_string)?;
            let tier = args
                .get("gpu_tier")
                .or_else(|| args.get("gpuTier"))
                .and_then(Value::as_str)
                .unwrap_or("T4");
            let _ = validate_colab_gpu_tier(tier).map_err(ToString::to_string)?;
        }
    }

    let slot = try_acquire_offload_slot().map_err(ToString::to_string)?;
    let started_at = now_millis();
    let run_id = generate_offload_run_id();
    let conv_id = args
        .get("conversation_id")
        .or_else(|| args.get("conversationId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let sync_mode = args.get("sync").and_then(Value::as_bool).unwrap_or(false);

    if sync_mode {
        let _hold = slot;
        let manifest = match job_type {
            OffloadJobType::WebglVerify => {
                execute_webgl_verify_job_with_id(data_dir, &run_id, started_at, args)?
            }
            OffloadJobType::ColabBatch => {
                execute_colab_batch_job_with_id(data_dir, &run_id, started_at, args)?
            }
        };
        let card = build_offload_review_card(&manifest);
        if let Some(cid) = conv_id.as_deref() {
            let card_val = serde_json::to_value(&card).unwrap_or(Value::Null);
            persist_offload_card_message(data_dir, cid, &run_id, &card.summary, &card_val);
        }
        let mut resp = json!({
            "ok": manifest.status != "failed",
            "manifest": manifest,
            "card": card,
        });
        if args
            .get("_include_artifact_bytes")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let mut b64_map = serde_json::Map::new();
            if let Ok(rdir) = offload_run_dir(data_dir, &run_id) {
                for a in &manifest.artifacts {
                    if let Ok(bytes) = std::fs::read(rdir.join(&a.filename)) {
                        if bytes.len() <= MAX_OFFLOAD_MEDIA_BYTES {
                            b64_map.insert(
                                a.filename.clone(),
                                json!(base64::engine::general_purpose::STANDARD.encode(bytes)),
                            );
                        }
                    }
                }
            }
            resp["artifact_bytes"] = Value::Object(b64_map);
        }
        return Ok(resp);
    }

    // Async non-blocking mode (default): persist initial running receipt & return immediately
    let initial = OffloadManifest {
        run_id: run_id.clone(),
        job_type,
        status: "running".to_string(),
        source_connection_id: args
            .get("source_connection_id")
            .or_else(|| args.get("sourceConnectionId"))
            .and_then(Value::as_str)
            .unwrap_or("local")
            .to_string(),
        source_workspace: args
            .get("source_workspace")
            .or_else(|| args.get("sourceWorkspace"))
            .and_then(Value::as_str)
            .map(ToString::to_string),
        target_connection_id: args
            .get("target_connection_id")
            .or_else(|| args.get("targetConnectionId"))
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string(),
        executor_node: args
            .get("target_connection_id")
            .or_else(|| args.get("targetConnectionId"))
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_string(),
        gpu_used: None,
        is_hardware_gpu: false,
        fallback_used: false,
        fps_valid: false,
        started_at,
        finished_at: started_at,
        duration_ms: 0,
        metrics: json!({}),
        artifacts: Vec::new(),
        cleaned_up: false,
        colab_receipt: None,
        error: None,
    };
    save_offload_manifest(data_dir, &initial).map_err(ToString::to_string)?;
    let initial_card = build_offload_review_card(&initial);

    let bg_dir = data_dir.to_path_buf();
    let bg_run_id = run_id.clone();
    let bg_args = args.clone();
    let bg_initial = initial.clone();
    std::thread::spawn(move || {
        let _hold = slot;
        let outcome = match job_type {
            OffloadJobType::WebglVerify => {
                execute_webgl_verify_job_with_id(&bg_dir, &bg_run_id, started_at, &bg_args)
            }
            OffloadJobType::ColabBatch => {
                execute_colab_batch_job_with_id(&bg_dir, &bg_run_id, started_at, &bg_args)
            }
        };
        let final_manifest = match outcome {
            Ok(m) => m,
            Err(err_code) => {
                let finished_at = now_millis();
                let failed = OffloadManifest {
                    run_id: bg_run_id.clone(),
                    job_type,
                    status: "failed".to_string(),
                    source_connection_id: bg_initial.source_connection_id.clone(),
                    source_workspace: bg_initial.source_workspace.clone(),
                    target_connection_id: bg_initial.target_connection_id.clone(),
                    executor_node: bg_initial.executor_node.clone(),
                    gpu_used: None,
                    is_hardware_gpu: false,
                    fallback_used: false,
                    fps_valid: false,
                    started_at,
                    finished_at,
                    duration_ms: (finished_at - started_at).max(0),
                    metrics: json!({}),
                    artifacts: Vec::new(),
                    cleaned_up: false,
                    colab_receipt: None,
                    error: Some(err_code),
                };
                let _ = save_offload_manifest(&bg_dir, &failed);
                failed
            }
        };
        let final_card = build_offload_review_card(&final_manifest);
        let card_val = serde_json::to_value(&final_card).unwrap_or(Value::Null);
        let target_conv = conv_id.as_deref().unwrap_or("default");
        persist_offload_card_message(&bg_dir, target_conv, &bg_run_id, &final_card.summary, &card_val);
        if let Ok(mut push_store) = crate::push_channels::PushStore::open(&bg_dir) {
            let _ = push_store.send_web_push_wakeups(now_millis() / 1000);
        }
    });

    Ok(json!({
        "ok": true,
        "async": true,
        "status": "running",
        "run_id": run_id,
        "manifest": initial,
        "card": initial_card,
    }))
}

pub fn rpc_offload_list(data_dir: &Path, args: &Value) -> Result<Value, &'static str> {
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
    let runs = list_offload_manifests(data_dir, limit);
    Ok(json!({ "runs": runs, "count": runs.len() }))
}

pub fn rpc_offload_get(data_dir: &Path, args: &Value) -> Result<Value, &'static str> {
    let run_id = args
        .get("run_id")
        .or_else(|| args.get("runId"))
        .and_then(Value::as_str)
        .ok_or("OFFLOAD_ID_INVALID")?;
    let manifest = load_offload_manifest(data_dir, run_id)?;
    let card = build_offload_review_card(&manifest);
    Ok(json!({ "manifest": manifest, "card": card }))
}

fn resolve_offload_media_file(
    data_dir: &Path,
    run_id: &str,
    filename: &str,
) -> Result<(PathBuf, &'static str), &'static str> {
    let manifest = load_offload_manifest(data_dir, run_id)?;
    let clean_name = validate_safe_id(filename)?;
    // Verify file is explicitly declared in this run's manifest (prevents probing arbitrary files)
    if !manifest.artifacts.iter().any(|a| a.filename == clean_name) {
        return Err("OFFLOAD_MEDIA_NOT_FOUND");
    }
    let run_dir = std::fs::canonicalize(offload_run_dir(data_dir, run_id)?)
        .map_err(|_| "OFFLOAD_MEDIA_NOT_FOUND")?;
    let target = run_dir.join(clean_name);
    let sym_meta = std::fs::symlink_metadata(&target).map_err(|_| "OFFLOAD_MEDIA_NOT_FOUND")?;
    if sym_meta.file_type().is_symlink() {
        return Err("OFFLOAD_MEDIA_NOT_FOUND");
    }
    let canon = std::fs::canonicalize(&target).map_err(|_| "OFFLOAD_MEDIA_NOT_FOUND")?;
    if !canon.starts_with(&run_dir)
        || !canon.is_file()
        || has_hidden_relative_component(&run_dir, &canon)
    {
        return Err("OFFLOAD_MEDIA_NOT_FOUND");
    }
    let meta = std::fs::metadata(&canon).map_err(|_| "OFFLOAD_MEDIA_NOT_FOUND")?;
    if meta.len() as usize > MAX_OFFLOAD_MEDIA_BYTES {
        return Err("OFFLOAD_MEDIA_TOO_LARGE");
    }
    let mime = guess_static_mime(&canon);
    Ok((canon, mime))
}

pub fn rpc_offload_media(data_dir: &Path, args: &Value) -> Result<Value, &'static str> {
    let run_id = args
        .get("run_id")
        .or_else(|| args.get("runId"))
        .and_then(Value::as_str)
        .ok_or("OFFLOAD_ID_INVALID")?;
    let filename = args
        .get("filename")
        .and_then(Value::as_str)
        .ok_or("OFFLOAD_ID_INVALID")?;
    let (target, mime) = resolve_offload_media_file(data_dir, run_id, filename)?;
    let bytes = std::fs::read(&target).map_err(|_| "OFFLOAD_MEDIA_NOT_FOUND")?;
    // Return a single base64 representation (never duplicate multi-MB payloads in dataUrl)
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(json!({
        "run_id": run_id,
        "filename": filename,
        "mime": mime,
        "size_bytes": bytes.len(),
        "base64": b64,
    }))
}

pub fn handle_offload_media_http(mut stream: TcpStream, data_dir: &Path, rest_path: &str) {
    let parts: Vec<&str> = rest_path.splitn(2, '/').collect();
    if parts.len() != 2 {
        let _ = stream.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    let (run_id, filename) = (parts[0], parts[1]);
    let Ok((target, mime)) = resolve_offload_media_file(data_dir, run_id, filename) else {
        let _ = stream.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let Ok(bytes) = std::fs::read(&target) else {
        let _ = stream.write_all(
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    };
    let disposition = if mime.starts_with("text/html") || mime == "image/svg+xml" {
        format!("Content-Disposition: attachment; filename=\"{filename}\"\r\n")
    } else {
        String::new()
    };
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n{disposition}X-Content-Type-Options: nosniff\r\nCache-Control: private, max-age=300\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bob_runtime::host_tools::WorkspaceGrantStore;

    #[test]
    fn ephemeral_preview_server_enforces_nonce_head_and_blocks_dotfiles() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let site = tmp.path().join("site");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(site.join(".git")).unwrap();
        std::fs::write(site.join("index.html"), "<h1>Urban Commons</h1>").unwrap();
        let big_js = format!("window.PARK = \"{}\";\n", "BryantParkBenchTreeLawn".repeat(300));
        std::fs::write(site.join("park.js"), &big_js).unwrap();
        std::fs::write(site.join(".env"), "SECRET=123").unwrap();
        std::fs::write(site.join(".git/config"), "[core]").unwrap();

        let mut store = WorkspaceGrantStore::open(&data_dir).unwrap();
        store
            .authorize_workspace(site.to_str().unwrap(), "site", false, 1_798_700_000_000)
            .unwrap();

        let started = rpc_preview_start(
            &data_dir,
            &json!({
                "workspace": site.to_str().unwrap(),
                "ttl_secs": 30,
                "loopback_only": true,
            }),
        )
        .unwrap();
        assert_eq!(started["bind_ip"], "127.0.0.1");
        let server_id = started["server_id"].as_str().unwrap().to_string();
        let local_url = started["local_url"].as_str().unwrap().to_string();
        let port = started["port"].as_u64().unwrap();
        assert!(validate_internal_preview_url(&local_url).is_ok());

        let client = bob_runtime::reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let ok_resp = client.get(format!("{local_url}index.html")).send().unwrap();
        assert_eq!(ok_resp.status().as_u16(), 200);
        assert!(ok_resp.text().unwrap().contains("Urban Commons"));

        let head_resp = client.head(format!("{local_url}index.html")).send().unwrap();
        assert_eq!(head_resp.status().as_u16(), 200);

        // Verify transparent gzip compression for large compressible assets (> 4 KiB)
        let nonce_path = local_url.trim_start_matches(&format!("http://127.0.0.1:{port}"));
        let mut raw_stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        let raw_req = format!(
            "GET {nonce_path}park.js HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept-Encoding: gzip, deflate\r\nConnection: close\r\n\r\n"
        );
        raw_stream.write_all(raw_req.as_bytes()).unwrap();
        let mut raw_resp = Vec::new();
        raw_stream.read_to_end(&mut raw_resp).unwrap();
        let sep = raw_resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header separator");
        let headers = String::from_utf8_lossy(&raw_resp[..sep]);
        assert!(headers.contains("Content-Encoding: gzip"));
        assert!(headers.contains("Vary: Accept-Encoding"));
        let gz_body = &raw_resp[sep + 4..];
        assert!(gz_body.len() < big_js.len() / 2);
        let mut dec = flate2::read::GzDecoder::new(gz_body);
        let mut inflated = String::new();
        dec.read_to_string(&mut inflated).unwrap();
        assert_eq!(inflated, big_js);

        let wrong = client
            .get(format!("http://127.0.0.1:{port}/00000000000000000000000000000000/index.html"))
            .send()
            .unwrap();
        assert_eq!(wrong.status().as_u16(), 404);

        let env_resp = client.get(format!("{local_url}.env")).send().unwrap();
        assert_eq!(env_resp.status().as_u16(), 403);
        let git_resp = client.get(format!("{local_url}.git/config")).send().unwrap();
        assert_eq!(git_resp.status().as_u16(), 403);

        let stopped = rpc_preview_stop(&json!({ "server_id": server_id })).unwrap();
        assert_eq!(stopped["ok"], true);
    }

    #[test]
    fn offload_media_rpc_requires_manifest_membership_and_returns_single_b64() {
        let tmp = tempfile::tempdir().unwrap();
        let run_dir = offload_run_dir(tmp.path(), "offload-demo-1").unwrap();
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::write(run_dir.join("shot.png"), b"\x89PNG\r\n\x1a\nDEMO").unwrap();
        std::fs::write(run_dir.join("unlisted.png"), b"SECRET").unwrap();

        let manifest = OffloadManifest {
            run_id: "offload-demo-1".to_string(),
            job_type: OffloadJobType::WebglVerify,
            status: "completed".to_string(),
            source_connection_id: "local".to_string(),
            source_workspace: None,
            target_connection_id: "local".to_string(),
            executor_node: "local".to_string(),
            gpu_used: None,
            is_hardware_gpu: false,
            fallback_used: true,
            fps_valid: false,
            started_at: 1,
            finished_at: 2,
            duration_ms: 1,
            metrics: json!({}),
            artifacts: vec![OffloadArtifact {
                label: "shot".to_string(),
                kind: "image".to_string(),
                filename: "shot.png".to_string(),
                mime: "image/png".to_string(),
                size_bytes: 12,
                media_url: "/api/offload/media/offload-demo-1/shot.png".to_string(),
                run_id: "offload-demo-1".to_string(),
            }],
            cleaned_up: true,
            colab_receipt: None,
            error: None,
        };
        save_offload_manifest(tmp.path(), &manifest).unwrap();

        let res = rpc_offload_media(
            tmp.path(),
            &json!({ "run_id": "offload-demo-1", "filename": "shot.png" }),
        )
        .unwrap();
        assert_eq!(res["mime"], "image/png");
        assert!(res["base64"].as_str().unwrap().len() > 4);
        assert!(res.get("dataUrl").is_none());

        // Unlisted file in the same directory MUST be rejected
        assert_eq!(
            rpc_offload_media(
                tmp.path(),
                &json!({ "run_id": "offload-demo-1", "filename": "unlisted.png" })
            ),
            Err("OFFLOAD_MEDIA_NOT_FOUND")
        );

        assert_eq!(
            rpc_offload_media(
                tmp.path(),
                &json!({ "run_id": "../escape", "filename": "shot.png" })
            ),
            Err("OFFLOAD_ID_INVALID")
        );
    }

    #[test]
    fn cluster_compute_status_skips_disabled_nodes() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("model_hub_state.json"),
            json!({
                "remoteNodes": [
                    { "id": "disabled-node", "enabled": false, "url": "http://127.0.0.1:9" }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let res = execute_cluster_compute_status(tmp.path()).unwrap();
        assert_eq!(res["ok"], true);
        let nodes = res["nodes"].as_array().unwrap();
        assert!(!nodes.iter().any(|n| n["id"] == "disabled-node"));
    }
}
