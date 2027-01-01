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
    find_verified_blender_binary, find_verified_godot_binary, has_hidden_relative_component,
    has_symlink_or_hidden_under, inspect_project_workspace_local, list_offload_manifests,
    load_offload_manifest, match_project_route, offload_run_dir, probe_host_resources,
    resolve_connection_alias, sanitize_blender_frames, sanitize_webgl_views,
    save_offload_manifest, validate_authorized_workspace_dir, validate_colab_gpu_tier,
    validate_colab_script, validate_godot_res_path, validate_internal_preview_url,
    validate_relative_workspace_file, validate_safe_id, OffloadArtifact, OffloadJobType,
    OffloadManifest, ProjectRouteSummary, DEFAULT_PREVIEW_TTL_SECS, EMBEDDED_BLENDER_RUNNER_PY,
    EMBEDDED_GODOT_PROBE_GD, EMBEDDED_WEBGL_VERIFY_PY, MAX_BLENDER_SCRIPT_BYTES,
    MAX_OFFLOAD_BUNDLE_BYTES, MAX_OFFLOAD_BUNDLE_FILES, MAX_OFFLOAD_MEDIA_BYTES,
    MAX_PREVIEW_TTL_SECS,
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

    let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(max_output_bytes as u64).read_to_end(&mut buf);
            let _ = stdout_tx.send(String::from_utf8_lossy(&buf).to_string());
        });
    } else {
        let _ = stdout_tx.send(String::new());
    }
    let (stderr_tx, stderr_rx) = std::sync::mpsc::channel();
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.take(max_output_bytes as u64).read_to_end(&mut buf);
            let _ = stderr_tx.send(String::from_utf8_lossy(&buf).to_string());
        });
    } else {
        let _ = stderr_tx.send(String::new());
    }

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_child_tree(&mut child);
                    let _ = stdout_rx.recv_timeout(Duration::from_millis(500));
                    let _ = stderr_rx.recv_timeout(Duration::from_millis(500));
                    return Err("OFFLOAD_WORKER_TIMEOUT");
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(_) => {
                kill_child_tree(&mut child);
                let _ = stdout_rx.recv_timeout(Duration::from_millis(500));
                let _ = stderr_rx.recv_timeout(Duration::from_millis(500));
                return Err("OFFLOAD_WORKER_EXEC_FAILED");
            }
        }
    };
    let out_str = stdout_rx
        .recv_timeout(Duration::from_millis(1000))
        .unwrap_or_default();
    let err_str = stderr_rx
        .recv_timeout(Duration::from_millis(1000))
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
            "app_node_offload_blender_worker" => {
                rpc_blender_worker(args).map_err(ToString::to_string)
            }
            "app_node_offload_godot_worker" => {
                rpc_godot_worker(args).map_err(ToString::to_string)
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
    let mut blender_gpu_node: Option<String> = if !local_gpus.is_empty() && local_res.has_blender {
        Some("local".to_string())
    } else {
        None
    };
    let mut blender_any_node: Option<String> = if local_res.has_blender {
        Some("local".to_string())
    } else {
        None
    };
    let mut godot_gpu_node: Option<String> = if !local_gpus.is_empty() && local_res.has_godot {
        Some("local".to_string())
    } else {
        None
    };
    let mut godot_any_node: Option<String> = if local_res.has_godot {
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
        let has_blender = res
            .get("has_blender")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_godot = res
            .get("has_godot")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let workers_enabled = res
            .get("compute_workers_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cpu_cores = res.get("cpu_cores").and_then(Value::as_u64).unwrap_or(0);
        let os_str = res.get("os").and_then(Value::as_str).unwrap_or("");

        if online {
            if webgl_gpu_node.is_none() && !gpus.is_empty() && has_browser && has_python {
                webgl_gpu_node = Some(id.clone());
            }
            if blender_gpu_node.is_none() && !gpus.is_empty() && has_blender && workers_enabled {
                blender_gpu_node = Some(id.clone());
            }
            if blender_any_node.is_none() && has_blender && workers_enabled {
                blender_any_node = Some(id.clone());
            }
            if godot_gpu_node.is_none() && !gpus.is_empty() && has_godot && workers_enabled {
                godot_gpu_node = Some(id.clone());
            }
            if godot_any_node.is_none() && has_godot && workers_enabled {
                godot_any_node = Some(id.clone());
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
    let blender_fallback_node = if blender_gpu_node.is_some() {
        None
    } else {
        blender_any_node
    };
    let godot_fallback_node = if godot_gpu_node.is_some() {
        None
    } else {
        godot_any_node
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
            "blender_gpu_node": blender_gpu_node,
            "blender_fallback_node": blender_fallback_node,
            "godot_gpu_node": godot_gpu_node,
            "godot_fallback_node": godot_fallback_node,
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
    if rel_clean == "_bob_bundle.bin.gz" {
        if method != "GET" {
            let _ = stream.write_all(
                b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
        let Ok(gz_bytes) = pack_workspace_bundle_gz(root) else {
            let _ = stream.write_all(
                b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        };
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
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
        return match reg.get(poll_id) {
            None => Err("OFFLOAD_RUN_NOT_FOUND"),
            Some(WorkerJobState::Running { .. }) => {
                Ok(json!({ "ok": true, "status": "running", "job_id": poll_id }))
            }
            Some(WorkerJobState::Completed { result, .. }) => Ok(json!({
                "ok": true,
                "status": "completed",
                "job_id": poll_id,
                "result": result.clone(),
            })),
            Some(WorkerJobState::Failed { error, .. }) => Err(*error),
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
// 3b. Stateless Workspace Bundle Transfer (`_bob_bundle.bin.gz`) + Blender & Godot Workers
// ---------------------------------------------------------------------------

const BOB_BUNDLE_MAGIC: &[u8; 6] = b"BOBB1\0";
const MAX_OFFLOAD_JOB_ARTIFACTS_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const MAX_OFFLOAD_META_BYTES: usize = 256 * 1024;
const BUNDLE_DOWNLOAD_TIMEOUT_SECS: u64 = 90;
const GODOT_IMPORT_TIMEOUT_SECS: u64 = 60;

fn file_identity(meta: &std::fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn should_skip_bundle_dir(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    matches!(
        low.as_str(),
        ".git" | ".hg" | ".svn" | ".ssh" | ".gnupg" | ".aws" | ".azure" | ".gcloud"
            | ".kube" | ".docker" | ".godot" | ".import" | ".local" | ".cache" | ".venv"
            | "venv" | "node_modules" | "target" | "dist-release" | "dist-windows"
            | "__pycache__" | "vault" | ".vault" | "secrets" | ".secrets" | "credentials"
    ) || low.starts_with('.')
}

fn should_skip_bundle_file(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    if low.starts_with('.')
        || matches!(
            low.as_str(),
            "credentials.json" | "secrets.json" | "secrets.yaml" | "secrets.yml"
                | "auth.json" | "token.json" | "tokens.json" | "authorized_keys"
                | "known_hosts" | "netrc" | "id_rsa" | "id_ed25519"
        )
        || low.starts_with("id_")
        || low.starts_with("service-account")
        || low.contains("credential")
        || low.contains("secret")
        || low.contains("private_key")
        || low.contains("private-key")
        || low.contains("apikey")
        || low.contains("api_key")
        || low.contains("api-key")
        || low.contains(".env.")
        || low.ends_with(".env")
        || low.ends_with("-wal")
        || low.ends_with("-shm")
        || low.ends_with("-journal")
        || (low.contains("-sa-") && low.ends_with(".json"))
    {
        return true;
    }
    let ext = low.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    matches!(
        ext,
        "env" | "pem" | "key" | "p8" | "p12" | "pfx" | "pkcs12" | "crt" | "cer" | "der"
            | "jks" | "jceks" | "bks" | "keystore" | "kdb" | "kdbx" | "tfvars" | "tfstate"
            | "ovpn" | "ppk" | "age" | "gpg" | "asc"
            | "sqlite" | "sqlite3" | "db" | "ldb" | "wal" | "shm" | "journal"
            | "apk" | "exe" | "msi" | "dmg" | "iso" | "mp4" | "mov" | "avi" | "mkv"
            | "zip" | "tar" | "gz" | "tgz" | "7z" | "rar"
    )
}

fn collect_bundle_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf, u64)>,
    total_bytes: &mut u64,
) -> Result<(), &'static str> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for entry in items {
        let p = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if meta.is_dir() {
            if should_skip_bundle_dir(&name) {
                continue;
            }
            collect_bundle_files(root, &p, out, total_bytes)?;
        } else if meta.is_file() {
            if should_skip_bundle_file(&name) {
                continue;
            }
            let sz = meta.len();
            if sz > MAX_PREVIEW_FILE_BYTES {
                continue;
            }
            if out.len() >= MAX_OFFLOAD_BUNDLE_FILES {
                return Err("OFFLOAD_BUNDLE_TOO_LARGE");
            }
            if total_bytes.saturating_add(sz) > MAX_OFFLOAD_BUNDLE_BYTES {
                return Err("OFFLOAD_BUNDLE_TOO_LARGE");
            }
            let Ok(rel) = p.strip_prefix(root) else {
                continue;
            };
            let rel_posix = rel.to_string_lossy().replace('\\', "/");
            if rel_posix.is_empty() || rel_posix.contains("..") {
                continue;
            }
            *total_bytes += sz;
            out.push((rel_posix, p, sz));
        }
    }
    Ok(())
}

pub(crate) fn pack_workspace_bundle_gz(root: &Path) -> Result<Vec<u8>, &'static str> {
    let canon_root = std::fs::canonicalize(root).map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    collect_bundle_files(&canon_root, &canon_root, &mut files, &mut total_bytes)?;

    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(BOB_BUNDLE_MAGIC)
        .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    let mut written_total = 0u64;
    for (rel_path, abs_path, _) in files {
        let Ok(lstat) = std::fs::symlink_metadata(&abs_path) else {
            continue;
        };
        if is_symlink_or_reparse(&lstat) || !lstat.is_file() {
            continue;
        }
        let Ok(canon_file) = std::fs::canonicalize(&abs_path) else {
            continue;
        };
        if !canon_file.starts_with(&canon_root) {
            continue;
        }
        let Ok(fh) = std::fs::File::open(&canon_file) else {
            continue;
        };
        let Ok(open_meta) = fh.metadata() else {
            continue;
        };
        if is_symlink_or_reparse(&open_meta) || !open_meta.is_file() {
            continue;
        }
        if let (Some(a), Some(b)) = (file_identity(&lstat), file_identity(&open_meta)) {
            if a != b {
                continue;
            }
        }
        if std::fs::canonicalize(&abs_path).ok().as_ref() != Some(&canon_file) {
            continue;
        }
        let mut bytes = Vec::new();
        if fh
            .take(MAX_PREVIEW_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            continue;
        }
        if bytes.len() as u64 > MAX_PREVIEW_FILE_BYTES {
            continue;
        }
        if written_total.saturating_add(bytes.len() as u64) > MAX_OFFLOAD_BUNDLE_BYTES {
            return Err("OFFLOAD_BUNDLE_TOO_LARGE");
        }
        written_total += bytes.len() as u64;
        let path_bytes = rel_path.as_bytes();
        enc.write_all(&(path_bytes.len() as u32).to_le_bytes())
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        enc.write_all(path_bytes)
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        enc.write_all(&(bytes.len() as u64).to_le_bytes())
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        enc.write_all(&bytes)
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    }
    enc.write_all(&0u32.to_le_bytes())
        .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    enc.finish().map_err(|_| "OFFLOAD_BUNDLE_FAILED")
}

pub(crate) fn extract_bob_bundle_gz(
    gz_bytes: &[u8],
    dest_dir: &Path,
) -> Result<(usize, u64), &'static str> {
    std::fs::create_dir_all(dest_dir).map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    let mut dec = flate2::read::GzDecoder::new(gz_bytes);
    let mut magic = [0u8; 6];
    dec.read_exact(&mut magic)
        .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    if &magic != BOB_BUNDLE_MAGIC {
        return Err("OFFLOAD_BUNDLE_FAILED");
    }
    let mut count = 0usize;
    let mut total = 0u64;
    loop {
        let mut plen_buf = [0u8; 4];
        dec.read_exact(&mut plen_buf)
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        let plen = u32::from_le_bytes(plen_buf) as usize;
        if plen == 0 {
            break;
        }
        if plen > 512 || count >= MAX_OFFLOAD_BUNDLE_FILES {
            return Err("OFFLOAD_BUNDLE_TOO_LARGE");
        }
        let mut pbuf = vec![0u8; plen];
        dec.read_exact(&mut pbuf)
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        let rel_str = String::from_utf8(pbuf).map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        let clean_rel = validate_relative_workspace_file(&rel_str)
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;

        let mut dlen_buf = [0u8; 8];
        dec.read_exact(&mut dlen_buf)
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        let dlen = u64::from_le_bytes(dlen_buf);
        if dlen > MAX_PREVIEW_FILE_BYTES
            || total.saturating_add(dlen) > MAX_OFFLOAD_BUNDLE_BYTES
        {
            return Err("OFFLOAD_BUNDLE_TOO_LARGE");
        }

        let target = dest_dir.join(&clean_rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        }
        let mut out_file =
            std::fs::File::create(&target).map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        let copied = std::io::copy(&mut dec.by_ref().take(dlen), &mut out_file)
            .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
        if copied != dlen {
            return Err("OFFLOAD_BUNDLE_FAILED");
        }
        count += 1;
        total += dlen;
    }
    Ok((count, total))
}

fn download_and_extract_bob_bundle(
    preview_url: &str,
    dest_dir: &Path,
) -> Result<(usize, u64), &'static str> {
    let valid_url = validate_internal_preview_url(preview_url)?;
    let bundle_url = format!("{valid_url}_bob_bundle.bin.gz");
    let client = bob_runtime::reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(bob_runtime::reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(BUNDLE_DOWNLOAD_TIMEOUT_SECS))
        .build()
        .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    let resp = client
        .get(&bundle_url)
        .send()
        .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    if !resp.status().is_success() {
        return Err(if resp.status().as_u16() == 413 {
            "OFFLOAD_BUNDLE_TOO_LARGE"
        } else {
            "OFFLOAD_BUNDLE_FAILED"
        });
    }
    let mut gz_bytes = Vec::new();
    resp.take(MAX_OFFLOAD_BUNDLE_BYTES + 1)
        .read_to_end(&mut gz_bytes)
        .map_err(|_| "OFFLOAD_BUNDLE_FAILED")?;
    if gz_bytes.len() as u64 > MAX_OFFLOAD_BUNDLE_BYTES {
        return Err("OFFLOAD_BUNDLE_TOO_LARGE");
    }
    extract_bob_bundle_gz(&gz_bytes, dest_dir)
}

fn read_contained_regular_file_bounded(
    dir_canon: &Path,
    dir_ident: Option<(u64, u64)>,
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, &'static str> {
    let dir_lstat = std::fs::symlink_metadata(dir_canon).map_err(|_| "DIR_META_FAILED")?;
    if is_symlink_or_reparse(&dir_lstat) || !dir_lstat.is_dir() {
        return Err("DIR_REPLACED");
    }
    if let (Some(expected), Some(actual)) = (dir_ident, file_identity(&dir_lstat)) {
        if expected != actual {
            return Err("DIR_REPLACED");
        }
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| "READ_META_FAILED")?;
    if is_symlink_or_reparse(&meta) {
        return Err("SYMLINK_REJECTED");
    }
    if !meta.is_file() {
        return Err("NOT_REGULAR_FILE");
    }
    if meta.len() > max_bytes as u64 {
        return Err("FILE_TOO_LARGE");
    }
    let canon = std::fs::canonicalize(path).map_err(|_| "CANONICALIZE_FAILED")?;
    if canon.parent() != Some(dir_canon) {
        return Err("PATH_OUTSIDE_DIR");
    }
    let fh = std::fs::File::open(&canon).map_err(|_| "OPEN_FAILED")?;
    let open_meta = fh.metadata().map_err(|_| "READ_META_FAILED")?;
    if is_symlink_or_reparse(&open_meta) || !open_meta.is_file() {
        return Err("NOT_REGULAR_FILE");
    }
    if let (Some(a), Some(b)) = (file_identity(&meta), file_identity(&open_meta)) {
        if a != b {
            return Err("FILE_REPLACED");
        }
    }
    if std::fs::canonicalize(path).ok().as_ref() != Some(&canon) {
        return Err("FILE_REPLACED");
    }
    let mut buf = Vec::new();
    fh.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| "READ_FAILED")?;
    if buf.len() > max_bytes {
        return Err("FILE_TOO_LARGE");
    }
    Ok(buf)
}

fn collect_worker_output_artifacts(
    out_dir_canon: &Path,
    out_dir_ident: Option<(u64, u64)>,
) -> (Vec<Value>, Vec<Value>) {
    let mut artifacts = Vec::new();
    let mut omitted = Vec::new();
    let Ok(dir_lstat) = std::fs::symlink_metadata(out_dir_canon) else {
        return (artifacts, omitted);
    };
    if is_symlink_or_reparse(&dir_lstat) || !dir_lstat.is_dir() {
        omitted.push(json!({ "filename": ".", "reason": "OUT_DIR_REPLACED" }));
        return (artifacts, omitted);
    }
    if let (Some(expected), Some(actual)) = (out_dir_ident, file_identity(&dir_lstat)) {
        if expected != actual {
            omitted.push(json!({ "filename": ".", "reason": "OUT_DIR_REPLACED" }));
            return (artifacts, omitted);
        }
    }
    let Ok(entries) = std::fs::read_dir(out_dir_canon) else {
        return (artifacts, omitted);
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    let mut total_bytes = 0usize;
    for p in paths {
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with("_bob_") {
            continue;
        }
        if artifacts.len() >= 16 {
            omitted.push(json!({ "filename": fname, "reason": "ARTIFACT_COUNT_LIMIT" }));
            continue;
        }
        if validate_safe_id(fname).is_err() {
            omitted.push(json!({ "filename": fname, "reason": "INVALID_FILENAME" }));
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let (kind, mime) = match ext.as_str() {
            "png" => ("image", "image/png"),
            "jpg" | "jpeg" => ("image", "image/jpeg"),
            "webp" => ("image", "image/webp"),
            "mp4" => ("video", "video/mp4"),
            "webm" => ("video", "video/webm"),
            "glb" => ("file", "model/gltf-binary"),
            "gltf" => ("file", "model/gltf+json"),
            "json" => ("file", "application/json"),
            _ => {
                omitted.push(json!({ "filename": fname, "reason": "UNSUPPORTED_EXTENSION" }));
                continue;
            }
        };
        match read_contained_regular_file_bounded(
            out_dir_canon,
            out_dir_ident,
            &p,
            MAX_OFFLOAD_MEDIA_BYTES,
        ) {
            Ok(bytes) if bytes.is_empty() => {
                omitted.push(json!({ "filename": fname, "reason": "EMPTY_FILE" }));
            }
            Ok(bytes) => {
                if total_bytes.saturating_add(bytes.len()) > MAX_OFFLOAD_JOB_ARTIFACTS_TOTAL_BYTES {
                    omitted.push(json!({
                        "filename": fname,
                        "size_bytes": bytes.len(),
                        "reason": "JOB_ARTIFACT_BUDGET_EXCEEDED"
                    }));
                    continue;
                }
                total_bytes += bytes.len();
                artifacts.push(json!({
                    "label": fname,
                    "filename": fname,
                    "kind": kind,
                    "mime": mime,
                    "size_bytes": bytes.len(),
                    "base64": base64::engine::general_purpose::STANDARD.encode(bytes),
                }));
            }
            Err(reason) => {
                omitted.push(json!({ "filename": fname, "reason": reason }));
            }
        }
    }
    (artifacts, omitted)
}

fn apply_sanitized_worker_env(
    cmd: &mut Command,
    work_root: &Path,
    extra_display: Option<&str>,
) {
    let tmp_dir = work_root.join("tmp");
    let home_dir = work_root.join("home");
    let blender_cfg = work_root.join("blender_cfg");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let _ = std::fs::create_dir_all(&home_dir);
    let _ = std::fs::create_dir_all(&blender_cfg);

    cmd.env_clear();
    #[cfg(windows)]
    let allowlist: &[&str] = &[
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "PATH",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "COMMONPROGRAMFILES",
        "LOCALAPPDATA",
        "APPDATA",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "CUDA_PATH",
        "CUDA_VISIBLE_DEVICES",
        "OPTIX_CACHE_PATH",
        "VK_ICD_FILENAMES",
        "MESA_VK_DEVICE_SELECT",
    ];
    #[cfg(not(windows))]
    let allowlist: &[&str] = &[
        "PATH",
        "LANG",
        "LC_ALL",
        "TZ",
        "LD_LIBRARY_PATH",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "CUDA_VISIBLE_DEVICES",
        "VK_ICD_FILENAMES",
        "DRI_PRIME",
        "MESA_GL_VERSION_OVERRIDE",
        "LIBGL_ALWAYS_SOFTWARE",
    ];

    for key in allowlist {
        if let Ok(val) = std::env::var(key) {
            if !val.is_empty() {
                cmd.env(key, val);
            }
        }
    }
    cmd.env("TEMP", &tmp_dir);
    cmd.env("TMP", &tmp_dir);
    cmd.env("TMPDIR", &tmp_dir);
    cmd.env("BLENDER_USER_CONFIG", &blender_cfg);
    cmd.env("BLENDER_USER_SCRIPTS", &blender_cfg);
    cmd.env("BLENDER_USER_DATAFILES", &blender_cfg);
    #[cfg(not(windows))]
    {
        cmd.env("HOME", &home_dir);
        cmd.env("XDG_CONFIG_HOME", home_dir.join(".config"));
        cmd.env("XDG_CACHE_HOME", home_dir.join(".cache"));
        cmd.env("XDG_DATA_HOME", home_dir.join(".local/share"));
        if let Some(disp) = extra_display {
            cmd.env("DISPLAY", disp);
            if let Ok(xauth) = std::env::var("XAUTHORITY") {
                if !xauth.is_empty() {
                    cmd.env("XAUTHORITY", xauth);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = extra_display;
    }
}

fn tail_lines(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.len() <= max_chars {
        return trimmed.to_string();
    }
    let mut start = trimmed.len().saturating_sub(max_chars);
    while start < trimmed.len() && !trimmed.is_char_boundary(start) {
        start += 1;
    }
    trimmed[start..].to_string()
}

fn sanitize_blender_export_name(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    let base = if trimmed.is_empty() { "scene.glb" } else { trimmed };
    let candidate = if base.to_ascii_lowercase().ends_with(".glb") {
        base.to_string()
    } else {
        format!("{base}.glb")
    };
    if candidate.contains('/') || candidate.contains('\\') || candidate.contains("..") {
        return Err("OFFLOAD_EXPORT_NAME_INVALID");
    }
    let clean = validate_safe_id(&candidate).map_err(|_| "OFFLOAD_EXPORT_NAME_INVALID")?;
    if !clean.to_ascii_lowercase().ends_with(".glb") {
        return Err("OFFLOAD_EXPORT_NAME_INVALID");
    }
    Ok(clean.to_string())
}

fn run_blender_worker_sync(args: &Value) -> Result<Value, &'static str> {
    let (blender_bin, _blender_ver) =
        find_verified_blender_binary().ok_or("OFFLOAD_BLENDER_NOT_FOUND")?;
    let engine_timeout_secs = args
        .get("timeout_secs")
        .or_else(|| args.get("timeoutSecs"))
        .and_then(Value::as_u64)
        .unwrap_or(240)
        .clamp(30, 300);
    let total_deadline =
        Instant::now() + Duration::from_secs(BUNDLE_DOWNLOAD_TIMEOUT_SECS + engine_timeout_secs + 30);

    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("render")
        .to_ascii_lowercase();
    if !matches!(mode.as_str(), "render" | "script" | "export_glb") {
        return Err("OFFLOAD_JOB_TYPE_UNSUPPORTED");
    }

    let raw_export_name = args
        .get("export_name")
        .or_else(|| args.get("exportName"))
        .and_then(Value::as_str)
        .unwrap_or("scene.glb");
    let export_name = sanitize_blender_export_name(raw_export_name)?;

    let work_root = std::env::temp_dir().join(format!("bob-blender-{}", random_hex(6)));
    let ws_dir = work_root.join("ws");
    let out_dir = work_root.join("out");
    std::fs::create_dir_all(&ws_dir).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    std::fs::create_dir_all(&out_dir).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let guard = TempDirGuard(work_root.clone());
    let work_canon = std::fs::canonicalize(&work_root).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let work_ident = std::fs::symlink_metadata(&work_canon).ok().and_then(|m| file_identity(&m));
    let out_dir_canon = std::fs::canonicalize(&out_dir).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let out_dir_ident = std::fs::symlink_metadata(&out_dir_canon).ok().and_then(|m| file_identity(&m));

    let mut bundle_files = 0usize;
    let mut bundle_bytes = 0u64;
    if let Some(preview_url) = args
        .get("preview_url")
        .or_else(|| args.get("previewUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (c, b) = download_and_extract_bob_bundle(preview_url, &ws_dir)?;
        bundle_files = c;
        bundle_bytes = b;
    }

    let blend_abs: Option<PathBuf> = if let Some(rel_blend) = args
        .get("blend_file")
        .or_else(|| args.get("blendFile"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let clean = validate_relative_workspace_file(rel_blend)?;
        let p = ws_dir.join(&clean);
        if !p.is_file() {
            return Err("OFFLOAD_WORKER_EXEC_FAILED");
        }
        Some(p)
    } else {
        None
    };

    let script_abs: Option<PathBuf> = if let Some(inline_script) = args
        .get("script_content")
        .or_else(|| args.get("scriptContent"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        if inline_script.len() > MAX_BLENDER_SCRIPT_BYTES {
            return Err("OFFLOAD_SCRIPT_TOO_LARGE");
        }
        let sp = work_root.join("user_blender_script.py");
        std::fs::write(&sp, inline_script).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
        Some(sp)
    } else if let Some(rel_script) = args
        .get("script_path")
        .or_else(|| args.get("scriptPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let clean = validate_relative_workspace_file(rel_script)?;
        let p = ws_dir.join(&clean);
        if !p.is_file() {
            return Err("OFFLOAD_WORKER_EXEC_FAILED");
        }
        Some(p)
    } else {
        None
    };

    if mode == "script" && script_abs.is_none() {
        return Err("OFFLOAD_SCRIPT_REQUIRED");
    }

    let runner_py = work_root.join("_bob_blender_runner.py");
    let cfg_path = work_root.join("_bob_blender_cfg.json");
    let meta_path = work_root.join("_bob_blender_meta.json");
    std::fs::write(&runner_py, EMBEDDED_BLENDER_RUNNER_PY)
        .map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;

    let frames = sanitize_blender_frames(args);
    let samples = args
        .get("samples")
        .and_then(Value::as_u64)
        .map(|v| v.clamp(1, 512));
    let width = args
        .get("width")
        .and_then(Value::as_u64)
        .map(|v| v.clamp(64, 4096));
    let height = args
        .get("height")
        .and_then(Value::as_u64)
        .map(|v| v.clamp(64, 4096));
    let engine = args
        .get("engine")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let camera = args
        .get("camera")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let script_args: Vec<String> = args
        .get("script_args")
        .or_else(|| args.get("scriptArgs"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(16)
                .filter_map(Value::as_str)
                .map(|s| s.chars().take(160).collect())
                .collect()
        })
        .unwrap_or_default();

    let cfg_val = json!({
        "mode": mode,
        "out_dir": out_dir.to_string_lossy().to_string(),
        "meta_path": meta_path.to_string_lossy().to_string(),
        "workspace_dir": ws_dir.to_string_lossy().to_string(),
        "script_file": script_abs.as_ref().map(|p| p.to_string_lossy().to_string()),
        "script_args": script_args,
        "frames": frames,
        "samples": samples,
        "width": width,
        "height": height,
        "engine": engine,
        "camera": camera,
        "export_name": export_name,
    });
    std::fs::write(&cfg_path, cfg_val.to_string()).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;

    let remaining_secs = total_deadline
        .saturating_duration_since(Instant::now())
        .as_secs()
        .saturating_sub(15)
        .min(engine_timeout_secs);
    if remaining_secs < 10 {
        return Err("OFFLOAD_WORKER_TIMEOUT");
    }

    let mut cmd = Command::new(&blender_bin);
    apply_sanitized_worker_env(&mut cmd, &work_root, None);
    cmd.arg("--background");
    if let Some(ref bf) = blend_abs {
        cmd.arg(bf);
    } else {
        cmd.arg("--factory-startup");
    }
    cmd.arg("--python-exit-code").arg("1");
    cmd.arg("--python").arg(&runner_py);
    cmd.current_dir(&ws_dir);
    cmd.env("BOB_BLENDER_CFG", &cfg_path);

    let (cmd_ok, stdout, stderr) =
        run_command_with_timeout(&mut cmd, Duration::from_secs(remaining_secs), 512 * 1024)?;

    let meta: Value = read_contained_regular_file_bounded(
        &work_canon,
        work_ident,
        &meta_path,
        MAX_OFFLOAD_META_BYTES,
    )
    .ok()
    .and_then(|b| serde_json::from_slice(&b).ok())
    .unwrap_or_else(|| json!({}));
    let (artifacts, omitted_artifacts) =
        collect_worker_output_artifacts(&out_dir_canon, out_dir_ident);
    let cleaned_up = guard.cleanup_and_verify();

    let deliverable_ok = match mode.as_str() {
        "export_glb" => artifacts.iter().any(|a| {
            a["filename"]
                .as_str()
                .is_some_and(|f| f.eq_ignore_ascii_case(&export_name))
        }),
        "render" => artifacts.iter().any(|a| a["kind"].as_str() == Some("image")),
        _ => true,
    };
    let ok = cmd_ok && deliverable_ok;
    let error_code = if !cmd_ok {
        Some("OFFLOAD_WORKER_EXEC_FAILED")
    } else if !deliverable_ok {
        Some("OFFLOAD_DELIVERABLE_MISSING")
    } else {
        None
    };

    let is_hw = meta["is_hardware_gpu"].as_bool().unwrap_or(false);
    let gpu_device = meta["gpu_device"]
        .as_str()
        .or_else(|| meta["gpu_available_device"].as_str())
        .map(ToString::to_string)
        .or_else(|| probe_local_gpus().first().map(|g| g.name.clone()));

    Ok(json!({
        "ok": ok,
        "error_code": error_code,
        "blender_bin": blender_bin,
        "gpu_used": gpu_device,
        "is_hardware_gpu": is_hw,
        "cleaned_up": cleaned_up,
        "bundle_files": bundle_files,
        "bundle_bytes": bundle_bytes,
        "metrics": {
            "mode": mode,
            "blender_version": meta["blender_version"],
            "engine": meta["engine"],
            "cycles_device": meta["cycles_device"],
            "compute_backend": meta["compute_backend"],
            "gpu_device": meta["gpu_device"],
            "gpu_available_device": meta["gpu_available_device"],
            "hardware_verification_status": meta["hardware_verification_status"],
            "frames_rendered": meta["frames_rendered"],
            "render_ms": meta["render_ms"],
            "deliverable_ok": deliverable_ok,
            "omitted_artifacts": omitted_artifacts,
            "gpu_init_errors": meta["gpu_init_errors"],
            "errors": meta["errors"],
            "stdout_tail": tail_lines(&stdout, 2000),
            "stderr_tail": tail_lines(&stderr, 2000),
        },
        "artifacts": artifacts,
    }))
}

pub fn rpc_blender_worker(args: &Value) -> Result<Value, &'static str> {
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
        return match reg.get(poll_id) {
            None => Err("OFFLOAD_RUN_NOT_FOUND"),
            Some(WorkerJobState::Running { .. }) => {
                Ok(json!({ "ok": true, "status": "running", "job_id": poll_id }))
            }
            Some(WorkerJobState::Completed { result, .. }) => Ok(json!({
                "ok": true,
                "status": "completed",
                "job_id": poll_id,
                "result": result.clone(),
            })),
            Some(WorkerJobState::Failed { error, .. }) => Err(*error),
        };
    }

    if args.get("async").and_then(Value::as_bool).unwrap_or(false) {
        let _ = find_verified_blender_binary().ok_or("OFFLOAD_BLENDER_NOT_FOUND")?;
        if let Some(url) = args
            .get("preview_url")
            .or_else(|| args.get("previewUrl"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let _ = validate_internal_preview_url(url)?;
        }
        let job_id = format!("bjob-{}", random_hex(8));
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
            let outcome = run_blender_worker_sync(&bg_args);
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

    run_blender_worker_sync(args)
}

fn is_software_adapter_name(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    low.is_empty()
        || low.contains("llvmpipe")
        || low.contains("swiftshader")
        || low.contains("software")
        || low.contains("headless")
        || low.contains("dummy")
        || low.contains("basic render driver")
}

fn run_godot_worker_sync(args: &Value) -> Result<Value, &'static str> {
    let (godot_bin, _godot_ver) =
        find_verified_godot_binary().ok_or("OFFLOAD_GODOT_NOT_FOUND")?;
    let engine_timeout_secs = args
        .get("timeout_secs")
        .or_else(|| args.get("timeoutSecs"))
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(20, 240);
    let total_deadline = Instant::now()
        + Duration::from_secs(
            BUNDLE_DOWNLOAD_TIMEOUT_SECS + GODOT_IMPORT_TIMEOUT_SECS + engine_timeout_secs + 30,
        );

    let raw_url = args
        .get("preview_url")
        .or_else(|| args.get("previewUrl"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let work_root = std::env::temp_dir().join(format!("bob-godot-{}", random_hex(6)));
    let ws_dir = work_root.join("ws");
    let out_dir = work_root.join("out");
    std::fs::create_dir_all(&ws_dir).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    std::fs::create_dir_all(&out_dir).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let guard = TempDirGuard(work_root.clone());
    let _work_canon = std::fs::canonicalize(&work_root).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let out_dir_canon = std::fs::canonicalize(&out_dir).map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
    let out_dir_ident = std::fs::symlink_metadata(&out_dir_canon).ok().and_then(|m| file_identity(&m));

    let (bundle_files, bundle_bytes) = download_and_extract_bob_bundle(raw_url, &ws_dir)?;

    // Resolve Godot project directory (root, explicit `project_subdir`, or auto-detect `godot/`)
    let project_dir = if let Some(sub) = args
        .get("project_subdir")
        .or_else(|| args.get("projectSubdir"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let clean = validate_relative_workspace_file(sub)?;
        ws_dir.join(clean)
    } else if ws_dir.join("project.godot").is_file() {
        ws_dir.clone()
    } else if ws_dir.join("godot/project.godot").is_file() {
        ws_dir.join("godot")
    } else {
        ws_dir.clone()
    };
    if !project_dir.join("project.godot").is_file() {
        return Err("OFFLOAD_GODOT_PROJECT_NOT_FOUND");
    }

    let custom_script = args
        .get("script")
        .or_else(|| args.get("script_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_godot_res_path)
        .transpose()?;

    let target_scene = args
        .get("scene")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_godot_res_path)
        .transpose()?
        .unwrap_or_default();

    let width = args.get("width").and_then(Value::as_u64).unwrap_or(1280).clamp(320, 3840);
    let height = args.get("height").and_then(Value::as_u64).unwrap_or(720).clamp(240, 2160);
    let warmup_frames = args
        .get("warmup_frames")
        .or_else(|| args.get("warmupFrames"))
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(2, 120);
    let sample_frames = args
        .get("sample_frames")
        .or_else(|| args.get("sampleFrames"))
        .and_then(Value::as_u64)
        .unwrap_or(60)
        .clamp(5, 240);
    let capture_count = args
        .get("capture_count")
        .or_else(|| args.get("captureCount"))
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(0, 8);
    let requested_headless = args.get("headless").and_then(Value::as_bool).unwrap_or(false);
    let allow_fallback = args
        .get("allow_fallback")
        .or_else(|| args.get("allowFallback"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let skip_import = args
        .get("skip_import")
        .or_else(|| args.get("skipImport"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // Stage 1 (P1-5): Bounded headless resource import so freshly bundled projects without
    // `.godot/` build `.godot/imported/` before scene execution & screenshots.
    let mut import_ok = true;
    let mut import_ms: u64 = 0;
    let mut import_stderr_tail = String::new();
    if !skip_import {
        let imp_start = Instant::now();
        let imp_budget = total_deadline
            .saturating_duration_since(Instant::now())
            .as_secs()
            .saturating_sub(30)
            .min(GODOT_IMPORT_TIMEOUT_SECS);
        if imp_budget < 10 {
            return Err("OFFLOAD_WORKER_TIMEOUT");
        }
        let mut imp_cmd = Command::new(&godot_bin);
        apply_sanitized_worker_env(&mut imp_cmd, &work_root, None);
        imp_cmd
            .arg("--headless")
            .arg("--path")
            .arg(&project_dir)
            .arg("--import")
            .arg("--quit")
            .current_dir(&project_dir);
        let (ok_imp, _imp_out, imp_err) =
            run_command_with_timeout(&mut imp_cmd, Duration::from_secs(imp_budget), 128 * 1024)?;
        import_ms = imp_start.elapsed().as_millis() as u64;
        import_ok = ok_imp;
        import_stderr_tail = tail_lines(&imp_err, 1200);
        if !import_ok {
            let cleaned_up = guard.cleanup_and_verify();
            return Ok(json!({
                "ok": false,
                "error_code": "OFFLOAD_GODOT_IMPORT_FAILED",
                "godot_bin": godot_bin,
                "gpu_used": Value::Null,
                "is_hardware_gpu": false,
                "fps_valid": false,
                "headless": true,
                "cleaned_up": cleaned_up,
                "bundle_files": bundle_files,
                "bundle_bytes": bundle_bytes,
                "metrics": {
                    "import_ok": false,
                    "import_ms": import_ms,
                    "import_stderr_tail": import_stderr_tail,
                    "visual_verified": false,
                    "error_count": 1,
                    "errors": ["Godot --import stage failed"],
                },
                "artifacts": [],
            }));
        }
    }

    let is_custom_script = custom_script.is_some();
    let script_to_run = if let Some(cs) = custom_script {
        cs
    } else {
        let probe_path = project_dir.join("_bob_godot_probe.gd");
        std::fs::write(&probe_path, EMBEDDED_GODOT_PROBE_GD)
            .map_err(|_| "OFFLOAD_WORKER_EXEC_FAILED")?;
        "res://_bob_godot_probe.gd".to_string()
    };

    // Determine display strategy cleanly on Linux vs Windows
    #[allow(unused_mut)]
    let mut use_headless = requested_headless;
    #[allow(unused_mut)]
    let mut headless_fallback = false;
    #[allow(unused_mut)]
    let mut use_xvfb = false;
    #[allow(unused_mut)]
    let mut linux_display_override: Option<String> = None;
    #[cfg(not(windows))]
    {
        if !use_headless {
            let has_disp = std::env::var("DISPLAY")
                .ok()
                .is_some_and(|v| !v.trim().is_empty())
                || std::env::var("WAYLAND_DISPLAY")
                    .ok()
                    .is_some_and(|v| !v.trim().is_empty());
            if !has_disp {
                if Path::new("/tmp/.X11-unix/X0").exists() {
                    linux_display_override = Some(":0".to_string());
                } else if Command::new("which")
                    .arg("xvfb-run")
                    .output()
                    .is_ok_and(|o| o.status.success())
                {
                    use_xvfb = true;
                } else {
                    use_headless = true;
                    headless_fallback = true;
                }
            }
        }
    }

    if headless_fallback && (!allow_fallback || capture_count > 0) {
        let cleaned_up = guard.cleanup_and_verify();
        return Ok(json!({
            "ok": false,
            "error_code": "OFFLOAD_GODOT_CAPTURE_FAILED",
            "godot_bin": godot_bin,
            "gpu_used": Value::Null,
            "is_hardware_gpu": false,
            "fps_valid": false,
            "headless": true,
            "cleaned_up": cleaned_up,
            "bundle_files": bundle_files,
            "bundle_bytes": bundle_bytes,
            "metrics": {
                "import_ok": import_ok,
                "import_ms": import_ms,
                "headless_fallback": true,
                "visual_verified": false,
                "captures_requested": capture_count,
                "captures_saved": 0,
                "error_count": 1,
                "errors": ["No display or xvfb-run available on worker for requested viewport captures"],
            },
            "artifacts": [],
        }));
    }

    let remaining_secs = total_deadline
        .saturating_duration_since(Instant::now())
        .as_secs()
        .saturating_sub(15)
        .min(engine_timeout_secs);
    if remaining_secs < 10 {
        return Err("OFFLOAD_WORKER_TIMEOUT");
    }

    let mut cmd = if use_xvfb {
        let mut c = Command::new("xvfb-run");
        c.args(["-a", "-s", &format!("-screen 0 {width}x{height}x24"), &godot_bin]);
        c
    } else {
        Command::new(&godot_bin)
    };
    apply_sanitized_worker_env(&mut cmd, &work_root, linux_display_override.as_deref());
    cmd.arg("--path").arg(&project_dir);
    if use_headless {
        cmd.arg("--headless");
    } else {
        cmd.arg("--windowed")
            .arg("--resolution")
            .arg(format!("{width}x{height}"));
    }
    cmd.arg("--script").arg(&script_to_run);
    cmd.current_dir(&project_dir);
    cmd.env("BOB_OUT_DIR", &out_dir);
    cmd.env("BOB_GODOT_SCENE", &target_scene);
    cmd.env("BOB_GODOT_WARMUP_FRAMES", warmup_frames.to_string());
    cmd.env("BOB_GODOT_SAMPLE_FRAMES", sample_frames.to_string());
    cmd.env("BOB_GODOT_CAPTURE_COUNT", capture_count.to_string());

    let (cmd_ok, stdout, stderr) =
        run_command_with_timeout(&mut cmd, Duration::from_secs(remaining_secs), 512 * 1024)?;

    let metrics_file: Value = read_contained_regular_file_bounded(
        &out_dir_canon,
        out_dir_ident,
        &out_dir_canon.join("_bob_godot_metrics.json"),
        MAX_OFFLOAD_META_BYTES,
    )
    .ok()
    .and_then(|b| serde_json::from_slice(&b).ok())
    .unwrap_or_else(|| json!({}));
    let (artifacts, omitted_artifacts) =
        collect_worker_output_artifacts(&out_dir_canon, out_dir_ident);
    let cleaned_up = guard.cleanup_and_verify();

    let video_adapter = metrics_file["video_adapter"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let is_hw = !use_headless && !is_software_adapter_name(&video_adapter);
    let fps_valid = is_hw && metrics_file["frames_sampled"].as_u64().unwrap_or(0) >= 5;
    let image_artifacts = artifacts
        .iter()
        .filter(|a| a["kind"].as_str() == Some("image"))
        .count() as u64;
    let captures_saved = metrics_file["captures_saved"]
        .as_u64()
        .unwrap_or(image_artifacts);
    let visual_verified = if requested_headless || use_headless {
        false
    } else if is_custom_script {
        cmd_ok && (capture_count == 0 || image_artifacts >= capture_count)
    } else {
        metrics_file["visual_verified"].as_bool().unwrap_or(false)
            && image_artifacts >= capture_count
    };

    let capture_ok = requested_headless || capture_count == 0 || visual_verified;
    let ok = cmd_ok && capture_ok;
    let error_code = if !cmd_ok {
        Some("OFFLOAD_WORKER_EXEC_FAILED")
    } else if !capture_ok {
        Some("OFFLOAD_GODOT_CAPTURE_FAILED")
    } else {
        None
    };

    let gpu_used = if !video_adapter.is_empty() {
        Some(video_adapter.clone())
    } else {
        probe_local_gpus().first().map(|g| g.name.clone())
    };
    let stderr_err_count = stderr
        .lines()
        .filter(|l| l.contains("ERROR:") || l.contains("SCRIPT ERROR:"))
        .count();

    Ok(json!({
        "ok": ok,
        "error_code": error_code,
        "godot_bin": godot_bin,
        "gpu_used": gpu_used,
        "is_hardware_gpu": is_hw,
        "fps_valid": fps_valid,
        "headless": use_headless,
        "cleaned_up": cleaned_up,
        "bundle_files": bundle_files,
        "bundle_bytes": bundle_bytes,
        "metrics": {
            "scene": metrics_file["scene"],
            "godot_version": metrics_file["godot_version"],
            "display_driver": metrics_file["display_driver"],
            "video_adapter": metrics_file["video_adapter"],
            "video_vendor": metrics_file["video_vendor"],
            "fps": metrics_file["fps"],
            "low_1pct_fps": metrics_file["low_1pct_fps"],
            "avg_frame_ms": metrics_file["avg_frame_ms"],
            "p95_frame_ms": metrics_file["p95_frame_ms"],
            "frames_sampled": metrics_file["frames_sampled"],
            "captures_requested": capture_count,
            "captures_saved": captures_saved,
            "visual_verified": visual_verified,
            "headless_fallback": headless_fallback,
            "import_ok": import_ok,
            "import_ms": import_ms,
            "import_stderr_tail": import_stderr_tail,
            "omitted_artifacts": omitted_artifacts,
            "error_count": stderr_err_count + metrics_file["errors"].as_array().map(|a| a.len()).unwrap_or(0),
            "errors": metrics_file["errors"],
            "stdout_tail": tail_lines(&stdout, 2000),
            "stderr_tail": tail_lines(&stderr, 2000),
        },
        "artifacts": artifacts,
    }))
}

pub fn rpc_godot_worker(args: &Value) -> Result<Value, &'static str> {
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
        return match reg.get(poll_id) {
            None => Err("OFFLOAD_RUN_NOT_FOUND"),
            Some(WorkerJobState::Running { .. }) => {
                Ok(json!({ "ok": true, "status": "running", "job_id": poll_id }))
            }
            Some(WorkerJobState::Completed { result, .. }) => Ok(json!({
                "ok": true,
                "status": "completed",
                "job_id": poll_id,
                "result": result.clone(),
            })),
            Some(WorkerJobState::Failed { error, .. }) => Err(*error),
        };
    }

    if args.get("async").and_then(Value::as_bool).unwrap_or(false) {
        let _ = find_verified_godot_binary().ok_or("OFFLOAD_GODOT_NOT_FOUND")?;
        let raw_url = args
            .get("preview_url")
            .or_else(|| args.get("previewUrl"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let _ = validate_internal_preview_url(raw_url)?;
        let job_id = format!("gjob-{}", random_hex(8));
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
            let outcome = run_godot_worker_sync(&bg_args);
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

    run_godot_worker_sync(args)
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

fn invoke_async_worker_rpc(
    data_dir: &Path,
    node: &str,
    rpc_command: &str,
    mut worker_args: Value,
    poll_budget_secs: u64,
) -> Result<Value, String> {
    if let Some(obj) = worker_args.as_object_mut() {
        obj.insert("async".to_string(), json!(true));
    }
    let started = route_peer_rpc(data_dir, node, rpc_command, &worker_args)?;
    if started["status"].as_str() == Some("running") {
        let job_id = started["job_id"]
            .as_str()
            .ok_or_else(|| "OFFLOAD_WORKER_EXEC_FAILED".to_string())?
            .to_string();
        let poll_deadline = Instant::now() + Duration::from_secs(poll_budget_secs);
        let mut consecutive_poll_errors = 0u32;
        while Instant::now() < poll_deadline {
            std::thread::sleep(Duration::from_secs(2));
            match route_peer_rpc(
                data_dir,
                node,
                rpc_command,
                &json!({ "poll_job_id": job_id }),
            ) {
                Ok(polled) => {
                    consecutive_poll_errors = 0;
                    match polled["status"].as_str() {
                        Some("running") => continue,
                        Some("completed") => return Ok(polled["result"].clone()),
                        _ => return Err("OFFLOAD_WORKER_EXEC_FAILED".to_string()),
                    }
                }
                Err(err) => {
                    let is_terminal = err.starts_with("OFFLOAD_") || err.starts_with("NODE_");
                    if is_terminal {
                        return Err(err);
                    }
                    consecutive_poll_errors += 1;
                    if consecutive_poll_errors >= 3 {
                        return Err(format!("OFFLOAD_WORKER_POLL_FAILED:{job_id}:{err}"));
                    }
                }
            }
        }
        return Err("OFFLOAD_WORKER_TIMEOUT".to_string());
    }
    Ok(started)
}

fn persist_worker_artifacts(
    data_dir: &Path,
    run_id: &str,
    raw_artifacts: Option<&Vec<Value>>,
) -> Result<(Vec<OffloadArtifact>, Vec<Value>), String> {
    let run_dir = offload_run_dir(data_dir, run_id).map_err(ToString::to_string)?;
    std::fs::create_dir_all(&run_dir).map_err(|_| "OFFLOAD_STORE_IO_FAILED".to_string())?;
    let mut saved = Vec::new();
    let mut omitted = Vec::new();
    let Some(arr) = raw_artifacts else {
        return Ok((saved, omitted));
    };
    let mut total_written = 0usize;
    for (idx, item) in arr.iter().enumerate() {
        let raw_fname = item["filename"].as_str().unwrap_or("");
        if idx >= 16 {
            omitted.push(json!({ "filename": raw_fname, "reason": "ARTIFACT_COUNT_LIMIT" }));
            continue;
        }
        let Ok(clean_fname) = validate_safe_id(raw_fname) else {
            omitted.push(json!({ "filename": raw_fname, "reason": "INVALID_FILENAME" }));
            continue;
        };
        let Some(b64) = item["base64"].as_str() else {
            omitted.push(json!({ "filename": clean_fname, "reason": "MISSING_PAYLOAD" }));
            continue;
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
            omitted.push(json!({ "filename": clean_fname, "reason": "BASE64_DECODE_FAILED" }));
            continue;
        };
        if bytes.is_empty() || bytes.len() > MAX_OFFLOAD_MEDIA_BYTES {
            omitted.push(json!({
                "filename": clean_fname,
                "size_bytes": bytes.len(),
                "reason": "ARTIFACT_SIZE_OUT_OF_RANGE"
            }));
            continue;
        }
        if total_written.saturating_add(bytes.len()) > MAX_OFFLOAD_JOB_ARTIFACTS_TOTAL_BYTES {
            omitted.push(json!({
                "filename": clean_fname,
                "size_bytes": bytes.len(),
                "reason": "JOB_ARTIFACT_BUDGET_EXCEEDED"
            }));
            continue;
        }
        let dest = run_dir.join(clean_fname);
        if std::fs::write(&dest, &bytes).is_ok() {
            total_written += bytes.len();
            saved.push(OffloadArtifact {
                label: item["label"].as_str().unwrap_or(clean_fname).to_string(),
                kind: item["kind"].as_str().unwrap_or("file").to_string(),
                filename: clean_fname.to_string(),
                mime: item["mime"]
                    .as_str()
                    .unwrap_or("application/octet-stream")
                    .to_string(),
                size_bytes: bytes.len() as u64,
                media_url: format!("/api/offload/media/{run_id}/{clean_fname}"),
                run_id: run_id.to_string(),
            });
        } else {
            omitted.push(json!({ "filename": clean_fname, "reason": "DISK_WRITE_FAILED" }));
        }
    }
    Ok((saved, omitted))
}

fn execute_blender_render_job_with_id(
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
        .map(ToString::to_string);
    let requested_target = args
        .get("target_connection_id")
        .or_else(|| args.get("targetConnectionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();
    let allow_fallback = args
        .get("allow_fallback")
        .or_else(|| args.get("allowFallback"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("render")
        .trim()
        .to_ascii_lowercase();

    let target_conn = if requested_target.eq_ignore_ascii_case("auto") {
        let cluster = execute_cluster_compute_status(data_dir)?;
        if let Some(gpu_node) = cluster["recommended"]["blender_gpu_node"].as_str() {
            gpu_node.to_string()
        } else if allow_fallback {
            cluster["recommended"]["blender_fallback_node"]
                .as_str()
                .map(ToString::to_string)
                .ok_or_else(|| "OFFLOAD_BLENDER_NOT_FOUND".to_string())?
        } else {
            return Err("OFFLOAD_NO_GPU_NODE_ONLINE".to_string());
        }
    } else {
        requested_target
    };

    let mut _stop_guard: Option<PreviewStopGuard> = None;
    let preview_url = if let Some(ref ws) = source_workspace {
        let same_node = source_conn == target_conn;
        let preview_info = route_peer_rpc(
            data_dir,
            &source_conn,
            "app_node_offload_preview_start",
            &json!({
                "workspace": ws,
                "ttl_secs": DEFAULT_PREVIEW_TTL_SECS,
                "loopback_only": same_node,
            }),
        )?;
        let server_id = preview_info["server_id"]
            .as_str()
            .ok_or_else(|| "OFFLOAD_PREVIEW_START_FAILED".to_string())?
            .to_string();
        _stop_guard = Some(PreviewStopGuard {
            data_dir: data_dir.to_path_buf(),
            source_conn: source_conn.clone(),
            server_id,
        });
        preview_info["preview_url"].as_str().map(ToString::to_string)
    } else {
        None
    };

    let engine_timeout = args
        .get("timeout_secs")
        .or_else(|| args.get("timeoutSecs"))
        .and_then(Value::as_u64)
        .unwrap_or(240)
        .clamp(30, 300);
    let poll_budget = BUNDLE_DOWNLOAD_TIMEOUT_SECS + engine_timeout + 45;

    let mut worker_args = args.clone();
    if let Some(obj) = worker_args.as_object_mut() {
        if let Some(url) = preview_url {
            obj.insert("preview_url".to_string(), json!(url));
        }
    }
    let worker_res = invoke_async_worker_rpc(
        data_dir,
        &target_conn,
        "app_node_offload_blender_worker",
        worker_args,
        poll_budget,
    )?;

    let (artifacts, persist_omitted) =
        persist_worker_artifacts(data_dir, run_id, worker_res["artifacts"].as_array())?;
    let finished_at = now_millis();
    let worker_ok = worker_res["ok"].as_bool().unwrap_or(false);
    let is_hw = worker_res["is_hardware_gpu"].as_bool().unwrap_or(false);
    let cleaned_up = worker_res["cleaned_up"].as_bool().unwrap_or(false);
    let gpu_used = worker_res["gpu_used"].as_str().map(ToString::to_string);
    let hw_required_failed = !allow_fallback && mode == "render" && !is_hw;
    let persist_failed = !persist_omitted.is_empty()
        || (mode == "render" && !artifacts.iter().any(|a| a.kind == "image"))
        || (mode == "export_glb"
            && !artifacts
                .iter()
                .any(|a| a.filename.to_ascii_lowercase().ends_with(".glb")));
    let ok = worker_ok && !hw_required_failed && !persist_failed;

    let mut metrics = worker_res["metrics"].clone();
    if !persist_omitted.is_empty() {
        if let Some(obj) = metrics.as_object_mut() {
            obj.insert("persist_omitted_artifacts".to_string(), json!(persist_omitted));
        }
    }

    let err_str = if !worker_ok {
        Some(
            worker_res["error_code"]
                .as_str()
                .unwrap_or("OFFLOAD_WORKER_EXEC_FAILED")
                .to_string(),
        )
    } else if persist_failed {
        Some("OFFLOAD_ARTIFACT_PERSIST_FAILED".to_string())
    } else if hw_required_failed {
        Some("OFFLOAD_HARDWARE_GPU_REQUIRED".to_string())
    } else {
        None
    };

    let manifest = OffloadManifest {
        run_id: run_id.to_string(),
        job_type: OffloadJobType::BlenderRender,
        status: if ok {
            if is_hw || mode != "render" {
                "completed".to_string()
            } else {
                "completed_fallback".to_string()
            }
        } else {
            "failed".to_string()
        },
        source_connection_id: source_conn,
        source_workspace,
        target_connection_id: target_conn.clone(),
        executor_node: target_conn,
        gpu_used,
        is_hardware_gpu: is_hw,
        fallback_used: mode == "render" && !is_hw,
        fps_valid: false,
        started_at,
        finished_at,
        duration_ms: (finished_at - started_at).max(0),
        metrics,
        artifacts,
        cleaned_up,
        colab_receipt: None,
        error: err_str,
    };
    save_offload_manifest(data_dir, &manifest).map_err(ToString::to_string)?;
    Ok(manifest)
}

fn execute_godot_run_job_with_id(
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
    let requested_target = args
        .get("target_connection_id")
        .or_else(|| args.get("targetConnectionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_string();
    let allow_fallback = args
        .get("allow_fallback")
        .or_else(|| args.get("allowFallback"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let requested_headless = args.get("headless").and_then(Value::as_bool).unwrap_or(false);

    let target_conn = if requested_target.eq_ignore_ascii_case("auto") {
        let cluster = execute_cluster_compute_status(data_dir)?;
        if let Some(gpu_node) = cluster["recommended"]["godot_gpu_node"].as_str() {
            gpu_node.to_string()
        } else if allow_fallback || requested_headless {
            cluster["recommended"]["godot_fallback_node"]
                .as_str()
                .map(ToString::to_string)
                .ok_or_else(|| "OFFLOAD_GODOT_NOT_FOUND".to_string())?
        } else {
            return Err("OFFLOAD_NO_GPU_NODE_ONLINE".to_string());
        }
    } else {
        requested_target
    };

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

    let engine_timeout = args
        .get("timeout_secs")
        .or_else(|| args.get("timeoutSecs"))
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(20, 240);
    let poll_budget =
        BUNDLE_DOWNLOAD_TIMEOUT_SECS + GODOT_IMPORT_TIMEOUT_SECS + engine_timeout + 45;

    let mut worker_args = args.clone();
    if let Some(obj) = worker_args.as_object_mut() {
        obj.insert(
            "preview_url".to_string(),
            json!(preview_info["preview_url"].as_str().unwrap_or("")),
        );
    }
    let worker_res = invoke_async_worker_rpc(
        data_dir,
        &target_conn,
        "app_node_offload_godot_worker",
        worker_args,
        poll_budget,
    )?;

    let (artifacts, persist_omitted) =
        persist_worker_artifacts(data_dir, run_id, worker_res["artifacts"].as_array())?;
    let finished_at = now_millis();
    let worker_ok = worker_res["ok"].as_bool().unwrap_or(false);
    let is_hw = worker_res["is_hardware_gpu"].as_bool().unwrap_or(false);
    let fps_valid = worker_res["fps_valid"].as_bool().unwrap_or(false);
    let cleaned_up = worker_res["cleaned_up"].as_bool().unwrap_or(false);
    let gpu_used = worker_res["gpu_used"].as_str().map(ToString::to_string);
    let hw_required_failed = !allow_fallback && !requested_headless && !is_hw;
    let req_captures = args
        .get("capture_count")
        .or_else(|| args.get("captureCount"))
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(0, 8);
    let persisted_imgs = artifacts.iter().filter(|a| a.kind == "image").count() as u64;
    let persist_failed = !persist_omitted.is_empty()
        || (!requested_headless && req_captures > 0 && persisted_imgs < req_captures);
    let ok = worker_ok && !hw_required_failed && !persist_failed;

    let mut metrics = worker_res["metrics"].clone();
    if !persist_omitted.is_empty() {
        if let Some(obj) = metrics.as_object_mut() {
            obj.insert("persist_omitted_artifacts".to_string(), json!(persist_omitted));
        }
    }

    let err_str = if !worker_ok {
        Some(
            worker_res["error_code"]
                .as_str()
                .unwrap_or("OFFLOAD_WORKER_EXEC_FAILED")
                .to_string(),
        )
    } else if persist_failed {
        Some("OFFLOAD_ARTIFACT_PERSIST_FAILED".to_string())
    } else if hw_required_failed {
        Some("OFFLOAD_HARDWARE_GPU_REQUIRED".to_string())
    } else {
        None
    };

    let manifest = OffloadManifest {
        run_id: run_id.to_string(),
        job_type: OffloadJobType::GodotRun,
        status: if ok {
            if is_hw {
                "completed".to_string()
            } else {
                "completed_fallback".to_string()
            }
        } else {
            "failed".to_string()
        },
        source_connection_id: source_conn,
        source_workspace: Some(source_workspace),
        target_connection_id: target_conn.clone(),
        executor_node: target_conn,
        gpu_used,
        is_hardware_gpu: is_hw,
        fallback_used: !is_hw,
        fps_valid,
        started_at,
        finished_at,
        duration_ms: (finished_at - started_at).max(0),
        metrics,
        artifacts,
        cleaned_up,
        colab_receipt: None,
        error: err_str,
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

    // Resolve source_workspace from project route (prefer last_preview_workspace for webgl, project root for blender/godot)
    let raw_job_type = obj
        .get("job_type")
        .or_else(|| obj.get("jobType"))
        .and_then(Value::as_str)
        .unwrap_or("webgl_verify");
    let prefer_root = matches!(
        OffloadJobType::parse(raw_job_type).ok(),
        Some(OffloadJobType::BlenderRender | OffloadJobType::GodotRun)
    );
    let has_ws = obj
        .get("source_workspace")
        .or_else(|| obj.get("sourceWorkspace"))
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_ws {
        let ws_opt = if prefer_root {
            route
                .as_ref()
                .and_then(|r| r.workspace_path.as_deref().or(r.last_preview_workspace.as_deref()))
        } else {
            route
                .as_ref()
                .and_then(|r| r.last_preview_workspace.as_deref().or(r.workspace_path.as_deref()))
        };
        if let Some(ws) = ws_opt {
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
        OffloadJobType::WebglVerify | OffloadJobType::GodotRun => {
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
        OffloadJobType::BlenderRender => {
            let ws = args
                .get("source_workspace")
                .or_else(|| args.get("sourceWorkspace"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let inline_script = args
                .get("script_content")
                .or_else(|| args.get("scriptContent"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if ws.is_empty() && inline_script.is_empty() {
                return Err("OFFLOAD_WORKSPACE_REQUIRED".to_string());
            }
            if inline_script.len() > MAX_BLENDER_SCRIPT_BYTES {
                return Err("OFFLOAD_SCRIPT_TOO_LARGE".to_string());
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
            OffloadJobType::BlenderRender => {
                execute_blender_render_job_with_id(data_dir, &run_id, started_at, args)?
            }
            OffloadJobType::GodotRun => {
                execute_godot_run_job_with_id(data_dir, &run_id, started_at, args)?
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
            OffloadJobType::BlenderRender => {
                execute_blender_render_job_with_id(&bg_dir, &bg_run_id, started_at, &bg_args)
            }
            OffloadJobType::GodotRun => {
                execute_godot_run_job_with_id(&bg_dir, &bg_run_id, started_at, &bg_args)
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

    #[test]
    fn workspace_bundle_pack_and_extract_excludes_secrets_and_preserves_assets() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("godot/scenes")).unwrap();
        std::fs::create_dir_all(src.path().join(".git")).unwrap();
        std::fs::create_dir_all(src.path().join("secrets")).unwrap();
        std::fs::write(src.path().join("godot/project.godot"), "[application]\nconfig/name=\"Demo\"\n").unwrap();
        std::fs::write(src.path().join("godot/scenes/main.tscn"), "[gd_scene format=3]\n").unwrap();
        std::fs::write(src.path().join(".env"), "API_KEY=secret\n").unwrap();
        std::fs::write(src.path().join(".git/config"), "[core]\n").unwrap();
        std::fs::write(src.path().join("secrets/prod.json"), "{}").unwrap();
        std::fs::write(src.path().join("private.key"), "KEY").unwrap();

        let gz = pack_workspace_bundle_gz(src.path()).unwrap();
        let (count, _bytes) = extract_bob_bundle_gz(&gz, dst.path()).unwrap();
        assert_eq!(count, 2);
        assert!(dst.path().join("godot/project.godot").is_file());
        assert!(dst.path().join("godot/scenes/main.tscn").is_file());
        assert!(!dst.path().join(".env").exists());
        assert!(!dst.path().join(".git/config").exists());
        assert!(!dst.path().join("secrets/prod.json").exists());
        assert!(!dst.path().join("private.key").exists());
    }
}
