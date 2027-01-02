//! Persistent server-side follow-up queue for remote coding sessions (`DshSessions`).
//!
//! Ensures messages queued while a Codex / AGY / Claude / Grok / Pi / DSH turn is running
//! automatically dispatch as soon as the previous turn completes—even if the user switches
//! sessions, closes the browser, locks their phone, or moves between devices.

use crate::now_millis;
use crate::orchestration::route_node_rpc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const MAX_QUEUED_ITEMS: usize = 10;
const MAX_BUSY_RETRIES: u32 = 15;
const TOMBSTONE_TTL_MS: i64 = 10 * 60 * 1000;
const WATCHER_INTERVAL_SECS: u64 = 4;

static QUEUE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn queue_lock() -> &'static Mutex<()> {
    QUEUE_LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QueuedFollowupItem {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Value>,
    #[serde(default, alias = "createdAt")]
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionQueueRecord {
    pub connection_id: String,
    pub session_id: String,
    #[serde(default)]
    pub items: Vec<QueuedFollowupItem>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub approval_mode: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub dispatching: bool,
    #[serde(default)]
    pub busy_retries: u32,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_dispatched_request_id: Option<String>,
    #[serde(default)]
    pub last_dispatched_at: Option<i64>,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SessionQueueFile {
    #[serde(default)]
    queues: BTreeMap<String, SessionQueueRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeSessionProbe {
    Idle,
    Busy,
    Unreachable,
}

fn queue_key(connection_id: &str, session_id: &str) -> String {
    format!("{connection_id}::{session_id}")
}

fn store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("session_queues.json")
}

fn load_file_unlocked(data_dir: &Path) -> SessionQueueFile {
    let path = store_path(data_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return SessionQueueFile::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_file_unlocked(data_dir: &Path, file: &SessionQueueFile) -> Result<(), String> {
    let path = store_path(data_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("QUEUE_DIR_ERROR: {e}"))?;
    }
    let tmp = data_dir.join(format!("session_queues.json.tmp.{}", now_millis()));
    let body = serde_json::to_string_pretty(file).map_err(|e| format!("QUEUE_JSON_ERROR: {e}"))?;
    fs::write(&tmp, body).map_err(|e| format!("QUEUE_WRITE_ERROR: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("QUEUE_RENAME_ERROR: {e}")
    })
}

fn prune_stale_tombstones(file: &mut SessionQueueFile, now: i64) {
    file.queues.retain(|_, rec| {
        if !rec.items.is_empty() || rec.dispatching {
            return true;
        }
        rec.last_dispatched_at
            .is_some_and(|at| now.saturating_sub(at) <= TOMBSTONE_TTL_MS)
    });
}

fn sanitize_items(raw: Option<&Value>, now: i64) -> Vec<QueuedFollowupItem> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (idx, item) in arr.iter().enumerate() {
        if out.len() >= MAX_QUEUED_ITEMS {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let attachments = obj
            .get("attachments")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if text.is_empty() && attachments.is_empty() {
            continue;
        }
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("q-{now}-{idx}"));
        if !seen.insert(id.clone()) {
            continue;
        }
        let created_at = obj
            .get("createdAt")
            .or_else(|| obj.get("created_at"))
            .and_then(Value::as_i64)
            .filter(|&v| v > 0)
            .unwrap_or(now);
        out.push(QueuedFollowupItem {
            id,
            text,
            attachments,
            created_at,
        });
    }
    out
}

fn optional_trimmed(args: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = args
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
    }
    None
}

fn extract_conn_and_session(args: &Value) -> Result<(String, String), &'static str> {
    let conn = args
        .get("connectionId")
        .or_else(|| args.get("connection_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("DSH_CONNECTION_REQUIRED")?;
    let sid = args
        .get("sessionId")
        .or_else(|| args.get("session_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("DSH_SESSION_REQUIRED")?;
    Ok((conn.to_string(), sid.to_string()))
}

fn record_to_json(conn: &str, sid: &str, rec: Option<&SessionQueueRecord>) -> Value {
    match rec {
        Some(r) => json!({
            "connection_id": r.connection_id,
            "session_id": r.session_id,
            "items": r.items.iter().map(|i| json!({
                "id": i.id,
                "text": i.text,
                "attachments": i.attachments,
                "createdAt": i.created_at,
            })).collect::<Vec<_>>(),
            "paused": r.paused && !r.items.is_empty(),
            "dispatching": r.dispatching,
            "last_error": r.last_error,
            "last_dispatched_request_id": r.last_dispatched_request_id,
            "last_dispatched_at": r.last_dispatched_at,
            "updated_at": r.updated_at,
        }),
        None => json!({
            "connection_id": conn,
            "session_id": sid,
            "items": [],
            "paused": false,
            "dispatching": false,
            "last_error": Value::Null,
            "last_dispatched_request_id": Value::Null,
            "last_dispatched_at": Value::Null,
            "updated_at": 0,
        }),
    }
}

pub fn rpc_get(data_dir: &Path, args: &Value) -> Result<Value, &'static str> {
    let (conn, sid) = extract_conn_and_session(args)?;
    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let file = load_file_unlocked(data_dir);
    let rec = file.queues.get(&queue_key(&conn, &sid));
    Ok(record_to_json(&conn, &sid, rec))
}

pub fn rpc_set(data_dir: &Path, args: &Value) -> Result<Value, &'static str> {
    let (conn, sid) = extract_conn_and_session(args)?;
    let now = now_millis();
    let items = sanitize_items(args.get("items"), now);
    let paused = args.get("paused").and_then(Value::as_bool).unwrap_or(false) && !items.is_empty();
    let model = optional_trimmed(args, &["model"]);
    let reasoning_effort = optional_trimmed(args, &["reasoningEffort", "reasoning_effort"]);
    let approval_mode = optional_trimmed(args, &["approvalMode", "approval_mode"]);
    let workspace = optional_trimmed(args, &["workspace"]);

    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load_file_unlocked(data_dir);
    prune_stale_tombstones(&mut file, now);
    let key = queue_key(&conn, &sid);
    let existing = file.queues.get(&key).cloned();

    let next = SessionQueueRecord {
        connection_id: conn.clone(),
        session_id: sid.clone(),
        items: items.clone(),
        paused,
        model: model.or_else(|| existing.as_ref().and_then(|e| e.model.clone())),
        reasoning_effort: reasoning_effort
            .or_else(|| existing.as_ref().and_then(|e| e.reasoning_effort.clone())),
        approval_mode: approval_mode
            .or_else(|| existing.as_ref().and_then(|e| e.approval_mode.clone())),
        workspace: workspace.or_else(|| existing.as_ref().and_then(|e| e.workspace.clone())),
        dispatching: existing.as_ref().is_some_and(|e| e.dispatching),
        busy_retries: 0,
        last_error: None,
        last_dispatched_request_id: existing
            .as_ref()
            .and_then(|e| e.last_dispatched_request_id.clone()),
        last_dispatched_at: existing.as_ref().and_then(|e| e.last_dispatched_at),
        updated_at: now,
    };

    if next.items.is_empty() && !next.dispatching && next.last_dispatched_at.is_none() {
        file.queues.remove(&key);
        let _ = save_file_unlocked(data_dir, &file);
        return Ok(record_to_json(&conn, &sid, None));
    }

    let resp = record_to_json(&conn, &sid, Some(&next));
    file.queues.insert(key, next);
    save_file_unlocked(data_dir, &file).map_err(|_| "DSH_QUEUE_SAVE_FAILED")?;
    Ok(resp)
}

pub fn rpc_dispatch(data_dir: &Path, args: &Value) -> Result<Value, String> {
    let (conn, sid) = extract_conn_and_session(args).map_err(str::to_owned)?;
    let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);
    Ok(try_dispatch_session_queue(data_dir, &conn, &sid, force))
}

fn is_native_session_id(sid: &str) -> bool {
    sid.starts_with("agy:")
        || sid.starts_with("codex:")
        || sid.starts_with("claude-jsonl:")
        || sid.starts_with("grok:")
        || sid.starts_with("pi:")
}

fn page_indicates_busy(page: &Value) -> bool {
    if page
        .pointer("/bob_holder/running")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return true;
    }
    if page
        .pointer("/terminal_holder/busy")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return true;
    }
    if page
        .get("pending_questions")
        .and_then(Value::as_array)
        .is_some_and(|qs| {
            qs.iter()
                .any(|q| q.get("state").and_then(Value::as_str) == Some("open"))
        })
    {
        return true;
    }
    false
}

fn native_events_indicate_busy(events_page: &Value, now: i64) -> bool {
    let Some(snaps) = events_page.get("snapshots").and_then(Value::as_array) else {
        return false;
    };
    for snap in snaps {
        let st = snap
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(st.as_str(), "accepted" | "running") {
            return true;
        }
        if let Some(approvals) = snap
            .pointer("/activity/approvals")
            .and_then(Value::as_array)
        {
            for app in approvals {
                let actionable = app.get("actionable").and_then(Value::as_bool) == Some(true);
                let pending = app.get("status").and_then(Value::as_str) == Some("pending");
                let not_expired = app
                    .get("expires_at")
                    .and_then(Value::as_i64)
                    .is_some_and(|exp| exp > now);
                if actionable && pending && not_expired {
                    return true;
                }
            }
        }
    }
    false
}

fn probe_session_busy_on_node(data_dir: &Path, conn: &str, sid: &str) -> NodeSessionProbe {
    let page = match route_node_rpc(
        data_dir,
        conn,
        "app_dsh_page",
        &json!({
            "connectionId": conn,
            "sessionId": sid,
        }),
    ) {
        Ok(v) => v,
        Err(_) => return NodeSessionProbe::Unreachable,
    };
    if page_indicates_busy(&page) {
        return NodeSessionProbe::Busy;
    }

    if is_native_session_id(sid) {
        match route_node_rpc(
            data_dir,
            conn,
            "app_native_events",
            &json!({
                "connectionId": conn,
                "sessionId": sid,
                "after": 0,
            }),
        ) {
            Ok(ev) => {
                if native_events_indicate_busy(&ev, now_millis()) {
                    return NodeSessionProbe::Busy;
                }
            }
            Err(_) => return NodeSessionProbe::Unreachable,
        }
    } else if let Ok(live) = route_node_rpc(
        data_dir,
        conn,
        "app_dsh_live",
        &json!({
            "connectionId": conn,
            "sessionId": sid,
        }),
    ) {
        if live.get("active").and_then(Value::as_bool) == Some(true) {
            return NodeSessionProbe::Busy;
        }
    }

    NodeSessionProbe::Idle
}

fn generate_queue_request_id() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut b = [0u8; 16];
    let _ = SystemRandom::new().fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn coalesce_items(items: &[QueuedFollowupItem]) -> (String, Vec<Value>) {
    let text = items
        .iter()
        .map(|i| i.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut attachments = Vec::new();
    for item in items {
        attachments.extend(item.attachments.iter().cloned());
    }
    (text, attachments)
}

/// Atomically checks, claims, and dispatches queued follow-up messages for `(conn, sid)`.
/// Safe for concurrent calls from both the background watcher and frontend `watch(isRemoteBusy)`.
pub fn try_dispatch_session_queue(data_dir: &Path, conn: &str, sid: &str, force: bool) -> Value {
    try_dispatch_with(
        data_dir,
        conn,
        sid,
        force,
        |d, c, s| probe_session_busy_on_node(d, c, s),
        |d, c, payload| route_node_rpc(d, c, "app_dsh_prompt", payload),
    )
}

fn try_dispatch_with<FProbe, FPrompt>(
    data_dir: &Path,
    conn: &str,
    sid: &str,
    force: bool,
    probe_fn: FProbe,
    prompt_fn: FPrompt,
) -> Value
where
    FProbe: Fn(&Path, &str, &str) -> NodeSessionProbe,
    FPrompt: Fn(&Path, &str, &Value) -> Result<Value, String>,
{
    let key = queue_key(conn, sid);
    let snapshot: SessionQueueRecord;

    {
        let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut file = load_file_unlocked(data_dir);
        let Some(rec) = file.queues.get_mut(&key) else {
            return json!({ "dispatched": false, "reason": "empty" });
        };
        if rec.items.is_empty() {
            return json!({ "dispatched": false, "reason": "empty" });
        }
        if rec.dispatching {
            return json!({ "dispatched": false, "reason": "already_dispatching" });
        }
        if rec.paused && !force {
            return json!({ "dispatched": false, "reason": "paused" });
        }
        rec.dispatching = true;
        snapshot = rec.clone();
        let _ = save_file_unlocked(data_dir, &file);
    }

    if !force {
        match probe_fn(data_dir, conn, sid) {
            NodeSessionProbe::Busy => {
                clear_dispatching_flag(data_dir, &key);
                return json!({ "dispatched": false, "reason": "session_busy" });
            }
            NodeSessionProbe::Unreachable => {
                clear_dispatching_flag(data_dir, &key);
                return json!({ "dispatched": false, "reason": "node_unreachable" });
            }
            NodeSessionProbe::Idle => {}
        }
    }

    let (merged_text, merged_attachments) = coalesce_items(&snapshot.items);
    if merged_text.is_empty() && merged_attachments.is_empty() {
        finish_dispatched(data_dir, &key, &snapshot.items, None, now_millis());
        return json!({ "dispatched": false, "reason": "empty" });
    }

    let request_id = generate_queue_request_id();
    let mut prompt_payload = json!({
        "connectionId": conn,
        "sessionId": sid,
        "text": merged_text,
        "requestId": request_id,
        "takeover": false,
    });
    if !merged_attachments.is_empty() {
        prompt_payload["attachments"] = Value::Array(merged_attachments);
    }
    if let Some(m) = snapshot.model.as_deref() {
        prompt_payload["model"] = json!(m);
    }
    if let Some(eff) = snapshot.reasoning_effort.as_deref() {
        prompt_payload["reasoningEffort"] = json!(eff);
    }
    if let Some(mode) = snapshot.approval_mode.as_deref() {
        prompt_payload["approvalMode"] = json!(mode);
    }
    if let Some(ws) = snapshot.workspace.as_deref() {
        prompt_payload["workspace"] = json!(ws);
    }

    match prompt_fn(data_dir, conn, &prompt_payload) {
        Ok(receipt) => {
            let status = receipt
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let accepted_sid = receipt.get("session_id").and_then(Value::as_str) == Some(sid);
            let accepted_rid =
                receipt.get("request_id").and_then(Value::as_str) == Some(request_id.as_str());
            if status == "accepted" && accepted_sid && accepted_rid {
                let now = now_millis();
                finish_dispatched(
                    data_dir,
                    &key,
                    &snapshot.items,
                    Some(request_id.clone()),
                    now,
                );
                return json!({
                    "dispatched": true,
                    "request_id": request_id,
                    "session_id": sid,
                    "connection_id": conn,
                    "dispatched_at": now,
                });
            }
            let reason = receipt
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("DSH_NOT_ACCEPTED")
                .to_string();
            if reason == "HARNESS_SESSION_BUSY" {
                handle_busy_retry(data_dir, &key, &reason);
                return json!({ "dispatched": false, "reason": reason, "will_retry": true });
            }
            handle_hard_failure(data_dir, &key, &reason);
            json!({ "dispatched": false, "reason": reason, "paused": true })
        }
        Err(err) => {
            if err.contains("HARNESS_SESSION_BUSY") {
                handle_busy_retry(data_dir, &key, "HARNESS_SESSION_BUSY");
                return json!({ "dispatched": false, "reason": "HARNESS_SESSION_BUSY", "will_retry": true });
            }
            // Transient network/timeout errors should keep waiting rather than permanently pausing.
            if err.contains("TIMEOUT")
                || err.contains("CONNECT")
                || err.contains("UNREACHABLE")
                || err.contains("CONNECTION")
            {
                clear_dispatching_flag(data_dir, &key);
                return json!({ "dispatched": false, "reason": err, "will_retry": true });
            }
            handle_hard_failure(data_dir, &key, &err);
            json!({ "dispatched": false, "reason": err, "paused": true })
        }
    }
}

fn clear_dispatching_flag(data_dir: &Path, key: &str) {
    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load_file_unlocked(data_dir);
    if let Some(rec) = file.queues.get_mut(key) {
        rec.dispatching = false;
        let _ = save_file_unlocked(data_dir, &file);
    }
}

fn finish_dispatched(
    data_dir: &Path,
    key: &str,
    dispatched_items: &[QueuedFollowupItem],
    request_id: Option<String>,
    now: i64,
) {
    let dispatched_ids: HashSet<&str> = dispatched_items.iter().map(|i| i.id.as_str()).collect();
    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load_file_unlocked(data_dir);
    if let Some(rec) = file.queues.get_mut(key) {
        rec.items.retain(|i| !dispatched_ids.contains(i.id.as_str()));
        rec.dispatching = false;
        rec.busy_retries = 0;
        rec.last_error = None;
        if rec.items.is_empty() {
            rec.paused = false;
        }
        if let Some(rid) = request_id {
            rec.last_dispatched_request_id = Some(rid);
            rec.last_dispatched_at = Some(now);
        }
        rec.updated_at = now;
    }
    prune_stale_tombstones(&mut file, now);
    let _ = save_file_unlocked(data_dir, &file);
}

fn handle_busy_retry(data_dir: &Path, key: &str, reason: &str) {
    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load_file_unlocked(data_dir);
    if let Some(rec) = file.queues.get_mut(key) {
        rec.dispatching = false;
        rec.busy_retries = rec.busy_retries.saturating_add(1);
        rec.last_error = Some(reason.to_string());
        if rec.busy_retries >= MAX_BUSY_RETRIES {
            rec.paused = true;
        }
        rec.updated_at = now_millis();
        let _ = save_file_unlocked(data_dir, &file);
    }
}

fn handle_hard_failure(data_dir: &Path, key: &str, reason: &str) {
    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load_file_unlocked(data_dir);
    if let Some(rec) = file.queues.get_mut(key) {
        rec.dispatching = false;
        rec.paused = !rec.items.is_empty();
        rec.last_error = Some(reason.to_string());
        rec.updated_at = now_millis();
        let _ = save_file_unlocked(data_dir, &file);
    }
}

fn recover_stale_dispatching_flags(data_dir: &Path) {
    let path = store_path(data_dir);
    if !path.exists() {
        return;
    }
    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load_file_unlocked(data_dir);
    let mut changed = false;
    for rec in file.queues.values_mut() {
        if rec.dispatching {
            rec.dispatching = false;
            changed = true;
        }
    }
    let before = file.queues.len();
    prune_stale_tombstones(&mut file, now_millis());
    if changed || file.queues.len() != before {
        let _ = save_file_unlocked(data_dir, &file);
    }
}

fn list_unpaused_candidates(data_dir: &Path) -> Vec<(String, String)> {
    let path = store_path(data_dir);
    if !path.exists() {
        return Vec::new();
    }
    let _guard = queue_lock().lock().unwrap_or_else(|e| e.into_inner());
    let file = load_file_unlocked(data_dir);
    file.queues
        .values()
        .filter(|rec| !rec.items.is_empty() && !rec.paused && !rec.dispatching)
        .map(|rec| (rec.connection_id.clone(), rec.session_id.clone()))
        .collect()
}

pub fn spawn_session_queue_watcher(data_dir: PathBuf, stop: Arc<AtomicBool>) {
    recover_stale_dispatching_flags(&data_dir);
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let candidates = list_unpaused_candidates(&data_dir);
            for (conn, sid) in candidates {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let _ = try_dispatch_session_queue(&data_dir, &conn, &sid, false);
            }
            for _ in 0..(WATCHER_INTERVAL_SECS * 5) {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn queue_waits_while_busy_then_dispatches_once_preserving_concurrent_items() {
        let dir = tempfile::tempdir().unwrap();
        let set_res = rpc_set(
            dir.path(),
            &json!({
                "connectionId": "vps3",
                "sessionId": "codex:abc-123",
                "items": [
                    { "id": "q1", "text": "Follow up line 1", "attachments": [], "createdAt": 1000 },
                    { "id": "q2", "text": "Follow up line 2", "attachments": [], "createdAt": 2000 }
                ],
                "paused": false,
                "model": "gpt-6.3-astra",
                "reasoningEffort": "high",
                "workspace": "/home/ubuntu/code/demo"
            }),
        )
        .unwrap();
        assert_eq!(set_res["items"].as_array().unwrap().len(), 2);
        assert_eq!(set_res["paused"], false);

        // 1. Busy probe -> must NOT dispatch and must keep items unpaused
        let prompt_calls = AtomicUsize::new(0);
        let busy_res = try_dispatch_with(
            dir.path(),
            "vps3",
            "codex:abc-123",
            false,
            |_, _, _| NodeSessionProbe::Busy,
            |_, _, _| {
                prompt_calls.fetch_add(1, Ordering::SeqCst);
                Ok(json!({ "status": "accepted" }))
            },
        );
        assert_eq!(busy_res["dispatched"], false);
        assert_eq!(busy_res["reason"], "session_busy");
        assert_eq!(prompt_calls.load(Ordering::SeqCst), 0);

        // 2. Idle probe -> coalesces items and dispatches ONCE; new concurrent item q3 added during RPC survives!
        let dispatched_res = try_dispatch_with(
            dir.path(),
            "vps3",
            "codex:abc-123",
            false,
            |_, _, _| NodeSessionProbe::Idle,
            |d, _, payload| {
                prompt_calls.fetch_add(1, Ordering::SeqCst);
                assert_eq!(
                    payload["text"].as_str().unwrap(),
                    "Follow up line 1\n\nFollow up line 2"
                );
                assert_eq!(payload["model"].as_str().unwrap(), "gpt-6.3-astra");
                assert_eq!(payload["reasoningEffort"].as_str().unwrap(), "high");
                // Simulate user appending q3 concurrently while dshPrompt is in flight
                {
                    let _g = queue_lock().lock().unwrap();
                    let mut f = load_file_unlocked(d);
                    f.queues
                        .get_mut(&queue_key("vps3", "codex:abc-123"))
                        .unwrap()
                        .items
                        .push(QueuedFollowupItem {
                            id: "q3".into(),
                            text: "Concurrent follow up".into(),
                            attachments: vec![],
                            created_at: 3000,
                        });
                    save_file_unlocked(d, &f).unwrap();
                }
                Ok(json!({
                    "status": "accepted",
                    "session_id": payload["sessionId"],
                    "request_id": payload["requestId"]
                }))
            },
        );
        assert_eq!(dispatched_res["dispatched"], true);
        assert_eq!(prompt_calls.load(Ordering::SeqCst), 1);

        let after = rpc_get(
            dir.path(),
            &json!({ "connectionId": "vps3", "sessionId": "codex:abc-123" }),
        )
        .unwrap();
        assert_eq!(after["items"].as_array().unwrap().len(), 1);
        assert_eq!(after["items"][0]["id"], "q3");
        assert!(after["last_dispatched_at"].as_i64().unwrap() > 0);
        assert!(after["last_dispatched_request_id"].as_str().is_some());
    }

    #[test]
    fn paused_queue_does_not_auto_dispatch_and_busy_rejection_retries_without_losing_items() {
        let dir = tempfile::tempdir().unwrap();
        rpc_set(
            dir.path(),
            &json!({
                "connectionId": "vps3",
                "sessionId": "codex:paused-1",
                "items": [{ "id": "qp1", "text": "Stay paused", "attachments": [], "createdAt": 1000 }],
                "paused": true
            }),
        )
        .unwrap();

        let res = try_dispatch_with(
            dir.path(),
            "vps3",
            "codex:paused-1",
            false,
            |_, _, _| NodeSessionProbe::Idle,
            |_, _, _| panic!("paused queue must not auto-dispatch"),
        );
        assert_eq!(res["dispatched"], false);
        assert_eq!(res["reason"], "paused");

        // Unpause and simulate transient HARNESS_SESSION_BUSY -> keeps unpaused for retry
        rpc_set(
            dir.path(),
            &json!({
                "connectionId": "vps3",
                "sessionId": "codex:paused-1",
                "items": [{ "id": "qp1", "text": "Retry me", "attachments": [], "createdAt": 1000 }],
                "paused": false
            }),
        )
        .unwrap();
        let retry_res = try_dispatch_with(
            dir.path(),
            "vps3",
            "codex:paused-1",
            false,
            |_, _, _| NodeSessionProbe::Idle,
            |_, _, _| {
                Ok(json!({
                    "status": "not_accepted",
                    "reason": "HARNESS_SESSION_BUSY"
                }))
            },
        );
        assert_eq!(retry_res["dispatched"], false);
        assert_eq!(retry_res["will_retry"], true);
        let state = rpc_get(
            dir.path(),
            &json!({ "connectionId": "vps3", "sessionId": "codex:paused-1" }),
        )
        .unwrap();
        assert_eq!(state["paused"], false);
        assert_eq!(state["items"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn busy_detection_handles_holders_questions_and_pending_approvals() {
        assert!(page_indicates_busy(&json!({ "bob_holder": { "running": true } })));
        assert!(page_indicates_busy(&json!({ "terminal_holder": { "busy": true } })));
        assert!(page_indicates_busy(&json!({ "pending_questions": [{ "state": "open" }] })));
        assert!(!page_indicates_busy(&json!({
            "bob_holder": { "held": true, "running": false },
            "terminal_holder": { "busy": false },
            "pending_questions": []
        })));

        assert!(native_events_indicate_busy(
            &json!({ "snapshots": [{ "status": "running" }] }),
            1000
        ));
        assert!(native_events_indicate_busy(
            &json!({
                "snapshots": [{
                    "status": "completed",
                    "activity": { "approvals": [{ "actionable": true, "status": "pending", "expires_at": 5000 }] }
                }]
            }),
            1000
        ));
        assert!(!native_events_indicate_busy(
            &json!({ "snapshots": [{ "status": "completed", "activity": { "approvals": [] } }] }),
            1000
        ));
    }
}
