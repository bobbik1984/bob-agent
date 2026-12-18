//! Durable Step Ledger & Follow-up Event Batching for Async Background Workers (`WP-E1.2`).
//!
//! Persisted at `data_dir.join("jarvis_worker_tasks.json")` under a process-wide mutex
//! and atomic temp-file rename so concurrent Resident Clerk turns, RPC readers, and
//! background Worker threads never clobber state.

use crate::native_harness::TurnUsageSummary;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};

pub const WORKER_TASKS_FILE: &str = "jarvis_worker_tasks.json";

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn ledger_lock_for(data_dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    let key = data_dir.to_path_buf();
    Arc::clone(
        guard
            .entry(key)
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerTaskStatus {
    Queued,
    Running,
    WaitingApproval,
    Completed,
    Failed,
    Cancelled,
}

impl WorkerTaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingApproval => "waiting_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerLedgerStep {
    pub seq: u64,
    pub kind: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
    pub timestamp: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchedFollowupMessage {
    pub message_id: String,
    pub content: String,
    pub queued_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerTaskRecord {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_id: Option<String>,
    #[serde(default)]
    pub revision: u64,
    pub conversation_id: String,
    pub request_id: String,
    pub title: String,
    pub objective: String,
    pub context_summary: String,
    pub status: WorkerTaskStatus,
    pub clerk_model: String,
    pub maker_model: String,
    #[serde(default)]
    pub steps: Vec<WorkerLedgerStep>,
    #[serde(default)]
    pub pending_followups: Vec<BatchedFollowupMessage>,
    #[serde(default)]
    pub cancel_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_text: Option<String>,
    #[serde(default)]
    pub cards: Vec<Value>,
    #[serde(default)]
    pub approvals: Vec<Value>,
    #[serde(default)]
    pub usage: TurnUsageSummary,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WorkerTaskStoreData {
    #[serde(default)]
    pub next_seq: u64,
    #[serde(default)]
    pub tasks: Vec<WorkerTaskRecord>,
}

impl WorkerTaskStoreData {
    fn alloc_seq(&mut self) -> u64 {
        if self.next_seq == 0 {
            let max_existing = self
                .tasks
                .iter()
                .flat_map(|t| t.steps.iter().map(|s| s.seq))
                .max()
                .unwrap_or(0);
            self.next_seq = max_existing;
        }
        self.next_seq += 1;
        self.next_seq
    }
}

pub struct WorkerTaskStore;

impl WorkerTaskStore {
    fn store_path(data_dir: &Path) -> PathBuf {
        data_dir.join(WORKER_TASKS_FILE)
    }

    fn load_checked(data_dir: &Path) -> Result<WorkerTaskStoreData, &'static str> {
        let path = Self::store_path(data_dir);
        match std::fs::read(&path) {
            Ok(bytes) => {
                if bytes.is_empty() {
                    let backup = data_dir.join(format!(
                        "{WORKER_TASKS_FILE}.corrupt.{}",
                        crate::now_millis()
                    ));
                    let _ = std::fs::rename(&path, &backup);
                    return Err("WORKER_LEDGER_CORRUPT");
                }
                match serde_json::from_slice::<WorkerTaskStoreData>(&bytes) {
                    Ok(parsed) => Ok(parsed),
                    Err(_) => {
                        let backup = data_dir.join(format!(
                            "{WORKER_TASKS_FILE}.corrupt.{}",
                            crate::now_millis()
                        ));
                        let _ = std::fs::rename(&path, &backup);
                        Err("WORKER_LEDGER_CORRUPT")
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(WorkerTaskStoreData::default())
            }
            Err(_) => Err("WORKER_LEDGER_READ_FAILED"),
        }
    }

    fn load_unlocked(data_dir: &Path) -> WorkerTaskStoreData {
        Self::load_checked(data_dir).unwrap_or_default()
    }

    fn save_unlocked(data_dir: &Path, data: &WorkerTaskStoreData) -> Result<(), &'static str> {
        let _ = std::fs::create_dir_all(data_dir);
        let path = Self::store_path(data_dir);
        let raw =
            serde_json::to_string_pretty(data).map_err(|_| "WORKER_LEDGER_SERIALIZE_FAILED")?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = data_dir.join(format!(
            "{WORKER_TASKS_FILE}.tmp.{}.{}",
            std::process::id(),
            seq
        ));
        {
            let mut file =
                std::fs::File::create(&tmp_path).map_err(|_| "WORKER_LEDGER_WRITE_FAILED")?;
            file.write_all(raw.as_bytes())
                .map_err(|_| "WORKER_LEDGER_WRITE_FAILED")?;
            file.sync_all().map_err(|_| "WORKER_LEDGER_WRITE_FAILED")?;
        }
        if std::fs::rename(&tmp_path, &path).is_err() {
            if path.exists() {
                let _ = std::fs::remove_file(&path);
                if std::fs::rename(&tmp_path, &path).is_err() {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err("WORKER_LEDGER_RENAME_FAILED");
                }
            } else {
                let _ = std::fs::remove_file(&tmp_path);
                return Err("WORKER_LEDGER_RENAME_FAILED");
            }
        }
        Ok(())
    }

    /// Creates a new `WorkerTaskRecord` in `Queued` status and appends an initial `"dispatched"` step.
    #[allow(clippy::too_many_arguments)]
    pub fn create_task(
        data_dir: &Path,
        conversation_id: &str,
        request_id: &str,
        title: &str,
        objective: &str,
        context_summary: &str,
        clerk_model: &str,
        maker_model: &str,
    ) -> WorkerTaskRecord {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let now = crate::now_millis();
        let seq = data.alloc_seq();
        let task_id = format!("wtask-{now}-{seq}");
        let delegation_id = Some(format!("del-{now}-{seq}"));

        let initial_step = WorkerLedgerStep {
            seq,
            kind: "dispatched".to_owned(),
            summary: format!("Task dispatched: {}", title.trim()),
            detail: Some(json!({
                "title": title.trim(),
                "objective": objective.trim(),
                "maker_model": maker_model.trim(),
            })),
            timestamp: now,
        };

        let record = WorkerTaskRecord {
            task_id,
            delegation_id,
            revision: 1,
            conversation_id: conversation_id.trim().to_owned(),
            request_id: request_id.trim().to_owned(),
            title: title.trim().to_owned(),
            objective: objective.trim().to_owned(),
            context_summary: context_summary.trim().to_owned(),
            status: WorkerTaskStatus::Queued,
            clerk_model: clerk_model.trim().to_owned(),
            maker_model: maker_model.trim().to_owned(),
            steps: vec![initial_step],
            pending_followups: Vec::new(),
            cancel_requested: false,
            result_text: None,
            cards: Vec::new(),
            approvals: Vec::new(),
            usage: TurnUsageSummary::default(),
            created_at: now,
            updated_at: now,
        };

        data.tasks.push(record.clone());
        let _ = Self::save_unlocked(data_dir, &data);
        record
    }

    /// Returns a specific task by `task_id`.
    pub fn get_task(data_dir: &Path, task_id: &str) -> Option<WorkerTaskRecord> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = Self::load_unlocked(data_dir);
        data.tasks.into_iter().find(|t| t.task_id == task_id)
    }

    /// Returns the latest task in `Queued` or `Running` status for `conversation_id`.
    pub fn active_task_for_conversation(
        data_dir: &Path,
        conversation_id: &str,
    ) -> Option<WorkerTaskRecord> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = Self::load_unlocked(data_dir);
        let cid = conversation_id.trim();
        data.tasks
            .into_iter()
            .rev()
            .find(|t| {
                t.conversation_id == cid
                    && !t.cancel_requested
                    && matches!(
                        t.status,
                        WorkerTaskStatus::Queued | WorkerTaskStatus::Running
                    )
            })
    }

    /// Thread direct subscription: attaches a follow-up message directly to an active worker task
    /// without re-running the Clerk router. Returns `(snapshot, queued_count, message_id)`.
    pub fn enqueue_followup(
        data_dir: &Path,
        task_id: &str,
        message_id: &str,
        content: &str,
    ) -> Result<(WorkerTaskRecord, usize), &'static str> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err("FOLLOWUP_CONTENT_EMPTY");
        }
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_checked(data_dir)?;
        let task = data
            .tasks
            .iter_mut()
            .find(|t| t.task_id == task_id)
            .ok_or("WORKER_TASK_NOT_FOUND")?;

        if task.status.is_terminal() || task.cancel_requested {
            return Err("WORKER_TASK_NOT_ACTIVE");
        }

        let now = crate::now_millis();
        let mid = if message_id.trim().is_empty() {
            format!("fmsg-{now}-{}", task.pending_followups.len() + 1)
        } else {
            message_id.trim().to_owned()
        };

        if !task
            .pending_followups
            .iter()
            .any(|m| m.message_id == mid)
        {
            task.pending_followups.push(BatchedFollowupMessage {
                message_id: mid,
                content: trimmed.to_owned(),
                queued_at: now,
            });
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
        }

        let count = task.pending_followups.len();
        let snapshot = task.clone();
        Self::save_unlocked(data_dir, &data)?;
        Ok((snapshot, count))
    }

    /// Removes a mistakenly queued follow-up message before it is drained by the Worker.
    pub fn undo_followup(
        data_dir: &Path,
        task_id: &str,
        message_id: &str,
    ) -> Result<bool, &'static str> {
        let mid = message_id.trim();
        if mid.is_empty() {
            return Ok(false);
        }
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_checked(data_dir)?;
        let task = data
            .tasks
            .iter_mut()
            .find(|t| t.task_id == task_id)
            .ok_or("WORKER_TASK_NOT_FOUND")?;
        let before = task.pending_followups.len();
        task.pending_followups.retain(|m| m.message_id != mid);
        let removed = task.pending_followups.len() < before;
        if removed {
            task.revision = task.revision.saturating_add(1);
            task.updated_at = crate::now_millis();
            Self::save_unlocked(data_dir, &data)?;
        }
        Ok(removed)
    }

    /// On startup, reclaims any orphaned `pending_followups` left on tasks that reached a terminal
    /// state (e.g. crash right after user follow-up), appending an explanatory step so messages
    /// are never silently forgotten.
    pub fn reconcile_on_startup(
        data_dir: &Path,
    ) -> Vec<(String, String, Vec<BatchedFollowupMessage>)> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(mut data) = Self::load_checked(data_dir) else {
            return Vec::new();
        };
        let mut recovered = Vec::new();
        let now = crate::now_millis();
        let indices: Vec<usize> = data
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.status.is_terminal() && !t.pending_followups.is_empty())
            .map(|(i, _)| i)
            .collect();
        for idx in indices {
            let seq = data.alloc_seq();
            let drained = std::mem::take(&mut data.tasks[idx].pending_followups);
            let count = drained.len();
            data.tasks[idx].revision = data.tasks[idx].revision.saturating_add(1);
            data.tasks[idx].updated_at = now;
            data.tasks[idx].steps.push(WorkerLedgerStep {
                seq,
                kind: "followup_reconciled_unconsumed".to_owned(),
                summary: format!(
                    "Recovered {count} unconsumed follow-up message(s) after task entered terminal state"
                ),
                detail: Some(json!({ "messages": &drained })),
                timestamp: now,
            });
            recovered.push((
                data.tasks[idx].task_id.clone(),
                data.tasks[idx].conversation_id.clone(),
                drained,
            ));
        }
        if !recovered.is_empty() {
            let _ = Self::save_unlocked(data_dir, &data);
        }
        recovered
    }

    /// Event batching: atomically drains all queued follow-ups before the Worker's next ReAct
    /// iteration and records a `"followup_batched"` step in the ledger.
    pub fn drain_followups(data_dir: &Path, task_id: &str) -> Vec<BatchedFollowupMessage> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let Some(idx) = data.tasks.iter().position(|t| t.task_id == task_id) else {
            return Vec::new();
        };
        if data.tasks[idx].pending_followups.is_empty() {
            return Vec::new();
        }
        let seq = data.alloc_seq();
        let now = crate::now_millis();
        let drained = std::mem::take(&mut data.tasks[idx].pending_followups);
        let msg_ids: Vec<String> = drained.iter().map(|m| m.message_id.clone()).collect();
        data.tasks[idx].steps.push(WorkerLedgerStep {
            seq,
            kind: "followup_batched".to_owned(),
            summary: format!("Batched {} follow-up instruction(s)", drained.len()),
            detail: Some(json!({
                "count": drained.len(),
                "queued_count": drained.len(),
                "message_ids": msg_ids,
                "messages": &drained,
            })),
            timestamp: now,
        });
        data.tasks[idx].revision = data.tasks[idx].revision.saturating_add(1);
        data.tasks[idx].updated_at = now;
        let _ = Self::save_unlocked(data_dir, &data);
        drained
    }

    /// Appends a step to `task_id` and persists atomically.
    pub fn append_step(
        data_dir: &Path,
        task_id: &str,
        kind: &str,
        summary: &str,
        detail: Option<Value>,
    ) -> Option<WorkerLedgerStep> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let idx = data.tasks.iter().position(|t| t.task_id == task_id)?;
        let seq = data.alloc_seq();
        let now = crate::now_millis();
        let step = WorkerLedgerStep {
            seq,
            kind: kind.to_owned(),
            summary: summary.to_owned(),
            detail,
            timestamp: now,
        };
        data.tasks[idx].steps.push(step.clone());
        data.tasks[idx].revision = data.tasks[idx].revision.saturating_add(1);
        data.tasks[idx].updated_at = now;
        let _ = Self::save_unlocked(data_dir, &data);
        Some(step)
    }

    /// Records a structured card emitted by the Worker and appends a `"card"` ledger step.
    pub fn record_card(data_dir: &Path, task_id: &str, card: Value) -> Option<WorkerLedgerStep> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let idx = data.tasks.iter().position(|t| t.task_id == task_id)?;
        let seq = data.alloc_seq();
        let now = crate::now_millis();
        let title = card
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Card")
            .to_owned();
        data.tasks[idx].cards.push(card.clone());
        let step = WorkerLedgerStep {
            seq,
            kind: "card".to_owned(),
            summary: format!("Card: {title}"),
            detail: Some(card),
            timestamp: now,
        };
        data.tasks[idx].steps.push(step.clone());
        data.tasks[idx].revision = data.tasks[idx].revision.saturating_add(1);
        data.tasks[idx].updated_at = now;
        let _ = Self::save_unlocked(data_dir, &data);
        Some(step)
    }

    /// Records a pending approval emitted by the Worker, transitions status to `WaitingApproval`,
    /// and appends an `"approval_required"` step.
    pub fn record_approval(
        data_dir: &Path,
        task_id: &str,
        approval: Value,
    ) -> Option<WorkerLedgerStep> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let idx = data.tasks.iter().position(|t| t.task_id == task_id)?;
        let seq = data.alloc_seq();
        let now = crate::now_millis();
        let tool_name = approval
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or("tool")
            .to_owned();
        data.tasks[idx].approvals.push(approval.clone());
        data.tasks[idx].status = WorkerTaskStatus::WaitingApproval;
        let step = WorkerLedgerStep {
            seq,
            kind: "approval_required".to_owned(),
            summary: format!("Approval required for {tool_name}"),
            detail: Some(approval),
            timestamp: now,
        };
        data.tasks[idx].steps.push(step.clone());
        data.tasks[idx].revision = data.tasks[idx].revision.saturating_add(1);
        data.tasks[idx].updated_at = now;
        let _ = Self::save_unlocked(data_dir, &data);
        Some(step)
    }

    pub fn mark_status(
        data_dir: &Path,
        task_id: &str,
        status: WorkerTaskStatus,
    ) -> Option<WorkerTaskRecord> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let task = data.tasks.iter_mut().find(|t| t.task_id == task_id)?;
        task.status = status;
        task.revision = task.revision.saturating_add(1);
        task.updated_at = crate::now_millis();
        let out = task.clone();
        let _ = Self::save_unlocked(data_dir, &data);
        Some(out)
    }

    pub fn complete_task(
        data_dir: &Path,
        task_id: &str,
        result_text: &str,
        usage: TurnUsageSummary,
    ) -> Option<WorkerTaskRecord> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let idx = data.tasks.iter().position(|t| t.task_id == task_id)?;
        let seq = data.alloc_seq();
        let now = crate::now_millis();
        let task = &mut data.tasks[idx];
        task.status = WorkerTaskStatus::Completed;
        task.revision = task.revision.saturating_add(1);
        task.result_text = Some(result_text.to_owned());
        task.usage = usage.clone();
        task.updated_at = now;
        let preview: String = result_text.chars().take(160).collect();
        task.steps.push(WorkerLedgerStep {
            seq,
            kind: "completed".to_owned(),
            summary: if preview.trim().is_empty() {
                "Task completed".to_owned()
            } else {
                preview
            },
            detail: Some(json!({ "usage": usage })),
            timestamp: now,
        });
        let out = task.clone();
        let _ = Self::save_unlocked(data_dir, &data);
        Some(out)
    }

    pub fn fail_task(
        data_dir: &Path,
        task_id: &str,
        error_summary: &str,
        usage: Option<TurnUsageSummary>,
    ) -> Option<WorkerTaskRecord> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_unlocked(data_dir);
        let idx = data.tasks.iter().position(|t| t.task_id == task_id)?;
        let now = crate::now_millis();
        if data.tasks[idx].status == WorkerTaskStatus::Cancelled {
            if let Some(u) = usage {
                data.tasks[idx].usage = u;
                data.tasks[idx].revision = data.tasks[idx].revision.saturating_add(1);
                data.tasks[idx].updated_at = now;
                let _ = Self::save_unlocked(data_dir, &data);
            }
            return Some(data.tasks[idx].clone());
        }
        let seq = data.alloc_seq();
        let is_cancel = data.tasks[idx].cancel_requested
            || error_summary.contains("WORKER_TASK_CANCELLED");
        let task = &mut data.tasks[idx];
        if let Some(u) = usage {
            task.usage = u;
        }
        task.revision = task.revision.saturating_add(1);
        task.status = if is_cancel {
            WorkerTaskStatus::Cancelled
        } else {
            WorkerTaskStatus::Failed
        };
        task.updated_at = now;
        task.steps.push(WorkerLedgerStep {
            seq,
            kind: if is_cancel {
                "cancelled".to_owned()
            } else {
                "failed".to_owned()
            },
            summary: error_summary.to_owned(),
            detail: Some(json!({ "error": error_summary })),
            timestamp: now,
        });
        let out = task.clone();
        let _ = Self::save_unlocked(data_dir, &data);
        Some(out)
    }

    pub fn request_cancel(
        data_dir: &Path,
        task_id: &str,
    ) -> Result<WorkerTaskRecord, &'static str> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = Self::load_checked(data_dir)?;
        let idx = data
            .tasks
            .iter()
            .position(|t| t.task_id == task_id)
            .ok_or("WORKER_TASK_NOT_FOUND")?;

        let now = crate::now_millis();
        data.tasks[idx].cancel_requested = true;
        if !data.tasks[idx].status.is_terminal() {
            let seq = data.alloc_seq();
            data.tasks[idx].status = WorkerTaskStatus::Cancelled;
            data.tasks[idx].steps.push(WorkerLedgerStep {
                seq,
                kind: "cancelled".to_owned(),
                summary: "Task cancelled by user".to_owned(),
                detail: None,
                timestamp: now,
            });
        }
        data.tasks[idx].revision = data.tasks[idx].revision.saturating_add(1);
        data.tasks[idx].updated_at = now;
        let out = data.tasks[idx].clone();
        Self::save_unlocked(data_dir, &data)?;
        Ok(out)
    }

    pub fn is_cancelled(data_dir: &Path, task_id: &str) -> bool {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = Self::load_unlocked(data_dir);
        data.tasks
            .iter()
            .find(|t| t.task_id == task_id)
            .map(|t| t.cancel_requested || t.status == WorkerTaskStatus::Cancelled)
            .unwrap_or(false)
    }

    /// Lists worker tasks (optionally scoped to `conversation_id`), returning steps with
    /// `seq > after_seq` for seamless reconnect/poll recovery.
    pub fn list_tasks(
        data_dir: &Path,
        conversation_id: Option<&str>,
        after_seq: u64,
    ) -> Vec<Value> {
        let lock = ledger_lock_for(data_dir);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = Self::load_unlocked(data_dir);
        let cid_filter = conversation_id.map(str::trim).filter(|s| !s.is_empty());

        let mut out = Vec::new();
        for task in data.tasks {
            if let Some(cid) = cid_filter {
                if task.conversation_id != cid {
                    continue;
                }
            }
            let latest_seq = task.steps.last().map(|s| s.seq).unwrap_or(0);
            let steps: Vec<WorkerLedgerStep> = if after_seq > 0 {
                task.steps
                    .into_iter()
                    .filter(|s| s.seq > after_seq)
                    .collect()
            } else {
                task.steps
            };
            if after_seq > 0 && steps.is_empty() {
                continue;
            }
            out.push(json!({
                "task_id": task.task_id,
                "taskId": task.task_id,
                "delegation_id": task.delegation_id,
                "delegationId": task.delegation_id,
                "revision": task.revision,
                "conversation_id": task.conversation_id,
                "conversationId": task.conversation_id,
                "request_id": task.request_id,
                "requestId": task.request_id,
                "title": task.title,
                "objective": task.objective,
                "context_summary": task.context_summary,
                "contextSummary": task.context_summary,
                "status": task.status,
                "clerk_model": task.clerk_model,
                "clerkModel": task.clerk_model,
                "maker_model": task.maker_model,
                "makerModel": task.maker_model,
                "steps": steps,
                "latest_seq": latest_seq,
                "latestSeq": latest_seq,
                "pending_followups": task.pending_followups,
                "pendingFollowups": task.pending_followups,
                "cancel_requested": task.cancel_requested,
                "cancelRequested": task.cancel_requested,
                "result_text": task.result_text,
                "resultText": task.result_text,
                "cards": task.cards,
                "approvals": task.approvals,
                "usage": task.usage,
                "created_at": task.created_at,
                "createdAt": task.created_at,
                "updated_at": task.updated_at,
                "updatedAt": task.updated_at,
            }));
        }
        out
    }
}

/// Natural main-chat routing decision calibrated by **confidence × mistake cost** (`BOB-D-024`):
/// - Unrelated user questions or fresh topics stay in `NormalChat` (never hijacked).
/// - High-confidence, low-cost reversible refinements attach via `AutoEnqueueReversible`.
/// - Ambiguous short utterances or high-impact/irreversible verbs trigger `ConfirmRequired`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowupRouteDecision {
    NormalChat,
    AutoEnqueueReversible,
    ConfirmRequired { reason: &'static str },
}

fn cjk_bigrams(text: &str) -> HashSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut set = HashSet::new();
    for pair in chars.windows(2) {
        if pair[0] >= '\u{4e00}'
            && pair[0] <= '\u{9fff}'
            && pair[1] >= '\u{4e00}'
            && pair[1] <= '\u{9fff}'
        {
            set.insert(format!("{}{}", pair[0], pair[1]));
        }
    }
    set
}

fn ascii_tokens(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() >= 2)
        .collect()
}

pub fn classify_active_worker_message(
    user_text: &str,
    task: &WorkerTaskRecord,
) -> FollowupRouteDecision {
    let trimmed = user_text.trim();
    if trimmed.is_empty() {
        return FollowupRouteDecision::NormalChat;
    }
    let lower = trimmed.to_ascii_lowercase();

    // 1. High-impact or irreversible intent MUST never auto-enqueue without brief confirmation.
    const IRREVERSIBLE_MARKERS: &[&str] = &[
        "发布", "上线", "部署", "强推", "删除", "删掉", "清空", "发邮件", "外发", "发送给",
        "付款", "转账", "支付", "关单", "关闭工单", "publish", "deploy", "release", "delete",
        "force push", "payment",
    ];
    if IRREVERSIBLE_MARKERS.iter().any(|kw| trimmed.contains(kw) || lower.contains(kw)) {
        return FollowupRouteDecision::ConfirmRequired {
            reason: "high_impact_or_irreversible",
        };
    }

    // 2. Clearly unrelated personal/daily/control queries stay on the main Resident Clerk chat.
    const UNRELATED_TOPICS: &[&str] = &[
        "今天", "明天", "后天", "本周", "周六", "周日", "日程", "日历", "开会", "会议",
        "几点", "天气", "股票", "量化", "收件箱", "待办", "新建任务", "帮我查", "总结一下今天",
        "schedule", "calendar", "meeting", "weather",
    ];
    let task_ctx = format!("{} {}", task.title, task.objective);
    let task_ctx_lower = task_ctx.to_ascii_lowercase();
    let mentions_unrelated = UNRELATED_TOPICS
        .iter()
        .any(|kw| (trimmed.contains(kw) || lower.contains(kw)) && !task_ctx_lower.contains(kw) && !task_ctx.contains(kw));
    if mentions_unrelated {
        return FollowupRouteDecision::NormalChat;
    }

    // 3. Ambiguous short utterances while a background worker is running should ask briefly.
    const SHORT_AMBIGUOUS: &[&str] = &[
        "发吧", "发", "好", "好的", "行", "继续", "取消", "算了", "停止", "不对", "重来",
        "再改", "再改一下", "改一下", "撤回", "ok", "yes", "no", "go", "stop", "cancel",
    ];
    let char_count = trimmed.chars().count();
    if char_count <= 10
        && SHORT_AMBIGUOUS
            .iter()
            .any(|tok| lower == *tok || trimmed == *tok)
    {
        return FollowupRouteDecision::ConfirmRequired {
            reason: "ambiguous_short_utterance",
        };
    }

    // 3b. Unrelated questions (without explicit task back-reference) stay on the main chat.
    let is_question = trimmed.ends_with('?')
        || trimmed.ends_with('？')
        || trimmed.starts_with("顺便问")
        || lower.starts_with("what ")
        || lower.starts_with("who ")
        || lower.starts_with("when ")
        || lower.starts_with("where ")
        || lower.starts_with("why ")
        || lower.starts_with("how ");

    // 4. Explicit back-reference to the running task (reversible clarification).
    const EXPLICIT_BACKREF: &[&str] = &[
        "补给刚才", "补充到刚才", "顺便给", "刚才那个任务", "刚才那个活", "在刚才基础上",
        "顺便改一下刚才", "add to that task", "for the current task",
    ];
    if EXPLICIT_BACKREF.iter().any(|kw| trimmed.contains(kw) || lower.contains(kw)) {
        return FollowupRouteDecision::AutoEnqueueReversible;
    }

    if is_question {
        return FollowupRouteDecision::NormalChat;
    }

    // 4b. Non-question additive/style directives sent immediately while a worker runs.
    const ADDITIVE_PREFIXES_EN: &[&str] = &[
        "also ", "keep ", "make it ", "make sure ", "additionally ", "plus ", "highlight ",
    ];
    const ADDITIVE_PREFIXES_ZH: &[&str] = &[
        "顺便", "另外", "还有就是", "记得", "重点", "尽量", "保持",
    ];
    if char_count >= 10
        && (ADDITIVE_PREFIXES_EN.iter().any(|p| lower.starts_with(p))
            || ADDITIVE_PREFIXES_ZH.iter().any(|p| trimmed.starts_with(p)))
    {
        return FollowupRouteDecision::AutoEnqueueReversible;
    }

    // 5. High semantic overlap with the active task + concrete refinement detail (reversible).
    let msg_bigrams = cjk_bigrams(trimmed);
    let task_bigrams = cjk_bigrams(&task_ctx);
    let cjk_overlap = msg_bigrams.intersection(&task_bigrams).count();

    let msg_tokens = ascii_tokens(trimmed);
    let task_tokens = ascii_tokens(&task_ctx);
    let ascii_overlap = msg_tokens.intersection(&task_tokens).count();

    const REFINEMENT_CUES: &[&str] = &[
        "改", "调", "换", "加", "减", "留", "颜色", "尺寸", "位置", "高度", "宽度", "灯箱",
        "灯光", "字体", "文案", "参数", "渲染", "对比图", "细节", "换成", "变成", "冷白",
        "公分", "厘米", "毫米", "像素",
    ];
    let has_refinement = REFINEMENT_CUES.iter().any(|kw| trimmed.contains(kw));
    if (cjk_overlap >= 1 || ascii_overlap >= 1) && (has_refinement || char_count >= 10) {
        return FollowupRouteDecision::AutoEnqueueReversible;
    }

    FollowupRouteDecision::NormalChat
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_rpc::dispatch_runtime_rpc;

    #[test]
    fn worker_ledger_followup_batching_reconnect_recovery_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path();

        let created = WorkerTaskStore::create_task(
            data_dir,
            "conv-ledger-1",
            "req-1",
            "Compile Quarterly Brief",
            "Summarize Q3 metrics and draft notes",
            "User prefers concise bullet points",
            "deepseek-v4.1-flash-1017",
            "deepseek-v4-pro",
        );
        assert_eq!(created.status, WorkerTaskStatus::Queued);
        assert_eq!(created.steps.len(), 1);
        assert_eq!(created.steps[0].kind, "dispatched");
        let seq_dispatched = created.steps[0].seq;

        let active = WorkerTaskStore::active_task_for_conversation(data_dir, "conv-ledger-1")
            .expect("queued task must be active for conversation");
        assert_eq!(active.task_id, created.task_id);

        WorkerTaskStore::mark_status(data_dir, &created.task_id, WorkerTaskStatus::Running);

        // Enqueue 3 rapid follow-ups directly to active worker
        let (_, c1) = WorkerTaskStore::enqueue_followup(
            data_dir,
            &created.task_id,
            "m1",
            "Include APAC revenue numbers",
        )
        .unwrap();
        let (_, c2) = WorkerTaskStore::enqueue_followup(
            data_dir,
            &created.task_id,
            "m2",
            "Exclude draft projections",
        )
        .unwrap();
        let (_, c3) = WorkerTaskStore::enqueue_followup(
            data_dir,
            &created.task_id,
            "m3",
            "Save final summary to notes",
        )
        .unwrap();
        assert_eq!((c1, c2, c3), (1, 2, 3));

        // Drain atomically batches all 3 and records followup_batched step
        let drained = WorkerTaskStore::drain_followups(data_dir, &created.task_id);
        assert_eq!(drained.len(), 3);
        assert!(WorkerTaskStore::drain_followups(data_dir, &created.task_id).is_empty());

        let step_tool = WorkerTaskStore::append_step(
            data_dir,
            &created.task_id,
            "tool_start",
            "Running note_save",
            Some(json!({ "name": "note_save" })),
        )
        .unwrap();

        WorkerTaskStore::complete_task(
            data_dir,
            &created.task_id,
            "Quarterly brief saved.",
            TurnUsageSummary {
                input_tokens: 100,
                output_tokens: 40,
                cache_tokens: 0,
                total_tokens: 140,
                cost_usd: 0.001,
            },
        );

        // Reconnect poll recovery via after_seq
        let delta_tasks =
            WorkerTaskStore::list_tasks(data_dir, Some("conv-ledger-1"), seq_dispatched);
        assert_eq!(delta_tasks.len(), 1);
        let recovered_steps = delta_tasks[0]["steps"].as_array().unwrap();
        assert_eq!(recovered_steps.len(), 3); // followup_batched, tool_start, completed
        assert_eq!(recovered_steps[0]["kind"], "followup_batched");
        assert_eq!(recovered_steps[1]["seq"], step_tool.seq);
        assert_eq!(recovered_steps[2]["kind"], "completed");

        // RPC query and cancel verification on a second task
        let second = WorkerTaskStore::create_task(
            data_dir,
            "conv-ledger-1",
            "req-2",
            "Second Background Job",
            "Long analysis",
            "",
            "gpt-4o-mini",
            "gpt-4o",
        );
        let rpc_tasks = dispatch_runtime_rpc(
            data_dir,
            "app_jarvis_worker_tasks",
            &json!({ "conversationId": "conv-ledger-1", "afterSeq": 0 }),
        )
        .unwrap();
        assert_eq!(rpc_tasks.as_array().unwrap().len(), 2);

        let cancelled = dispatch_runtime_rpc(
            data_dir,
            "app_jarvis_worker_cancel",
            &json!({ "taskId": second.task_id }),
        )
        .unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        assert!(WorkerTaskStore::is_cancelled(data_dir, &second.task_id));
        assert!(
            WorkerTaskStore::active_task_for_conversation(data_dir, "conv-ledger-1").is_none()
        );
    }

    #[test]
    fn natural_routing_separates_chat_reversible_followups_and_confirmations() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path();
        let created = WorkerTaskStore::create_task(
            data_dir,
            "conv-nat-1",
            "req-nat-1",
            "L1 门头灯光模型调整",
            "修正 L1 门头灯箱尺寸与材质",
            "",
            "clerk",
            "maker",
        );
        assert!(created.delegation_id.as_deref().unwrap().starts_with("del-"));
        assert_eq!(created.revision, 1);

        // Unrelated question must stay in normal chat
        assert_eq!(
            classify_active_worker_message("今天下午两点有什么会议安排？", &created),
            FollowupRouteDecision::NormalChat
        );

        // Reversible clear follow-up matching the running task auto-enqueues
        assert_eq!(
            classify_active_worker_message("L1 门头灯箱改成冷白光，底边留 40 公分", &created),
            FollowupRouteDecision::AutoEnqueueReversible
        );

        // Ambiguous short token or irreversible command requires brief confirmation
        assert!(matches!(
            classify_active_worker_message("发吧", &created),
            FollowupRouteDecision::ConfirmRequired { .. }
        ));
        assert!(matches!(
            classify_active_worker_message("帮我直接发布上线", &created),
            FollowupRouteDecision::ConfirmRequired { .. }
        ));

        // Corrupt ledger is backed up rather than silently wiped on enqueue
        let store_file = data_dir.join(WORKER_TASKS_FILE);
        std::fs::write(&store_file, "{corrupt json").unwrap();
        assert_eq!(
            WorkerTaskStore::enqueue_followup(data_dir, &created.task_id, "m-1", "test"),
            Err("WORKER_LEDGER_CORRUPT")
        );
        let has_backup = std::fs::read_dir(data_dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt."));
        assert!(has_backup);
    }

    #[test]
    fn undo_and_startup_reconcile_prevent_stuck_or_lost_followups() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path();
        let created = WorkerTaskStore::create_task(
            data_dir,
            "conv-undo-1",
            "req-undo-1",
            "Demo Task",
            "Objective",
            "",
            "c",
            "m",
        );
        let (_, cnt) = WorkerTaskStore::enqueue_followup(
            data_dir,
            &created.task_id,
            "msg-undo-me",
            "补充尺寸",
        )
        .unwrap();
        assert_eq!(cnt, 1);
        assert!(WorkerTaskStore::undo_followup(data_dir, &created.task_id, "msg-undo-me").unwrap());
        assert!(WorkerTaskStore::get_task(data_dir, &created.task_id)
            .unwrap()
            .pending_followups
            .is_empty());

        // Simulate unconsumed follow-up on a terminal task recovered at startup
        WorkerTaskStore::enqueue_followup(
            data_dir,
            &created.task_id,
            "msg-stuck-1",
            "最后补一条要求",
        )
        .unwrap();
        WorkerTaskStore::complete_task(data_dir, &created.task_id, "Done", TurnUsageSummary::default());
        let recovered = WorkerTaskStore::reconcile_on_startup(data_dir);
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].2.len(), 1);
        assert_eq!(recovered[0].2[0].message_id, "msg-stuck-1");
        assert!(WorkerTaskStore::get_task(data_dir, &created.task_id)
            .unwrap()
            .pending_followups
            .is_empty());
    }
}
