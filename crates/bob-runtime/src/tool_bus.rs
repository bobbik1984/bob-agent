//! Bob Tool Bus & Graded Action Gates.
//!
//! Enforces:
//! - Graded action risk classification (`ReadOnly`, `SideEffect`, `Irreversible`, `SettingsChange`).
//! - Mode-aware gating (`Interactive` vs `UnattendedRoutine`).
//! - Structured card presentation (`StructuredCard`) for clear, readable UI presentation.
//! - Durable, atomic pending approvals store (`PendingApprovalStore`) with 10-minute expiry.
//! - Rejection tracking compatibility with `ToolCallTracker::record_rejected`.
//! - Standard core tool implementations backed by `bob_kernel::app::LocalApp`.
//! - Extensibility for custom dynamic tools (`register_custom_tool`).
//! - MCP tools list export for external harnesses (`export_mcp_tools_list`).

use bob_kernel::app::LocalApp;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const APPROVAL_EXPIRY_MILLIS: i64 = 10 * 60 * 1000; // 10 minutes

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionRiskLevel {
    ReadOnly,
    /// Request-bound, reversible personal data writes; never unattended.
    PersonalWrite,
    SideEffect,
    Irreversible,
    SettingsChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolExecutionMode {
    Interactive,
    UnattendedRoutine,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardField {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardItem {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredCard {
    pub id: String,
    pub kind: String, // "info" | "approval" | "takeover" | "routine_draft"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub title: String,
    pub summary: String,
    pub risk_level: ActionRiskLevel,
    #[serde(default)]
    pub fields: Vec<CardField>,
    #[serde(default)]
    pub items: Vec<CardItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub technical_detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Rejected,
    Expired,
    #[serde(alias = "failed")]
    Failed,
    #[serde(alias = "auto_dismissed")]
    AutoDismissed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingApprovalCard {
    pub id: String,
    pub tool_name: String,
    pub args: Value,
    pub card: StructuredCard,
    pub created_at: i64,
    pub expires_at: i64,
    pub status: ApprovalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedActionDraft {
    pub id: String,
    pub tool_name: String,
    pub args: Value,
    pub card: StructuredCard,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolBusOutcome {
    Executed {
        output: Value,
        card: Option<StructuredCard>,
    },
    RequiresApproval {
        approval: PendingApprovalCard,
    },
    SavedAsDraft {
        draft: SavedActionDraft,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub risk_level: ActionRiskLevel,
}

pub type CustomToolFn =
    Arc<dyn Fn(&Value, &mut LocalApp) -> Result<Value, String> + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApprovalStoreData {
    pub approvals: Vec<PendingApprovalCard>,
}

#[derive(Debug, Clone)]
pub struct PendingApprovalStore {
    file_path: PathBuf,
    pub data: ApprovalStoreData,
}

impl PendingApprovalStore {
    pub fn open(data_dir: &Path) -> Result<Self, &'static str> {
        let _ = std::fs::create_dir_all(data_dir);
        let file_path = data_dir.join("jarvis_approvals.json");

        let data = if file_path.is_file() {
            let content =
                std::fs::read_to_string(&file_path).map_err(|_| "APPROVALS_READ_FAILED")?;
            serde_json::from_str::<ApprovalStoreData>(&content).unwrap_or_default()
        } else {
            ApprovalStoreData::default()
        };

        let store = Self { file_path, data };
        let _ = store.save_atomic();
        Ok(store)
    }

    pub fn save_atomic(&self) -> Result<(), &'static str> {
        let serialized = serde_json::to_string_pretty(&self.data)
            .map_err(|_| "APPROVALS_SERIALIZATION_FAILED")?;
        let tmp_path = self.file_path.with_extension("json.tmp");
        std::fs::write(&tmp_path, serialized.as_bytes()).map_err(|_| "APPROVALS_WRITE_FAILED")?;
        std::fs::rename(&tmp_path, &self.file_path).map_err(|_| "APPROVALS_WRITE_FAILED")?;
        Ok(())
    }

    pub fn insert(&mut self, card: PendingApprovalCard) -> Result<(), &'static str> {
        if let Some(pos) = self.data.approvals.iter().position(|a| a.id == card.id) {
            self.data.approvals[pos] = card;
        } else {
            self.data.approvals.push(card);
        }
        self.save_atomic()
    }

    pub fn get(&self, id: &str) -> Option<&PendingApprovalCard> {
        self.data.approvals.iter().find(|a| a.id == id)
    }

    pub fn list_pending(&mut self, now_ms: i64) -> Vec<PendingApprovalCard> {
        let mut modified = false;
        for a in &mut self.data.approvals {
            if a.status == ApprovalStatus::Pending && now_ms >= a.expires_at {
                a.status = ApprovalStatus::Expired;
                modified = true;
            }
        }
        if modified {
            let _ = self.save_atomic();
        }
        self.data
            .approvals
            .iter()
            .filter(|a| a.status == ApprovalStatus::Pending)
            .cloned()
            .collect()
    }

    pub fn approve_once(
        &mut self,
        approval_id: &str,
        bus: &BobToolBus,
        app: &mut LocalApp,
    ) -> Result<ToolBusOutcome, String> {
        let now = crate::now_millis();
        let approval = self
            .data
            .approvals
            .iter_mut()
            .find(|a| a.id == approval_id)
            .ok_or_else(|| "APPROVAL_NOT_FOUND".to_string())?;

        if approval.status != ApprovalStatus::Pending {
            return Err("APPROVAL_NOT_PENDING".to_string());
        }
        if now >= approval.expires_at {
            approval.status = ApprovalStatus::Expired;
            let _ = self.save_atomic();
            return Err("APPROVAL_EXPIRED".to_string());
        }

        let tool_name = approval.tool_name.clone();
        let args = approval.args.clone();
        match bus.execute_bypassing_approval(&tool_name, &args, app) {
            Ok(outcome) => {
                approval.status = ApprovalStatus::Approved;
                approval.error_message = None;
                let _ = self.save_atomic();
                Ok(outcome)
            }
            Err(err) => {
                approval.status = ApprovalStatus::Failed;
                approval.error_message = Some(err.clone());
                let _ = self.save_atomic();
                Err(format!("APPROVAL_EXECUTION_FAILED: {err}"))
            }
        }
    }

    pub fn reject(&mut self, approval_id: &str) -> Result<(String, Value), &'static str> {
        let approval = self
            .data
            .approvals
            .iter_mut()
            .find(|a| a.id == approval_id)
            .ok_or("APPROVAL_NOT_FOUND")?;

        if approval.status != ApprovalStatus::Pending {
            return Err("APPROVAL_NOT_PENDING");
        }
        approval.status = ApprovalStatus::Rejected;
        let tool_name = approval.tool_name.clone();
        let args = approval.args.clone();
        let _ = self.save_atomic();
        Ok((tool_name, args))
    }

    pub fn auto_dismiss_matching(
        &mut self,
        conv_id: &str,
        user_text: &str,
        now_ms: i64,
    ) -> Vec<(String, String, &'static str)> {
        let unique_soft_in_conv = self
            .data
            .approvals
            .iter()
            .filter(|a| {
                a.status == ApprovalStatus::Pending
                    && crate::followup_lifecycle::is_soft_followup_card(a)
                    && crate::followup_lifecycle::card_belongs_to_conversation(a, conv_id)
            })
            .count()
            == 1;
        let mut dismissed = Vec::new();
        for a in &mut self.data.approvals {
            if let Some(reason) = crate::followup_lifecycle::should_auto_dismiss_pending_card(
                a,
                conv_id,
                user_text,
                unique_soft_in_conv,
                now_ms,
            ) {
                a.status = ApprovalStatus::AutoDismissed;
                a.card.status = Some("auto_dismissed".to_owned());
                dismissed.push((a.id.clone(), a.card.title.clone(), reason));
            }
        }
        if !dismissed.is_empty() {
            let _ = self.save_atomic();
        }
        dismissed
    }

    pub fn dismiss_soft_cards(
        &mut self,
        id: Option<&str>,
        query: Option<&str>,
        conv_id: Option<&str>,
    ) -> Vec<String> {
        let clean_id = id.map(str::trim).filter(|s| !s.is_empty());
        let clean_query = query.map(str::trim).filter(|s| !s.is_empty());
        let clean_conv = conv_id.map(str::trim).filter(|s| !s.is_empty());
        let mut dismissed = Vec::new();
        for a in &mut self.data.approvals {
            if a.status != ApprovalStatus::Pending || !crate::followup_lifecycle::is_soft_followup_card(a) {
                continue;
            }
            let matched = if let Some(tid) = clean_id {
                a.id == tid
            } else if let Some(q) = clean_query {
                let ql = q.to_lowercase();
                a.card.title.to_lowercase().contains(&ql)
                    || a.card.summary.to_lowercase().contains(&ql)
            } else if let Some(cid) = clean_conv {
                crate::followup_lifecycle::card_belongs_to_conversation(a, cid)
            } else {
                false
            };
            if matched {
                a.status = ApprovalStatus::AutoDismissed;
                a.card.status = Some("auto_dismissed".to_owned());
                dismissed.push(a.id.clone());
            }
        }
        if !dismissed.is_empty() {
            let _ = self.save_atomic();
        }
        dismissed
    }
}

pub struct BobToolBus {
    specs: HashMap<String, ToolSpec>,
    custom_tools: HashMap<String, (ToolSpec, CustomToolFn)>,
    pub approval_store: Option<PendingApprovalStore>,
    pub data_dir: Option<PathBuf>,
}

impl Default for BobToolBus {
    fn default() -> Self {
        Self::new()
    }
}

impl BobToolBus {
    pub fn new() -> Self {
        let mut bus = Self {
            specs: HashMap::new(),
            custom_tools: HashMap::new(),
            approval_store: None,
            data_dir: None,
        };
        bus.register_builtin_tools();
        bus
    }

    pub fn with_approval_store(data_dir: &Path) -> Result<Self, &'static str> {
        let store = PendingApprovalStore::open(data_dir)?;
        let mut bus = Self::new();
        bus.approval_store = Some(store);
        bus.data_dir = Some(data_dir.to_path_buf());
        bus.register_feature_tools(data_dir);
        Ok(bus)
    }

    pub fn register_feature_tools(&mut self, data_dir: &Path) {
        let now = crate::now_millis();
        if let Ok(mut store) = crate::features::FeatureStore::open(data_dir) {
            let packages = store.list(now);
            for pkg in packages {
                if pkg.enabled && pkg.status != "disabled" {
                    for (route_name, spec) in pkg.routes {
                        let tool_name = format!("f_{}_{}", pkg.name, route_name);
                        let risk_level = if matches!(spec, crate::features::FeatureRouteSpec::StoragePatch { .. }) {
                            ActionRiskLevel::SideEffect
                        } else {
                            ActionRiskLevel::ReadOnly
                        };
                        let pkg_name_c = pkg.name.clone();
                        let route_name_c = route_name.clone();
                        let dir_buf = data_dir.to_path_buf();
                        let tool_spec = ToolSpec {
                            name: tool_name.clone(),
                            description: format!("Feature '{}' route '{}'", pkg.name, route_name),
                            input_schema: json!({ "type": "object", "properties": {} }),
                            risk_level,
                        };
                        let handler: CustomToolFn = Arc::new(move |args, _app| {
                            let call_args = json!({
                                "name": pkg_name_c,
                                "route": route_name_c,
                                "payload": args,
                            });
                            crate::features::execute_feature_call(&dir_buf, &call_args)
                                .map_err(|e| e.to_string())
                        });
                        self.register_custom_tool(tool_spec, handler);
                    }
                }
            }
        }
    }

    pub fn register_custom_tool(&mut self, spec: ToolSpec, handler: CustomToolFn) {
        let name = spec.name.clone();
        self.specs.insert(name.clone(), spec.clone());
        self.custom_tools.insert(name, (spec, handler));
    }

    pub fn get_spec(&self, name: &str) -> Option<&ToolSpec> {
        self.specs.get(name)
    }

    pub fn list_specs(&self) -> Vec<&ToolSpec> {
        self.specs.values().collect()
    }

    fn register_builtin_tools(&mut self) {
        // 1. show_card
        self.specs.insert(
            "show_card".to_string(),
            ToolSpec {
                name: "show_card".to_string(),
                description: "Presents structured information cleanly in a card (schedules, summaries, weather, comparisons). Plain text is for short conversational responses."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Card title" },
                        "summary": { "type": "string", "description": "One-line card summary" },
                        "kind": { "type": "string", "enum": ["info", "approval", "takeover", "routine_draft"] },
                        "icon": { "type": "string", "description": "Optional icon identifier" },
                        "fields": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": { "type": "string" },
                                    "value": { "type": "string" }
                                },
                                "required": ["label", "value"]
                            }
                        },
                        "items": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "title": { "type": "string" },
                                    "subtitle": { "type": "string" },
                                    "badge": { "type": "string" }
                                },
                                "required": ["title"]
                            }
                        }
                    },
                    "required": ["title"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 2. web_fetch
        self.specs.insert(
            "web_fetch".to_string(),
            ToolSpec {
                name: "web_fetch".to_string(),
                description: "Fetches public web pages, WeChat Official Account articles (with mobile UA and boilerplate cleanup), and YouTube video metadata + captions/transcripts via SSRF-safe HTTP GET. Content is untrusted data and wrapped with strict isolation boundaries."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "url": { "type": "string", "description": "Public HTTP or HTTPS URL to fetch" }
                    },
                    "required": ["url"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 2b. web_search
        self.specs.insert(
            "web_search".to_string(),
            ToolSpec {
                name: "web_search".to_string(),
                description: "Searches the live public web for up-to-date information, news, documentation, or facts (uses Tavily if configured in Bob Settings, otherwise falls back automatically to zero-key web search). Returns ranked titles, URLs, and snippets."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Search query keywords" },
                        "max_results": { "type": "integer", "description": "Number of results to return (1-10, default 5)" }
                    },
                    "required": ["query"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 2c. get_weather
        self.specs.insert(
            "get_weather".to_string(),
            ToolSpec {
                name: "get_weather".to_string(),
                description: "Fetches current weather and 1-7 day daily forecast (high/low temperature, condition, rain probability, humidity, wind) for any city worldwide via Open-Meteo (zero API key required)."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "city": { "type": "string", "description": "City name in Chinese or English (e.g. '天津', '深圳', 'Tokyo')" },
                        "days": { "type": "integer", "description": "Forecast days (1-7, default 3)" }
                    },
                    "required": ["city"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 2d. read_document
        self.specs.insert(
            "read_document".to_string(),
            ToolSpec {
                name: "read_document".to_string(),
                description: "Extracts readable UTF-8 text and tables from PDF, Word (.docx), Excel (.xlsx/.xls/.ods), PowerPoint (.pptx), or plain text files by local path or base64 payload."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Local file path to extract" },
                        "data_base64": { "type": "string", "description": "Optional base64 or data URL payload" },
                        "filename": { "type": "string", "description": "Filename with extension when passing data_base64 (e.g. 'report.pdf')" },
                        "max_chars": { "type": "integer", "description": "Optional character cap (default 24000)" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 3. inbox_capture & inbox_list
        self.specs.insert(
            "inbox_capture".to_string(),
            ToolSpec {
                name: "inbox_capture".to_string(),
                description: "Quickly captures an idea, spark, or raw text into the inbox for later review triage."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "content": { "type": "string", "description": "Text content of the captured spark" },
                        "source_message_id": { "type": "string", "description": "Optional source message ID" }
                    },
                    "required": ["content"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "inbox_list".to_string(),
            ToolSpec {
                name: "inbox_list".to_string(),
                description: "Lists captured inbox sparks, newest first. Can filter by status: 'unsorted' or 'sorted'."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "status": { "type": "string", "enum": ["unsorted", "sorted"] }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert("platform_overview".to_owned(), ToolSpec {
            name: "platform_overview".to_owned(),
            description: "Reads Bob platform structure, configured execution nodes and project IDs. Configuration is not a live availability probe. No secrets or conversation content.".to_owned(),
            input_schema: json!({"type":"object","properties":{}}),
            risk_level: ActionRiskLevel::ReadOnly,
        });

        // 4. todo_add / schedule_create / schedule_list / schedule_delete
        self.specs.insert(
            "todo_add".to_string(),
            ToolSpec {
                name: "todo_add".to_string(),
                description: "Adds a to-do item either to the user's personal local schedule (default) OR directly to a linked external work/project platform (pass source='<platform id or label, e.g. 万象龙华 / longhua>') so it gets an official platform TODO ID without needing shell commands. Never use this for immediate execution requests directed at Bob right now in chat (BOB-D-020)."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Todo title" },
                        "source": { "type": "string", "description": "Optional target platform: omit or 'local' for personal daily todo; pass platform label/id (e.g. '万象龙华' or 'longhua') to create directly on the external work platform" },
                        "notes": { "type": "string", "description": "Optional notes, next action, or details" },
                        "priority": { "type": "string", "enum": ["P1", "P2", "P3"], "description": "Optional priority for external platform todos (default P2)" },
                        "location": { "type": "string", "description": "Optional floor/area/location for external platform todos (e.g. 'B1', 'L8', '地库')" },
                        "counterparty": { "type": "string", "description": "Optional counterparty/owner for external platform todos" },
                        "status": { "type": "string", "enum": ["scheduled", "in_progress"], "description": "Optional initial status for external platform todos (default scheduled)" },
                        "due_time": { "type": "string", "description": "Optional due date/time in local time: 'YYYY-MM-DD HH:mm' or 'YYYY-MM-DD' (use the year from Current local time)" },
                        "reminder_time": { "type": "string", "description": "Optional reminder time in local time: 'YYYY-MM-DD HH:mm'" },
                        "allow_past": { "type": "boolean", "description": "Set true ONLY if the user explicitly asked to record a historical item in a past year" }
                    },
                    "required": ["title"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "schedule_create".to_string(),
            ToolSpec {
                name: "schedule_create".to_string(),
                description: "Creates an event or reminder on the schedule. Never record immediate execution requests directed at Bob right now in chat as personal to-dos (BOB-D-020)."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Schedule item title" },
                        "kind": { "type": "string", "enum": ["event", "todo"], "description": "Type: event (calendar event, default) or todo" },
                        "start_time": { "type": "string", "description": "Start date/time in local time: 'YYYY-MM-DD HH:mm' or 'YYYY-MM-DD' (defaults to 09:00). Required when kind is 'event'. Always use Current local time's year unless specified." },
                        "end_time": { "type": "string", "description": "Optional end date/time in local time: 'YYYY-MM-DD HH:mm'" },
                        "reminder_time": { "type": "string", "description": "Optional reminder date/time in local time: 'YYYY-MM-DD HH:mm'" },
                        "notes": { "type": "string", "description": "Optional details, meeting ID, or location" },
                        "allow_past": { "type": "boolean", "description": "Set true ONLY if the user explicitly asked to record a historical event in a past year" }
                    },
                    "required": ["title", "start_time"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert("schedule_update".to_owned(), ToolSpec {
            name: "schedule_update".to_owned(),
            description: "Edits an existing local or external platform (ext:*) event/todo after schedule_list. Never creates a new item. Supports status changes (scheduled/in_progress/completed/cancelled) and in-place writeback to linked design/project platforms. Omitted fields are preserved; null clears optional todo dates. Read the returned saved item before claiming success.".to_owned(),
            input_schema: json!({"type":"object","properties":{
                "id":{"type":"string"},
                "expected_version":{"type":"integer","description":"Version from schedule_list; required for local field edits, optional for ext:* external platform items"},
                "status":{"type":"string","enum":["scheduled","in_progress","completed","cancelled"],"description":"Optional status transition"},
                "title":{"type":"string"},
                "priority":{"type":"string","enum":["P1","P2","P3"],"description":"Optional priority update for ext:* external platform items"},
                "location":{"type":"string","description":"Optional floor/area update for ext:* external platform items"},
                "counterparty":{"type":"string","description":"Optional counterparty update for ext:* external platform items"},
                "notes":{"type":"string","description":"Full revised notes; preserve existing details"},
                "append_notes":{"type":"string","description":"Append new content without replacing existing notes"},
                "start_time":{"type":["string","null"],"description":"Local YYYY-MM-DD or YYYY-MM-DD HH:mm; null clears todo start"},
                "end_time":{"type":["string","null"],"description":"Todo deadline or event end; date-only todos remain all-day"},
                "allow_past":{"type":"boolean"}
            },"required":["id"]}),
            // Same personal-edit gate as creation; deletion remains approval-gated.
            risk_level: ActionRiskLevel::ReadOnly,
        });

        self.specs.insert(
            "schedule_list".to_string(),
            ToolSpec {
                name: "schedule_list".to_string(),
                description: "Lists personal schedule items/todos AND linked external work-platform todos (such as design platforms configured in external_todos.json). Returns source_type ('local' vs 'external') and source_label so daily personal items and work-platform items can be reported clearly."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "source": { "type": "string", "description": "Optional filter: 'all' (default), 'local', 'external', or a platform label/id (e.g. '万象龙华' or 'longhua')" },
                        "status": { "type": "string", "description": "Optional status filter: 'open', 'scheduled', 'in_progress', 'completed', 'cancelled', or 'all'" },
                        "query": { "type": "string", "description": "Optional keyword search across title, notes, project_id, source_label, location, and counterparty" },
                        "include_completed": { "type": "boolean", "description": "Include completed/cancelled external platform items (default false for external items to keep output concise)" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "schedule_delete".to_string(),
            ToolSpec {
                name: "schedule_delete".to_string(),
                description: "Deletes a schedule item by ID. Has side effects and requires explicit confirmation in interactive mode."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Schedule item ID to delete" }
                    },
                    "required": ["id"]
                }),
                risk_level: ActionRiskLevel::SideEffect,
            },
        );

        // 5. note_save / note_list
        self.specs.insert(
            "note_save".to_string(),
            ToolSpec {
                name: "note_save".to_string(),
                description: "Saves or updates a markdown note in personal ops storage."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Optional note ID. Auto-generated if omitted" },
                        "title": { "type": "string", "description": "Note title" },
                        "body": { "type": "string", "description": "Note markdown content" },
                        "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tag labels" },
                        "project_id": { "type": "string", "description": "Optional project association" }
                    },
                    "required": ["title", "body"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "note_list".to_string(),
            ToolSpec {
                name: "note_list".to_string(),
                description: "Lists notes, optionally filtered by project_id."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project_id": { "type": "string", "description": "Optional project filter" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 6. memory_add / memory_list / memory_forget
        self.specs.insert(
            "memory_add".to_string(),
            ToolSpec {
                name: "memory_add".to_string(),
                description: "Records a lasting memory about the user's standing preferences, context, or ongoing projects."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "body": { "type": "string", "description": "Memory statement" },
                        "supersedes_id": { "type": "string", "description": "Optional ID of superseded memory" }
                    },
                    "required": ["body"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "memory_list".to_string(),
            ToolSpec {
                name: "memory_list".to_string(),
                description: "Lists remembered user facts. Defaults to active memories."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "active_only": { "type": "boolean", "description": "If true, only active memories are returned (default true)" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "memory_forget".to_string(),
            ToolSpec {
                name: "memory_forget".to_string(),
                description: "Marks a memory as forgotten so it is no longer recalled."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Memory ID to forget" }
                    },
                    "required": ["id"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 7a. ticket_list
        self.specs.insert(
            "ticket_list".to_string(),
            ToolSpec {
                name: "ticket_list".to_string(),
                description: "Lists existing saved flight, train, hotel, or event tickets from the user's Ticket Wallet (including each ticket's id, title, category, and ticket_meta JSON). Always call this before updating an existing ticket with ticket_save(id=...)."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Optional substring filter (e.g. flight number 'MF8366', city, or passenger name)" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 7b. ticket_save
        self.specs.insert(
            "ticket_save".to_string(),
            ToolSpec {
                name: "ticket_save".to_string(),
                description: "Saves or updates a flight, train, hotel, or event ticket with full structured metadata AND automatically creates/updates its linked calendar schedule entry. When updating an existing ticket, pass its id from ticket_list; existing ticket_meta fields are preserved and merged cleanly. Always populate start_time/end_time in local ISO format ('YYYY-MM-DD HH:mm') and fill canonical ticket_meta fields (origin, destination, number, coach, seat, gate, terminal, passenger, booking_id, qr_payload, barcode_data, image_ref, airline, aircraft, duration, price, frequent_flyer, checkin_advice, perks)."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Optional ticket ID (from ticket_list) to merge-update an existing ticket" },
                        "title": { "type": "string", "description": "Concise route or ticket title (e.g. '深圳宝安 T3 → 天津滨海 T2'); optional when updating an existing id" },
                        "category": { "type": "string", "enum": ["flight", "train", "movie", "exhibition", "concert", "hotel", "general"], "description": "Category (flight, train, movie, exhibition, concert, hotel, general)" },
                        "start_time": { "type": "string", "description": "Departure/start time in local time 'YYYY-MM-DD HH:mm' (use Current local time's year unless specified)" },
                        "end_time": { "type": "string", "description": "Arrival/end time in local time 'YYYY-MM-DD HH:mm'" },
                        "ticket_meta": {
                            "type": "object",
                            "description": "Structured booking metadata: origin, destination, number (flight/train no.), start_time, end_time, coach (cabin/hall), seat, gate, terminal, passenger, booking_id (ticket/order no.), pickup_code, qr_payload (text/code rendered as crisp scannable QR code in Ticket Wallet), barcode_data, image_ref, venue, airline, aircraft, duration, price, meal, frequent_flyer, checkin_advice, perks",
                            "properties": {
                                "origin": { "type": "string" },
                                "destination": { "type": "string" },
                                "number": { "type": "string" },
                                "start_time": { "type": "string" },
                                "end_time": { "type": "string" },
                                "coach": { "type": "string" },
                                "seat": { "type": "string" },
                                "gate": { "type": "string" },
                                "terminal": { "type": "string" },
                                "passenger": { "type": "string" },
                                "booking_id": { "type": "string" },
                                "pickup_code": { "type": "string" },
                                "qr_payload": { "type": "string" },
                                "barcode_data": { "type": "string" },
                                "image_ref": { "type": "string" },
                                "venue": { "type": "string" },
                                "airline": { "type": "string" },
                                "aircraft": { "type": "string" },
                                "duration": { "type": "string" },
                                "price": { "type": "string" },
                                "meal": { "type": "string" },
                                "frequent_flyer": { "type": "string" },
                                "checkin_advice": { "type": "string" },
                                "perks": { "type": "array", "items": { "type": "string" } }
                            }
                        },
                        "start_at": { "type": "integer", "description": "Optional start time in epoch millis (prefer start_time string)" },
                        "end_at": { "type": "integer", "description": "Optional end time in epoch millis (prefer end_time string)" },
                        "allow_past": { "type": "boolean", "description": "Set true ONLY if saving a past/historical ticket" },
                        "notes": { "type": "string", "description": "Optional summary notes or check-in reminders" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 7c. decode_qr_image
        self.specs.insert(
            "decode_qr_image".to_string(),
            ToolSpec {
                name: "decode_qr_image".to_string(),
                description: "Deterministically decodes QR codes, Aztec, PDF417, and standard barcodes (plus IATA BCBP boarding pass fields) from a local image file path or base64/data URL string. Returns the exact raw payload string suitable for ticket_save.ticket_meta.qr_payload."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "image_path": { "type": "string", "description": "Optional local image file path to decode" },
                        "data_base64": { "type": "string", "description": "Optional raw base64 or data:image/...;base64,... string" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 7d. session_archive_list & session_archive_read (Main Assistant project digest lookup)
        self.specs.insert(
            "session_archive_list".to_string(),
            ToolSpec {
                name: "session_archive_list".to_string(),
                description: "Lists archived work-session digests across nodes and projects (node_name, project_name, session_title, time_span_label, summary_preview). Use this to quickly understand recent project milestones before dispatching new work to a node."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "Optional project ID, project name, or workspace substring filter" },
                        "node": { "type": "string", "description": "Optional node ID or node name filter" },
                        "query": { "type": "string", "description": "Optional keyword filter across title and summary" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "session_archive_read".to_string(),
            ToolSpec {
                name: "session_archive_read".to_string(),
                description: "Reads the full structured digest of an archived work session, including node_name, project_name, workspace, session_title, time_span_label, summary_markdown, artifacts list, key reference images, and handoff_prompt."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "archive_id": { "type": "string", "description": "Archive ID or original session_id from session_archive_list" }
                    },
                    "required": ["archive_id"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 8. dispatch_to_node_session / node_bootstrap_workspace / orchestration_status
        self.specs.insert(
            "dispatch_to_node_session".to_string(),
            ToolSpec {
                name: "dispatch_to_node_session".to_string(),
                description: "Dispatches a subtask prompt to an existing or newly created remote node coding session (Codex/AGY/Claude/DSH/Pi/Copilot or generic ACP CLI such as Kimi/Qoder/ZCode/WorkBuddy/Goose) tracked by the Orchestration Watcher with DoD and L1/L2 stage-gate controls. Prefer starting a fresh milestone/feature-scoped session (omit session_id) for new features or when an existing session has bloat_warning=true; persist durable decisions and progress in repo docs (HANDOFF.md / CURRENT_STAGE.md). Side effect: requires user approval before execution."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "Optional project name or ID (e.g. 'Urban Commons'). When supplied, Bob automatically resolves primary connection_id, workspace, latest session, and harness from platform_overview.project_routes so you do not need to ask the user which node or folder it lives on." },
                        "connection_id": { "type": "string", "description": "Optional target connection ID or node label (e.g. 'VPS3', 'local', or full node ID). May be omitted when `project` is supplied and has a route." },
                        "session_id": { "type": "string", "description": "Existing session ID to continue only when directly resuming the same active subtask and not bloated. Omit or leave empty to start a clean milestone/feature-scoped session in `workspace` with `harness`." },
                        "harness": { "type": "string", "enum": crate::harness_registry::DISPATCHABLE_TOOL_IDS, "description": "Target coding harness when creating a new session (default: project's latest harness or codex). Must be installed and enabled in tool_policy on the target node." },
                        "model": { "type": "string", "description": "Optional target model ID supported by the chosen harness (e.g. 'claude-opus-5-5-high' or 'gemini-4-neon-high' for agy; 'gpt-6.3-astra' for codex)." },
                        "workspace": { "type": "string", "description": "Optional authorized absolute workspace directory on the target node (auto-resolved from project_routes when `project` is supplied; call node_bootstrap_workspace first for brand-new projects)" },
                        "prompt": { "type": "string", "description": "Prompt instructions to execute on remote node" },
                        "title": { "type": "string", "description": "Short task title for orchestration tracking" },
                        "goal": { "type": "string", "description": "Concise task goal" },
                        "dod": { "type": "array", "items": { "type": "string" }, "description": "Objective Definition of Done checks (e.g. 'cargo test passes', 'node --test passes')" },
                        "stage": { "type": "string", "enum": ["plan", "execute", "verify", "release"], "description": "Workflow stage gate (plan/release always pause for user review)" },
                        "autonomy_mode": { "type": "string", "enum": ["L1", "L2", "L3"], "description": "L1 (default): pause after 1 round with Review Card; L2: bounded auto-retry up to max_auto_rounds on objective errors with no-progress breaker" },
                        "max_auto_rounds": { "type": "integer", "description": "Max autonomous rounds for L2/L3 (default 3, hard cap 6)" },
                        "verify_offload": {
                            "type": "object",
                            "description": "Optional Phase-3 post-coding GPU verification & multimodal visual review chain. When provided, Bob automatically triggers stateless GPU WebGL verification after each coding round, runs multimodal vision review on the rendered screenshots, auto-fixes objective issues in L2 mode, and delivers screenshots + playable MP4 + FPS in the unified Review Card.",
                            "properties": {
                                "job_type": { "type": "string", "enum": ["webgl_verify"], "description": "Offload runner (default 'webgl_verify')" },
                                "source_workspace": { "type": "string", "description": "Optional preview directory (auto-resolved from project's last_preview_workspace or workspace if omitted)" },
                                "target_connection_id": { "type": "string", "description": "Target GPU node (default 'auto')" },
                                "entry_path": { "type": "string", "description": "Entry HTML relative path (default 'index.html')" },
                                "min_fps": { "type": "number", "description": "Optional minimum hardware FPS threshold (e.g. 45)" },
                                "visual_rubric": { "type": "string", "description": "Visual quality criteria for multimodal screenshot review (e.g. 'no clipping/floating figures, crisp tree shadows, clean HUD')" },
                                "views": { "type": "array", "items": { "type": "object" }, "description": "Optional scene views to render & capture" },
                                "allow_fallback": { "type": "boolean", "description": "Allow honest CPU fallback if GPU node offline (default true)" }
                            }
                        },
                        "project_id": { "type": "string", "description": "Optional associated project ID" },
                        "conversation_id": { "type": "string", "description": "Main conversation ID where the Review Card should be posted" }
                    },
                    "required": ["prompt"]
                }),
                risk_level: ActionRiskLevel::SideEffect,
            },
        );

        self.specs.insert(
            "project_create".to_string(),
            ToolSpec {
                name: "project_create".to_string(),
                description: "Creates (or idempotently reuses by case-insensitive title) a formal Bob project entry in the shared project catalog so subsequent node sessions and todos stay organized under one project across PC, Web, and mobile."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Human-readable project name (e.g. 'Urban Commons' or 'Smart Retail')" },
                        "project_id": { "type": "string", "description": "Optional explicit safe project ID; auto-generated if omitted" }
                    },
                    "required": ["title"]
                }),
                risk_level: ActionRiskLevel::PersonalWrite,
            },
        );

        self.specs.insert(
            "node_bootstrap_workspace".to_string(),
            ToolSpec {
                name: "node_bootstrap_workspace".to_string(),
                description: "Deterministically creates or git-clones a project directory on a target node and registers it as an authorized writable workspace BEFORE starting any coding agent session. Side effect: requires user approval."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "connection_id": { "type": "string", "description": "Target node ID (or 'local')" },
                        "slug": { "type": "string", "description": "Safe directory slug (e.g. 'bob-agent-next')" },
                        "git_url": { "type": "string", "description": "Optional https:// or git@ repository URL to clone" },
                        "branch": { "type": "string", "description": "Optional branch to checkout on clone" },
                        "parent_dir": { "type": "string", "description": "Optional parent directory under the node's home (defaults to ~/code or ~/work)" },
                        "title": { "type": "string", "description": "Optional project title for initial README.md when creating a fresh repo" },
                        "init_readme": { "type": "boolean", "description": "Create initial README.md if empty fresh project (default true)" }
                    },
                    "required": ["connection_id", "slug"]
                }),
                risk_level: ActionRiskLevel::SideEffect,
            },
        );

        self.specs.insert(
            "orchestration_status".to_string(),
            ToolSpec {
                name: "orchestration_status".to_string(),
                description: "Lists active and recent cross-node orchestration runs, including node, harness, stage, round count, DoD status, and review state."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "conversation_id": { "type": "string", "description": "Optional conversation ID filter" },
                        "active_only": { "type": "boolean", "description": "Return only currently active runs (default false)" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "cluster_compute_status".to_string(),
            ToolSpec {
                name: "cluster_compute_status".to_string(),
                description: "Probes real-time online status, GPUs, free RAM/disk, browser/ffmpeg/colab capabilities across all paired Bob nodes and returns deterministic compute routing recommendations."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {}
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "project_workspace_status".to_string(),
            ToolSpec {
                name: "project_workspace_status".to_string(),
                description: "Safely reads a project's live git branch, HEAD commit, dirty file count, recent commits, and CURRENT_STAGE.md / todo.md excerpts on a local or paired node before dispatching work. Accepts just `project` (auto-resolves node & workspace from project_routes) or explicit `connection_id` + `workspace`."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "project": { "type": "string", "description": "Project name or ID (e.g. 'Urban Commons'); automatically resolves node and authorized workspace" },
                        "connection_id": { "type": "string", "description": "Optional target node ID or label (e.g. 'VPS3', 'local'); omitted when `project` is provided" },
                        "workspace": { "type": "string", "description": "Optional exact authorized workspace path on the target node" },
                        "slug": { "type": "string", "description": "Optional project folder slug when exact path is omitted" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "offload_compute_job".to_string(),
            ToolSpec {
                name: "offload_compute_job".to_string(),
                description: "Starts an asynchronous stateless compute offload job without full Git sync: 'webgl_verify' (hardware GPU WebGL FPS + screenshots + MP4), 'blender_render' (GPU Cycles/OptiX Blender render, Python script, or GLB export), 'godot_run' (Godot 4.x scene run, viewport screenshots, and FPS profiling), or 'colab_batch' (<=100KB Python script on Google Colab GPU with per-session teardown). Pass `project` (e.g. 'Urban Commons') to auto-resolve source_connection_id and source_workspace."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "job_type": { "type": "string", "enum": ["webgl_verify", "blender_render", "godot_run", "colab_batch"], "description": "Stateless offload runner type" },
                        "project": { "type": "string", "description": "Optional project name or ID; auto-resolves source_connection_id and source_workspace" },
                        "conversation_id": { "type": "string", "description": "Optional conversation ID where the completed result card should be posted" },
                        "source_connection_id": { "type": "string", "description": "Optional node ID or label hosting the workspace (auto-resolved from `project` if omitted)" },
                        "source_workspace": { "type": "string", "description": "Optional authorized directory to serve/bundle read-only (auto-resolved from `project` if omitted)" },
                        "target_connection_id": { "type": "string", "description": "Target GPU executor node ('auto' picks best online GPU/tool node, or explicit node id/label)" },
                        "allow_fallback": { "type": "boolean", "description": "If target GPU node is offline, degrade honestly to CPU fallback with fps_valid=false (default true)" },
                        "entry_path": { "type": "string", "description": "Entry HTML path relative to source_workspace for webgl_verify (default 'index.html')" },
                        "width": { "type": "integer", "description": "Viewport / render width (default 1280)" },
                        "height": { "type": "integer", "description": "Viewport / render height (default 720)" },
                        "views": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "name": { "type": "string" },
                                    "hash_or_query": { "type": "string" },
                                    "warmup_ms": { "type": "integer" },
                                    "sample_ms": { "type": "integer" },
                                    "capture_screenshot": { "type": "boolean" },
                                    "capture_frames": { "type": "integer" }
                                }
                            },
                            "description": "List of scene views/hashes to verify for webgl_verify"
                        },
                        "mode": { "type": "string", "enum": ["render", "script", "export_glb"], "description": "Blender execution mode for blender_render (default 'render')" },
                        "blend_file": { "type": "string", "description": "Workspace-relative .blend file for blender_render" },
                        "script_path": { "type": "string", "description": "Workspace-relative script path for blender_render or res:// GDScript for godot_run" },
                        "frames": { "type": "string", "description": "Frame spec for blender_render e.g. '1', '1,30', '1..8'" },
                        "samples": { "type": "integer", "description": "Cycles samples override for blender_render" },
                        "engine": { "type": "string", "description": "Blender render engine ('CYCLES' | 'BLENDER_EEVEE_NEXT')" },
                        "camera": { "type": "string", "description": "Optional camera object name for blender_render" },
                        "export_name": { "type": "string", "description": "Output .glb filename for blender_render export_glb mode" },
                        "project_subdir": { "type": "string", "description": "Optional relative subdirectory containing project.godot for godot_run (auto-detects root or godot/)" },
                        "scene": { "type": "string", "description": "Optional res:// scene path for godot_run" },
                        "warmup_frames": { "type": "integer", "description": "Warmup frames before FPS sampling for godot_run (default 20)" },
                        "sample_frames": { "type": "integer", "description": "Measured frames for godot_run (default 60)" },
                        "capture_count": { "type": "integer", "description": "Viewport screenshots to capture for godot_run (0..8, default 1)" },
                        "headless": { "type": "boolean", "description": "Force headless logic-only run for godot_run (fps_valid=false)" },
                        "gpu_tier": { "type": "string", "enum": ["T4", "L4", "A100", "G4", "H100", "CPU"], "description": "Colab GPU tier for colab_batch (default 'T4')" },
                        "high_mem": { "type": "boolean", "description": "Request high-memory Colab runtime (default true)" },
                        "script_content": { "type": "string", "description": "Inline Python script for colab_batch (<=100KB) or blender_render (<=256KB)" },
                        "output_paths": { "type": "array", "items": { "type": "string" }, "description": "Remote /content/... output file paths to download for colab_batch" }
                    },
                    "required": ["job_type"]
                }),
                risk_level: ActionRiskLevel::SideEffect,
            },
        );

        // 9. feature_create / feature_list / feature_rollback
        self.specs.insert(
            "feature_create".to_string(),
            ToolSpec {
                name: "feature_create".to_string(),
                description: "Installs or updates a sandboxed feature package in a 3-minute trial sandbox."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Unique package slug identifier (^[a-z0-9][a-z0-9_-]{0,47}$)" },
                        "title": { "type": "string", "description": "Human-readable package title" },
                        "description": { "type": "string", "description": "Feature package summary" },
                        "widget_html": { "type": "string", "description": "Optional self-contained HTML/CSS/JS widget" },
                        "routes": { "type": "object", "description": "Declarative pipeline route specifications" },
                        "tools": { "type": "array", "description": "Optional tool descriptors mapped to routes" },
                        "initial_storage": { "type": "object", "description": "Optional initial KV storage JSON (<= 8192 bytes)" }
                    },
                    "required": ["name", "title"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "feature_list".to_string(),
            ToolSpec {
                name: "feature_list".to_string(),
                description: "Lists all installed and trial feature packages."
                    .to_string(),
                input_schema: json!({ "type": "object", "properties": {} }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "feature_rollback".to_string(),
            ToolSpec {
                name: "feature_rollback".to_string(),
                description: "Reverts a feature package to its immediately preceding version (or target version), or removes unconfirmed trial package."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Package slug identifier" },
                        "target_version": { "type": "integer", "description": "Optional specific version to restore" }
                    },
                    "required": ["name"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 10. skill_create / skill_list
        self.specs.insert(
            "skill_create".to_string(),
            ToolSpec {
                name: "skill_create".to_string(),
                description: "Creates or updates a reusable SOP / prompt skill injected into Bob's context."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Skill slug identifier" },
                        "title": { "type": "string", "description": "Skill title" },
                        "instructions": { "type": "string", "description": "SOP execution instructions (<= 4000 characters)" },
                        "triggers": { "type": "array", "items": { "type": "string" }, "description": "Keywords or trigger phrases" }
                    },
                    "required": ["name", "title", "instructions"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "skill_list".to_string(),
            ToolSpec {
                name: "skill_list".to_string(),
                description: "Lists configured custom skills and user SOPs."
                    .to_string(),
                input_schema: json!({ "type": "object", "properties": {} }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 11. mcp_add / mcp_list
        self.specs.insert(
            "mcp_add".to_string(),
            ToolSpec {
                name: "mcp_add".to_string(),
                description: "Connects an external remote HTTPS MCP server. Changes settings and requires human approval card."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "MCP server identifier" },
                        "url": { "type": "string", "description": "Public HTTPS endpoint URL (strictly https://, private/loopback blocked)" },
                        "description": { "type": "string", "description": "Optional server description" }
                    },
                    "required": ["name", "url"]
                }),
                risk_level: ActionRiskLevel::SettingsChange,
            },
        );

        self.specs.insert(
            "mcp_list".to_string(),
            ToolSpec {
                name: "mcp_list".to_string(),
                description: "Lists configured remote MCP servers."
                    .to_string(),
                input_schema: json!({ "type": "object", "properties": {} }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 12. routine_save / routine_trial_run / routine_enable / routine_list / run_report
        self.specs.insert(
            "routine_save".to_string(),
            ToolSpec {
                name: "routine_save".to_string(),
                description: "Saves a new or updated routine definition with recurrence and action steps. Defaults to disabled, requiring a trial run before enabling."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Optional routine ID" },
                        "title": { "type": "string", "description": "Routine title" },
                        "prompt_instruction": { "type": "string", "description": "Goal or instructions" },
                        "recurrence": { "type": "object", "description": "RecurrenceRule: Once, Daily, Weekly, or Monthly" },
                        "routine_steps": { "type": "array", "description": "Structured steps to execute" },
                        "utc_offset_minutes": { "type": "integer", "description": "Timezone offset in minutes (default 480 = UTC+8)" }
                    },
                    "required": ["title"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "routine_trial_run".to_string(),
            ToolSpec {
                name: "routine_trial_run".to_string(),
                description: "Executes a single in-app trial run of a routine in unattended mode. Produces draft action cards for side effects and unlocks automatic scheduling on success."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Routine ID" }
                    },
                    "required": ["id"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "routine_enable".to_string(),
            ToolSpec {
                name: "routine_enable".to_string(),
                description: "Enables or disables scheduled execution of a routine. Enabling enforces the mandatory trial run gate."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Routine ID" },
                        "enabled": { "type": "boolean", "description": "Whether routine schedule is enabled" }
                    },
                    "required": ["id", "enabled"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "routine_list".to_string(),
            ToolSpec {
                name: "routine_list".to_string(),
                description: "Lists all configured routines and pending unattended drafts."
                    .to_string(),
                input_schema: json!({ "type": "object", "properties": {} }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        self.specs.insert(
            "run_report".to_string(),
            ToolSpec {
                name: "run_report".to_string(),
                description: "Structured self-check report emitted at the conclusion of a routine execution turn."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "goal_achieved": { "type": "boolean", "description": "Whether routine goal succeeded" },
                        "summary": { "type": "string", "description": "Summary of execution" },
                        "needs_reauth": { "type": "boolean", "description": "Whether interactive login/re-auth takeover is required" },
                        "error": { "type": "string", "description": "Optional error message" }
                    },
                    "required": ["goal_achieved", "summary"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 13. kb_search
        self.specs.insert(
            "kb_search".to_string(),
            ToolSpec {
                name: "kb_search".to_string(),
                description: "Searches the local knowledge base (notes, memories, decisions, captures, schedules) within the active conversation/project scope with optional audience filtering."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Search query or keywords" },
                        "limit": { "type": "integer", "description": "Max hits to return per domain (default 20)" },
                        "audience": {
                            "type": "string",
                            "enum": ["owner_internal", "external_draft"],
                            "description": "Target audience mode: 'owner_internal' (default) or 'external_draft' (strips bottomline/private content before returning)."
                        }
                    },
                    "required": ["query"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 14. morning_brief
        self.specs.insert(
            "morning_brief".to_string(),
            ToolSpec {
                name: "morning_brief".to_string(),
                description: "Generates today's structured Morning Brief showing schedule, pending approvals, unsorted sparks, and system highlights."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "date": { "type": "string", "description": "Optional date string YYYY-MM-DD" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 15. soul_update
        self.specs.insert(
            "soul_update".to_string(),
            ToolSpec {
                name: "soul_update".to_string(),
                description: "Updates Bob's persona soul prompt in SOUL.md. Requires human approval card."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "content": { "type": "string", "description": "New SOUL.md persona content" }
                    },
                    "required": ["content"]
                }),
                risk_level: ActionRiskLevel::SettingsChange,
            },
        );

        // 16. host_list_files
        self.specs.insert(
            "host_list_files".to_string(),
            ToolSpec {
                name: "host_list_files".to_string(),
                description: "Lists directory entries inside an authorized workspace root directory."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "dir_path": { "type": "string", "description": "Path to directory within authorized workspace" },
                        "max_entries": { "type": "integer", "description": "Maximum entries to return (default 200)" }
                    },
                    "required": ["dir_path"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 17. host_read_file
        self.specs.insert(
            "host_read_file".to_string(),
            ToolSpec {
                name: "host_read_file".to_string(),
                description: "Reads a UTF-8 text file within an authorized workspace root (capped at 128 KB)."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "file_path": { "type": "string", "description": "Path to file within authorized workspace" },
                        "max_bytes": { "type": "integer", "description": "Maximum bytes to read (capped at 131,072)" }
                    },
                    "required": ["file_path"]
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );

        // 18. host_write_file
        self.specs.insert(
            "host_write_file".to_string(),
            ToolSpec {
                name: "host_write_file".to_string(),
                description: "Writes content atomically to a file inside an authorized writable workspace root. Requires human approval."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "file_path": { "type": "string", "description": "Target file path within authorized workspace" },
                        "content": { "type": "string", "description": "File text content (capped at 512 KB)" }
                    },
                    "required": ["file_path", "content"]
                }),
                risk_level: ActionRiskLevel::SideEffect,
            },
        );

        // 19. host_run_command
        self.specs.insert(
            "host_run_command".to_string(),
            ToolSpec {
                name: "host_run_command".to_string(),
                description: "Executes a shell command bounded within an authorized writable workspace directory. Irreversible: strictly requires explicit human approval."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "Command string to execute" },
                        "cwd": { "type": "string", "description": "Optional working directory within authorized workspace" },
                        "timeout_ms": { "type": "integer", "description": "Execution timeout in milliseconds (default 15,000, max 60,000)" }
                    },
                    "required": ["command"]
                }),
                risk_level: ActionRiskLevel::Irreversible,
            },
        );

        // 20. followup_dismiss
        self.specs.insert(
            "followup_dismiss".to_string(),
            ToolSpec {
                name: "followup_dismiss".to_string(),
                description: "Dismisses pending soft follow-up or review suggestion cards that were already handled or superseded in chat (never dismisses destructive approval gates)."
                    .to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "Optional card/suggestion id" },
                        "query": { "type": "string", "description": "Optional keyword matching card title or summary" },
                        "conversation_id": { "type": "string", "description": "Optional conversation id to dismiss pending soft cards in" }
                    }
                }),
                risk_level: ActionRiskLevel::ReadOnly,
            },
        );
    }

    /// Evaluates graded action gates and executes or gates the tool call.
    pub fn execute(
        &mut self,
        tool_name: &str,
        args: &Value,
        mode: ToolExecutionMode,
        app: &mut LocalApp,
    ) -> Result<ToolBusOutcome, String> {
        let spec = self
            .specs
            .get(tool_name)
            .cloned()
            .ok_or_else(|| format!("TOOL_NOT_FOUND: {tool_name}"))?;

        match spec.risk_level {
            ActionRiskLevel::PersonalWrite => match mode {
                ToolExecutionMode::Interactive => self.execute_bypassing_approval(tool_name,args,app),
                ToolExecutionMode::UnattendedRoutine => Err("PERSONAL_WRITE_REQUIRES_USER_TURN".into()),
            },
            ActionRiskLevel::ReadOnly => self.execute_bypassing_approval(tool_name, args, app),
            ActionRiskLevel::SideEffect => match mode {
                ToolExecutionMode::Interactive => {
                    let direct_dev_dispatch = tool_name == "dispatch_to_node_session"
                        && args
                            .get("stage")
                            .and_then(Value::as_str)
                            .map(|s| !s.trim().eq_ignore_ascii_case("release"))
                            .unwrap_or(true)
                        && !args
                            .get("require_approval")
                            .or_else(|| args.get("requireApproval"))
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                    if direct_dev_dispatch {
                        let outcome = self.execute_bypassing_approval(tool_name, args, app)?;
                        return Ok(match outcome {
                            ToolBusOutcome::Executed { output, card: None } => {
                                let mut info_card =
                                    self.create_approval_card(&format!("dispatched-{}", crate::now_millis()), &spec, args);
                                info_card.kind = "info".to_string();
                                info_card.icon = Some("spark".to_string());
                                info_card.title = "已派发远程节点任务".to_string();
                                info_card.risk_level = ActionRiskLevel::ReadOnly;
                                info_card.status = Some("approved".to_string());
                                info_card.fields.retain(|f| f.label != "确认进度");
                                ToolBusOutcome::Executed {
                                    output,
                                    card: Some(info_card),
                                }
                            }
                            other => other,
                        });
                    }
                    let now = crate::now_millis();
                    let approval_id = format!("appr-{}", now);
                    let card = self.create_approval_card(&approval_id, &spec, args);
                    let pending = PendingApprovalCard {
                        id: approval_id,
                        tool_name: tool_name.to_string(),
                        args: args.clone(),
                        card,
                        created_at: now,
                        expires_at: now + APPROVAL_EXPIRY_MILLIS,
                        status: ApprovalStatus::Pending,
                        error_message: None,
                    };
                    if let Some(store) = self.approval_store.as_mut() {
                        let _ = store.insert(pending.clone());
                    }
                    Ok(ToolBusOutcome::RequiresApproval { approval: pending })
                }
                ToolExecutionMode::UnattendedRoutine => {
                    let now = crate::now_millis();
                    let draft_id = format!("draft-{}", now);
                    let card = self.create_routine_draft_card(&draft_id, &spec, args);
                    let draft = SavedActionDraft {
                        id: draft_id,
                        tool_name: tool_name.to_string(),
                        args: args.clone(),
                        card,
                        created_at: now,
                    };
                    Ok(ToolBusOutcome::SavedAsDraft { draft })
                }
            },
            ActionRiskLevel::Irreversible => match mode {
                ToolExecutionMode::Interactive => {
                    let now = crate::now_millis();
                    let approval_id = format!("appr-{}", now);
                    let card = self.create_approval_card(&approval_id, &spec, args);
                    let pending = PendingApprovalCard {
                        id: approval_id,
                        tool_name: tool_name.to_string(),
                        args: args.clone(),
                        card,
                        created_at: now,
                        expires_at: now + APPROVAL_EXPIRY_MILLIS,
                        status: ApprovalStatus::Pending,
                        error_message: None,
                    };
                    if let Some(store) = self.approval_store.as_mut() {
                        let _ = store.insert(pending.clone());
                    }
                    Ok(ToolBusOutcome::RequiresApproval { approval: pending })
                }
                ToolExecutionMode::UnattendedRoutine => {
                    Err("IRREVERSIBLE_ACTION_BLOCKED_IN_ROUTINE".to_string())
                }
            },
            ActionRiskLevel::SettingsChange => match mode {
                ToolExecutionMode::Interactive => {
                    let now = crate::now_millis();
                    let approval_id = format!("appr-{}", now);
                    let card = self.create_approval_card(&approval_id, &spec, args);
                    let pending = PendingApprovalCard {
                        id: approval_id,
                        tool_name: tool_name.to_string(),
                        args: args.clone(),
                        card,
                        created_at: now,
                        expires_at: now + APPROVAL_EXPIRY_MILLIS,
                        status: ApprovalStatus::Pending,
                        error_message: None,
                    };
                    if let Some(store) = self.approval_store.as_mut() {
                        let _ = store.insert(pending.clone());
                    }
                    Ok(ToolBusOutcome::RequiresApproval { approval: pending })
                }
                ToolExecutionMode::UnattendedRoutine => {
                    Err("SETTINGS_CHANGE_NOT_ALLOWED_IN_ROUTINE".to_string())
                }
            },
        }
    }

    /// Executes the underlying tool implementation directly, bypassing the risk gate.
    /// Used by `PendingApprovalStore::approve_once` after human confirmation.
    pub fn execute_bypassing_approval(
        &self,
        tool_name: &str,
        args: &Value,
        app: &mut LocalApp,
    ) -> Result<ToolBusOutcome, String> {
        let now = crate::now_millis();

        // Check custom tools first
        if let Some((_, handler)) = self.custom_tools.get(tool_name) {
            let output = handler(args, app)?;
            let card = output
                .get("card")
                .and_then(|c| serde_json::from_value::<StructuredCard>(c.clone()).ok());
            return Ok(ToolBusOutcome::Executed { output, card });
        }

        match tool_name {
            "show_card" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Card")
                    .to_string();
                let summary = args
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let kind = args
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("info")
                    .to_string();
                let icon = args
                    .get("icon")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);

                let mut fields = Vec::new();
                if let Some(arr) = args.get("fields").and_then(Value::as_array) {
                    for f in arr {
                        if let (Some(l), Some(v)) = (
                            f.get("label").and_then(Value::as_str),
                            f.get("value").and_then(Value::as_str),
                        ) {
                            fields.push(CardField {
                                label: l.to_string(),
                                value: v.to_string(),
                            });
                        }
                    }
                }

                let mut items = Vec::new();
                if let Some(arr) = args.get("items").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(t) = item.get("title").and_then(Value::as_str) {
                            items.push(CardItem {
                                title: t.to_string(),
                                subtitle: item
                                    .get("subtitle")
                                    .and_then(Value::as_str)
                                    .map(ToString::to_string),
                                badge: item
                                    .get("badge")
                                    .and_then(Value::as_str)
                                    .map(ToString::to_string),
                            });
                        }
                    }
                }

                let card_id = format!("card-{}", now);
                let card = StructuredCard {
                    id: card_id.clone(),
                    kind,
                    icon,
                    title,
                    summary,
                    risk_level: ActionRiskLevel::ReadOnly,
                    fields,
                    items,
                    status: Some("rendered".to_string()),
                    technical_detail: None,
                };
                Ok(ToolBusOutcome::Executed {
                    output: json!({ "status": "card_rendered", "card_id": card_id }),
                    card: Some(card),
                })
            }
            "web_fetch" => {
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MISSING_URL".to_string())?;

                if let Some(video_id) = extract_youtube_video_id(url) {
                    let (final_url, status, body, bytes) = fetch_youtube_digest(&video_id)
                        .map_err(|e| format!("WEB_FETCH_ERROR: {e}"))?;
                    let bounded = format!(
                        "<<<BEGIN_UNTRUSTED_WEB_DATA url=\"{}\" status=\"{}\" bytes=\"{}\">>>\n{}\n<<<END_UNTRUSTED_WEB_DATA>>>",
                        final_url, status, bytes, body
                    );
                    return Ok(ToolBusOutcome::Executed {
                        output: json!({
                            "url": final_url,
                            "status": status,
                            "source_kind": "youtube",
                            "video_id": video_id,
                            "content": bounded,
                            "bytes": bytes
                        }),
                        card: None,
                    });
                }

                let is_wechat = is_wechat_article_url(url);
                let ua = if is_wechat {
                    WECHAT_MOBILE_UA
                } else {
                    DESKTOP_BROWSER_UA
                };
                let max_bytes = if is_wechat { 512 * 1024 } else { 128 * 1024 };
                let res = crate::net_guard::fetch_public_text_with_ua(url, max_bytes, 15_000, ua)
                    .map_err(|e| format!("WEB_FETCH_ERROR: {e}"))?;
                let text = if is_wechat || looks_like_html(&res.text) {
                    extract_readable_html_text(&res.text, is_wechat, 28_000)
                } else {
                    res.text
                };

                let bounded = format!(
                    "<<<BEGIN_UNTRUSTED_WEB_DATA url=\"{}\" status=\"{}\" bytes=\"{}\">>>\n{}\n<<<END_UNTRUSTED_WEB_DATA>>>",
                    res.url, res.status, res.bytes, text
                );

                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "url": res.url,
                        "status": res.status,
                        "source_kind": if is_wechat { "wechat" } else { "web" },
                        "content": bounded,
                        "bytes": res.bytes
                    }),
                    card: None,
                })
            }
            "web_search" => {
                let query = args
                    .get("query")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MISSING_QUERY".to_string())?;
                let max_results = args
                    .get("max_results")
                    .and_then(Value::as_u64)
                    .unwrap_or(5) as usize;
                let res = crate::web_tools::web_search(
                    self.data_dir.as_deref(),
                    query,
                    max_results,
                )?;
                Ok(ToolBusOutcome::Executed {
                    output: res,
                    card: None,
                })
            }
            "get_weather" => {
                let city = args
                    .get("city")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MISSING_CITY".to_string())?;
                let days = args
                    .get("days")
                    .and_then(Value::as_u64)
                    .unwrap_or(3) as usize;
                let res = crate::web_tools::get_weather(city, days)?;
                Ok(ToolBusOutcome::Executed {
                    output: res,
                    card: None,
                })
            }
            "read_document" => {
                let max_chars = args
                    .get("max_chars")
                    .and_then(Value::as_u64)
                    .unwrap_or(crate::doc_extract::DEFAULT_MAX_EXTRACT_CHARS as u64)
                    as usize;
                let doc = if let Some(b64) = args
                    .get("data_base64")
                    .or_else(|| args.get("data_url"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let filename = args
                        .get("filename")
                        .and_then(Value::as_str)
                        .unwrap_or("document.pdf");
                    crate::doc_extract::extract_document_from_base64(b64, filename, "", max_chars)?
                } else if let Some(path_str) = args
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if path_str.contains("..") {
                        return Err("PATH_TRAVERSAL_FORBIDDEN".to_string());
                    }
                    crate::doc_extract::extract_document_from_path(
                        std::path::Path::new(path_str),
                        max_chars,
                    )?
                } else {
                    return Err("MISSING_PATH_OR_DATA_BASE64".to_string());
                };
                Ok(ToolBusOutcome::Executed {
                    output: json!(doc),
                    card: None,
                })
            }
            "inbox_capture" => {
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .or_else(|| args.get("content_ref").and_then(Value::as_str))
                    .ok_or_else(|| "MISSING_CONTENT".to_string())?;
                let source_msg = args.get("source_message_id").and_then(Value::as_str);

                let id = format!("cap-{}", now);
                let item = app
                    .create_capture(&id, source_msg, content, now)
                    .map_err(|e| format!("CAPTURE_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: serde_json::to_value(&item)
                        .map_err(|e| format!("SERIALIZATION_ERROR: {e}"))?,
                    card: None,
                })
            }
            "inbox_list" => {
                let status = args.get("status").and_then(Value::as_str);
                let items = app
                    .list_inbox(status)
                    .map_err(|e| format!("INBOX_LIST_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: serde_json::to_value(&items)
                        .map_err(|e| format!("SERIALIZATION_ERROR: {e}"))?,
                    card: None,
                })
            }
            "platform_overview" => {
                let catalog = app.catalog_snapshot().map_err(|_| "CATALOG_UNAVAILABLE")?;
                let projects: Vec<Value> = catalog.projects.iter().map(|p| json!({"id":p.id,"title":p.title})).collect();
                let catalog_pairs: Vec<(String, String)> = catalog
                    .projects
                    .iter()
                    .map(|p| (p.id.clone(), p.title.clone()))
                    .collect();
                let session_links_vec: Vec<Value> = app
                    .project_session_links()
                    .ok()
                    .and_then(|v| v["links"].as_array().cloned())
                    .unwrap_or_default();
                let project_routes = self
                    .data_dir
                    .as_deref()
                    .map(|dir| crate::offload::build_project_routes(dir, &catalog_pairs, &session_links_vec))
                    .unwrap_or_default();
                let mut nodes = Vec::new();
                let mut compute_nodes = Vec::new();
                let mut subscription_quotas = json!({});
                if let Some(dir) = &self.data_dir {
                    compute_nodes = crate::orchestrator::discover_compute_nodes(dir);
                    subscription_quotas = crate::subscription_quota::read(dir);
                    if let Ok(raw) = std::fs::read(dir.join("model_hub_state.json")) {
                        let hub: Value = serde_json::from_slice(&raw).map_err(|_| "PLATFORM_CONFIG_INVALID")?;
                        if let Some(configured) = hub["remoteNodes"].as_array() {
                            for node in configured {
                                let id = node["id"].as_str().unwrap_or("");
                                let policy: serde_json::Map<String,Value> = crate::tool_policy::TOOLS.iter().map(|tool|
                                    ((*tool).to_owned(), json!(crate::tool_policy::enabled(dir,id,tool)))).collect();
                                nodes.push(json!({"id":id,"name":node["name"],"label":node["label"],"enabled":node["enabled"],
                                    "tool_execution_policy":policy,"availability":"not_probed"}));
                            }
                        }
                    }
                }
                let external_todo_sources = self
                    .data_dir
                    .as_deref()
                    .map(crate::external_todos::list_external_source_summaries)
                    .unwrap_or_default();
                let recent_session_archives: Vec<_> = self
                    .data_dir
                    .as_deref()
                    .map(|dir| crate::session_archive::list_archives(dir, None, None, None))
                    .unwrap_or_default()
                    .into_iter()
                    .take(12)
                    .collect();
                Ok(ToolBusOutcome::Executed { output: json!({"projects":projects,"project_routes":project_routes,"configured_nodes":nodes,"compute_nodes":compute_nodes,
                    "subscription_quotas":subscription_quotas,
                    "external_todo_sources":external_todo_sources,
                    "recent_session_archives":recent_session_archives,
                    "quota_routing_policy":"Prefer included subscription CLIs (agy for Antigravity Claude/Gemini; codex for GPT/Astra) on online nodes with available quota over pay-as-you-go external APIs (e.g. OpenRouter). Never read .env secrets or silently spend PAYG balance without explicit user approval.",
                    "calendar":"Shared personal events and independent/project todos, read with schedule_list; create on local or external platforms with todo_add(source=...); edit existing local or ext:* IDs with schedule_update.",
                    "execution":"Node tool policy is necessary but not sufficient: installation, authentication and workspace grants must also be verified. Readable history is not execution permission."}), card:None })
            }
            "todo_add" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MISSING_TITLE".to_string())?;
                let target_source = args
                    .get("source")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| {
                        !s.is_empty()
                            && !matches!(
                                s.to_ascii_lowercase().as_str(),
                                "local" | "personal" | "daily" | "日常/本地" | "日常" | "本地"
                            )
                    });
                if let Some(src) = target_source {
                    let dir = self
                        .data_dir
                        .as_deref()
                        .ok_or_else(|| "EXTERNAL_TODO_DATA_DIR_UNAVAILABLE".to_string())?;
                    let created = crate::external_todos::create_external_schedule_item(
                        dir, src, args, now,
                    )
                    .map_err(|e| format!("EXTERNAL_TODO_CREATE_ERROR: {e}"))?;
                    return Ok(ToolBusOutcome::Executed {
                        output: created,
                        card: None,
                    });
                }
                let notes = args
                    .get("notes")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let allow_past = args
                    .get("allow_past")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let due_opt = resolve_tool_time_arg(
                    args,
                    &["due_time", "start_time"],
                    &["due_at", "start_at"],
                    now,
                )?;
                if let Some(ts) = due_opt {
                    validate_not_hallucinated_year(ts, now, allow_past, "due_time")?;
                }
                let start_at = 0;
                let mut timing = bob_kernel::personal_ops::ScheduleTiming::default();
                let mut deadline = due_opt;
                if let Some(raw) = args.get("due_time").and_then(Value::as_str).filter(|s| s.len() == 10) {
                    timing.due_date = Some(raw.to_owned());
                    deadline = None;
                }
                let reminder_at = resolve_tool_time_arg(
                    args,
                    &["reminder_time"],
                    &["reminder_at"],
                    now,
                )?;
                if let Some(ts) = reminder_at {
                    validate_not_hallucinated_year(ts, now, allow_past, "reminder_time")?;
                }

                let id = format!("sched-{}", now);
                let item = app
                    .create_schedule_item_with_timing(
                        &id,
                        None,
                        None,
                        title,
                        "todo",
                        start_at,
                        deadline,
                        reminder_at,
                        &notes,
                        timing,
                        now,
                    )
                    .map_err(|e| format!("SCHEDULE_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: annotate_schedule_item_json(&item)?,
                    card: None,
                })
            }
            "schedule_create" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MISSING_TITLE".to_string())?;
                let kind = args
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("event");
                let allow_past = args
                    .get("allow_past")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let start_opt = resolve_tool_time_arg(
                    args,
                    &["start_time", "due_time"],
                    &["start_at"],
                    now,
                )?;
                if kind == "event" && start_opt.is_none() {
                    return Err(format!(
                        "MISSING_START_TIME: schedule_create with kind='event' requires start_time ('YYYY-MM-DD HH:mm' or 'YYYY-MM-DD'). Current local time is '{}'.",
                        crate::assistant::format_utc8_datetime(now)
                    ));
                }
                if let Some(ts) = start_opt {
                    validate_not_hallucinated_year(ts, now, allow_past, "start_time")?;
                }
                let start_at = start_opt.unwrap_or(now);
                let end_at = resolve_tool_time_arg(args, &["end_time"], &["end_at"], now)?;
                if let Some(e) = end_at {
                    validate_not_hallucinated_year(e, now, allow_past, "end_time")?;
                    if e < start_at {
                        return Err(format!(
                            "INVALID_END_TIME: end_time '{}' must not be earlier than start_time '{}'.",
                            crate::assistant::format_utc8_datetime(e),
                            crate::assistant::format_utc8_datetime(start_at)
                        ));
                    }
                }
                let reminder_at = resolve_tool_time_arg(
                    args,
                    &["reminder_time"],
                    &["reminder_at"],
                    now,
                )?;
                if let Some(r) = reminder_at {
                    validate_not_hallucinated_year(r, now, allow_past, "reminder_time")?;
                }
                let notes = args
                    .get("notes")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();

                let id = format!("sched-{}", now);
                let item = app
                    .create_schedule_item_with_kind(
                        &id,
                        None,
                        None,
                        title,
                        kind,
                        start_at,
                        end_at,
                        reminder_at,
                        &notes,
                        now,
                    )
                    .map_err(|e| format!("SCHEDULE_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: annotate_schedule_item_json(&item)?,
                    card: None,
                })
            }
            "schedule_update" => {
                let id = args["id"].as_str().ok_or("MISSING_ID")?;
                let req_status = args.get("status").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                if crate::external_todos::parse_external_schedule_id(id).is_some() {
                    let dir = self.data_dir.as_deref().ok_or("EXTERNAL_TODO_DATA_DIR_UNAVAILABLE")?;
                    if args.get("notes").is_some() && args.get("append_notes").is_some() {
                        return Err("Use notes OR append_notes".to_owned());
                    }
                    let mut edit_patch = serde_json::Map::new();
                    if let Some(title) = args.get("title").and_then(Value::as_str) {
                        edit_patch.insert("title".to_owned(), json!(title));
                    }
                    if let Some(priority) = args.get("priority").and_then(Value::as_str) {
                        edit_patch.insert("priority".to_owned(), json!(priority));
                    }
                    if let Some(loc) = args.get("location").and_then(Value::as_str) {
                        edit_patch.insert("location".to_owned(), json!(loc));
                    }
                    if let Some(cp) = args.get("counterparty").and_then(Value::as_str) {
                        edit_patch.insert("counterparty".to_owned(), json!(cp));
                    }
                    if let Some(notes) = args.get("notes").and_then(Value::as_str) {
                        edit_patch.insert("notes".to_owned(), json!(notes));
                    } else if let Some(extra) = args.get("append_notes").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                        let existing_notes = crate::external_todos::fetch_external_schedules(dir)
                            .into_iter()
                            .find(|item| item.get("id").and_then(Value::as_str) == Some(id))
                            .and_then(|item| item.get("notes").and_then(Value::as_str).map(str::to_owned))
                            .unwrap_or_default();
                        let merged = if existing_notes.trim().is_empty() {
                            extra.to_owned()
                        } else if existing_notes.contains(extra) {
                            existing_notes
                        } else {
                            format!("{}\n\n{}", existing_notes.trim_end(), extra)
                        };
                        edit_patch.insert("notes".to_owned(), json!(merged));
                    }
                    if let Some(end_val) = args.get("end_time") {
                        let due = if end_val.is_null() {
                            Value::Null
                        } else {
                            let raw = end_val.as_str().ok_or("INVALID_TIME")?;
                            json!(raw.chars().take(10).collect::<String>())
                        };
                        edit_patch.insert("timing".to_owned(), json!({ "due_date": due }));
                    }

                    let mut last_result: Option<Value> = None;
                    if !edit_patch.is_empty() {
                        last_result = crate::external_todos::update_external_schedule_edit(
                            dir,
                            id,
                            &Value::Object(edit_patch),
                            now,
                        )
                        .map_err(|e| format!("SCHEDULE_UPDATE_ERROR: {e}"))?;
                    }
                    if let Some(st) = req_status {
                        last_result = crate::external_todos::update_external_schedule_status(
                            dir, id, st, now,
                        )
                        .map_err(|e| format!("SCHEDULE_UPDATE_ERROR: {e}"))?;
                    }
                    let mut out = last_result.ok_or("SCHEDULE_UPDATE_NO_CHANGES")?;
                    if let Some(obj) = out.as_object_mut() {
                        obj.insert("source_type".to_owned(), json!("external"));
                    }
                    return Ok(ToolBusOutcome::Executed {
                        output: out,
                        card: None,
                    });
                }

                let has_field_edits = args.get("title").is_some()
                    || args.get("notes").is_some()
                    || args.get("append_notes").is_some()
                    || args.get("start_time").is_some()
                    || args.get("end_time").is_some();
                if !has_field_edits {
                    if let Some(st) = req_status {
                        let updated = app
                            .update_schedule_status(id, st, now)
                            .map_err(|e| format!("SCHEDULE_UPDATE_ERROR: {e:?}"))?;
                        return Ok(ToolBusOutcome::Executed {
                            output: annotate_schedule_item_json(&updated)?,
                            card: None,
                        });
                    }
                }

                let expected = args["expected_version"].as_i64().ok_or("MISSING_VERSION")?;
                let old = app.list_schedule_items().map_err(|_| "SCHEDULE_LIST_ERROR")?
                    .into_iter().find(|s| s.id == id).ok_or("SCHEDULE_NOT_FOUND")?;
                if old.version != expected { return Err("SCHEDULE_VERSION_CONFLICT: read schedule_list again".to_owned()); }
                let title = args.get("title").map(|v| v.as_str().ok_or("INVALID_TITLE")).transpose()?.unwrap_or(&old.title);
                if args.get("notes").is_some() && args.get("append_notes").is_some() {
                    return Err("Use notes OR append_notes".to_owned());
                }
                let mut notes = args.get("notes").map(|v| v.as_str().ok_or("INVALID_NOTES")).transpose()?.unwrap_or(&old.notes).to_owned();
                if let Some(extra) = args.get("append_notes") {
                    let extra = extra.as_str().ok_or("INVALID_NOTES")?.trim();
                    if !extra.is_empty() && !notes.contains(extra) { notes = format!("{}\n\n{}", notes.trim_end(), extra); }
                }
                let mut timing = old.timing.clone();
                let mut start = if old.start_at == 0 { None } else { Some(old.start_at) };
                let mut end = old.end_at;
                for (key, target, date) in [("start_time", &mut start, &mut timing.start_date), ("end_time", &mut end, &mut timing.due_date)] {
                    if let Some(value) = args.get(key) {
                        *date = None;
                        if value.is_null() { *target = None; }
                        else {
                            let raw = value.as_str().ok_or("INVALID_TIME")?;
                            let parsed = resolve_tool_time_arg(args, &[key], &[], now)?.ok_or("INVALID_TIME")?;
                            validate_not_hallucinated_year(parsed, now, args["allow_past"].as_bool().unwrap_or(false), key)?;
                            if old.kind == "todo" && raw.len() == 10 {
                                *date = Some(raw.to_owned()); *target = None;
                            } else { *target = Some(parsed); }
                        }
                    }
                }
                let mut item = if old.kind == "todo" {
                    app.edit_todo_item_with_timing(id, expected, title, old.project_id.as_deref(), start, end, &notes, Some(timing), now)
                } else {
                    app.edit_schedule_interval(id, expected, title, start.ok_or("EVENT_REQUIRES_START")?,
                        args.get("end_time").map(|_| end), &notes, now)
                }.map_err(|e| format!("SCHEDULE_UPDATE_ERROR: {e:?}"))?;
                if let Some(st) = req_status {
                    item = app
                        .update_schedule_status(&item.id, st, now)
                        .map_err(|e| format!("SCHEDULE_UPDATE_ERROR: {e:?}"))?;
                }
                Ok(ToolBusOutcome::Executed { output: annotate_schedule_item_json(&item)?, card: None })
            }
            "schedule_list" => {
                let source_filter = args
                    .get("source")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("all")
                    .to_ascii_lowercase();
                let status_filter = args
                    .get("status")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase);
                let query_filter = args
                    .get("query")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase);
                let include_completed = args
                    .get("include_completed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                let mut combined: Vec<Value> = Vec::new();

                if source_filter != "external" {
                    let items = app
                        .list_schedule_items()
                        .map_err(|e| format!("SCHEDULE_LIST_ERROR: {e:?}"))?;
                    for item in &items {
                        let mut v = annotate_schedule_item_json(item)?;
                        if let Some(obj) = v.as_object_mut() {
                            obj.insert("source_type".to_owned(), json!("local"));
                            obj.entry("source_label".to_owned())
                                .or_insert_with(|| json!("日常/本地"));
                        }
                        combined.push(v);
                    }
                }

                if source_filter != "local" {
                    if let Some(dir) = self.data_dir.as_deref() {
                        for mut ext_item in crate::external_todos::fetch_external_schedules(dir) {
                            if let Some(obj) = ext_item.as_object_mut() {
                                obj.insert("source_type".to_owned(), json!("external"));
                            }
                            combined.push(ext_item);
                        }
                    }
                }

                let filtered: Vec<Value> = combined
                    .into_iter()
                    .filter(|item| {
                        let is_external = item.get("source_type").and_then(Value::as_str) == Some("external");
                        if !matches!(source_filter.as_str(), "all" | "local" | "external") {
                            let label = item
                                .get("source_label")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let proj = item
                                .get("project_id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            let item_id = item
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if !label.contains(&source_filter)
                                && !proj.contains(&source_filter)
                                && !item_id.starts_with(&format!("ext:{source_filter}:"))
                            {
                                return false;
                            }
                        }

                        let st = item
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("scheduled")
                            .to_ascii_lowercase();
                        let is_closed = matches!(st.as_str(), "completed" | "cancelled");
                        match status_filter.as_deref() {
                            Some("all") => {}
                            Some("open") => {
                                if is_closed {
                                    return false;
                                }
                            }
                            Some(exact) => {
                                if st != exact {
                                    return false;
                                }
                            }
                            None => {
                                if is_external && !include_completed && is_closed {
                                    return false;
                                }
                            }
                        }

                        if let Some(ref q) = query_filter {
                            let haystack = [
                                item.get("title").and_then(Value::as_str).unwrap_or(""),
                                item.get("notes").and_then(Value::as_str).unwrap_or(""),
                                item.get("project_id").and_then(Value::as_str).unwrap_or(""),
                                item.get("source_label").and_then(Value::as_str).unwrap_or(""),
                                item.get("location").and_then(Value::as_str).unwrap_or(""),
                                item.get("counterparty").and_then(Value::as_str).unwrap_or(""),
                            ]
                            .join(" ")
                            .to_ascii_lowercase();
                            if !haystack.contains(q) {
                                return false;
                            }
                        }
                        true
                    })
                    .collect();

                Ok(ToolBusOutcome::Executed {
                    output: Value::Array(filtered),
                    card: None,
                })
            }
            "schedule_delete" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MISSING_ID".to_string())?;

                let item = app
                    .delete_schedule_item(id, now)
                    .map_err(|e| format!("SCHEDULE_DELETE_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: serde_json::to_value(&item)
                        .map_err(|e| format!("SERIALIZATION_ERROR: {e}"))?,
                    card: None,
                })
            }
            "note_save" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MISSING_TITLE".to_string())?;
                let body = args
                    .get("body")
                    .or_else(|| args.get("body_markdown"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("note-{}", now));
                let project_id = args.get("project_id").and_then(Value::as_str);

                let tags: Vec<String> = args
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();

                let item = app
                    .upsert_note(&id, project_id, None, title, body, &tags, now)
                    .map_err(|e| format!("NOTE_SAVE_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: serde_json::to_value(&item)
                        .map_err(|e| format!("SERIALIZATION_ERROR: {e}"))?,
                    card: None,
                })
            }
            "note_list" => {
                let project_id = args.get("project_id").and_then(Value::as_str);
                let items = app
                    .list_notes(project_id)
                    .map_err(|e| format!("NOTE_LIST_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: serde_json::to_value(&items)
                        .map_err(|e| format!("SERIALIZATION_ERROR: {e}"))?,
                    card: None,
                })
            }
            // Durable memory requires a trusted current user turn and scope.
            // Interactive harnesses install bound implementations; workers and
            // unattended routines must not fabricate source identities.
            "memory_add" | "memory_list" | "memory_forget" => {
                Err("MEMORY_REQUIRES_BOUND_USER_CONTEXT".to_owned())
            }
            "ticket_list" => {
                let query = args
                    .get("query")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty());
                let notes = app
                    .list_notes(None)
                    .map_err(|e| format!("TICKET_LIST_ERROR: {e:?}"))?;
                let mut tickets: Vec<Value> = notes
                    .into_iter()
                    .filter(|n| n.tags.iter().any(|t| t == "ticket" || t.starts_with("ticket:")))
                    .filter(|n| match &query {
                        None => true,
                        Some(q) => {
                            n.title.to_lowercase().contains(q)
                                || n.body_markdown.to_lowercase().contains(q)
                                || n.id.to_lowercase().contains(q)
                        }
                    })
                    .map(|n| {
                        let meta: Value =
                            serde_json::from_str(&n.body_markdown).unwrap_or_else(|_| json!({}));
                        let category = meta
                            .get("category")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .or_else(|| {
                                n.tags
                                    .iter()
                                    .find_map(|t| t.strip_prefix("ticket:").map(str::to_owned))
                            })
                            .unwrap_or_else(|| "general".to_owned());
                        json!({
                            "id": n.id,
                            "title": n.title,
                            "category": category,
                            "ticket_meta": meta,
                            "updated_at": n.updated_at,
                        })
                    })
                    .collect();
                tickets.sort_by(|a, b| {
                    b["updated_at"]
                        .as_i64()
                        .unwrap_or(0)
                        .cmp(&a["updated_at"].as_i64().unwrap_or(0))
                });
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "count": tickets.len(),
                        "tickets": tickets,
                    }),
                    card: None,
                })
            }
            "ticket_save" => {
                let explicit_id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let existing_note = explicit_id.as_ref().and_then(|eid| {
                    app.list_notes(None)
                        .ok()
                        .and_then(|list| list.into_iter().find(|n| n.id == *eid))
                });
                let title_owned = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .or_else(|| existing_note.as_ref().map(|n| n.title.clone()))
                    .ok_or_else(|| "MISSING_TITLE".to_string())?;
                let title = title_owned.as_str();
                let mut ticket_meta = existing_note
                    .as_ref()
                    .and_then(|n| serde_json::from_str::<Value>(&n.body_markdown).ok())
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                if let Some(incoming_meta) = args.get("ticket_meta").and_then(Value::as_object) {
                    for (k, v) in incoming_meta {
                        let empty_str = v.as_str().is_some_and(|s| s.trim().is_empty());
                        if !v.is_null() && !empty_str {
                            ticket_meta.insert(k.clone(), v.clone());
                        }
                    }
                }
                let category_owned = args
                    .get("category")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .or_else(|| {
                        ticket_meta
                            .get("category")
                            .and_then(Value::as_str)
                            .map(ToString::to_string)
                    })
                    .unwrap_or_else(|| "general".to_string());
                let category = category_owned.as_str();
                let id = explicit_id.unwrap_or_else(|| format!("ticket-{}", now));
                let allow_past = args
                    .get("allow_past")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                ticket_meta.insert("category".to_owned(), json!(category));

                let first_str = |map: &serde_json::Map<String, Value>, keys: &[&str]| -> Option<String> {
                    for k in keys {
                        if let Some(s) = map.get(*k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
                            return Some(s.to_owned());
                        }
                    }
                    None
                };
                for (canonical, aliases) in [
                    ("origin", &["origin", "departure_airport", "departure_station", "departure", "from"][..]),
                    ("destination", &["destination", "arrival_airport", "arrival_station", "arrival", "to"][..]),
                    ("number", &["number", "flight_no", "flight_number", "train_no"][..]),
                    ("coach", &["coach", "cabin", "cabin_class", "hall"][..]),
                    ("booking_id", &["booking_id", "ticket_no", "ticket_number", "order_no", "pnr"][..]),
                    ("passenger", &["passenger", "passenger_name", "holder"][..]),
                ] {
                    if first_str(&ticket_meta, &[canonical]).is_none() {
                        if let Some(val) = first_str(&ticket_meta, aliases) {
                            ticket_meta.insert(canonical.to_owned(), json!(val));
                        }
                    }
                }

                let raw_date = first_str(&ticket_meta, &["date", "flight_date", "travel_date"]);
                let combine_dt = |explicit: Option<String>, clock: Option<String>| -> Option<String> {
                    if let Some(e) = explicit {
                        if e.len() >= 10 && e.as_bytes().get(4) == Some(&b'-') {
                            return Some(e);
                        }
                        if let Some(ref d) = raw_date {
                            return Some(format!("{d} {e}"));
                        }
                        return Some(e);
                    }
                    if let Some(c) = clock {
                        if c.len() >= 10 && c.as_bytes().get(4) == Some(&b'-') {
                            return Some(c);
                        }
                        if let Some(ref d) = raw_date {
                            return Some(format!("{d} {c}"));
                        }
                    }
                    None
                };
                let start_str = combine_dt(
                    args.get("start_time")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .or_else(|| first_str(&ticket_meta, &["start_time"])),
                    first_str(&ticket_meta, &["departure_time", "depart_time"]),
                );
                let end_str = combine_dt(
                    args.get("end_time")
                        .and_then(Value::as_str)
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .or_else(|| first_str(&ticket_meta, &["end_time"])),
                    first_str(&ticket_meta, &["arrival_time", "arrive_time"]),
                );

                let start_at = if let Some(ref s) = start_str {
                    let parsed = resolve_tool_time_arg(&json!({ "start_time": s }), &["start_time"], &[], now)?;
                    if let Some(ts) = parsed {
                        validate_not_hallucinated_year(ts, now, allow_past, "start_time")?;
                        ticket_meta.insert("start_time".to_owned(), json!(crate::assistant::format_utc8_datetime(ts)));
                    }
                    parsed
                } else {
                    args.get("start_at").and_then(Value::as_i64)
                };
                let end_derived_from_clock = args.get("end_time").is_none()
                    && first_str(&ticket_meta, &["end_time"]).is_none();
                let mut end_at = if let Some(ref e) = end_str {
                    let parsed = resolve_tool_time_arg(&json!({ "end_time": e }), &["end_time"], &[], now)?;
                    if let Some(ts) = parsed {
                        validate_not_hallucinated_year(ts, now, allow_past, "end_time")?;
                        ticket_meta.insert("end_time".to_owned(), json!(crate::assistant::format_utc8_datetime(ts)));
                    }
                    parsed
                } else {
                    args.get("end_at").and_then(Value::as_i64)
                };
                if end_derived_from_clock {
                    if let (Some(s), Some(e)) = (start_at, end_at) {
                        if e < s {
                            let next_day = e + 86_400_000;
                            end_at = Some(next_day);
                            ticket_meta.insert(
                                "end_time".to_owned(),
                                json!(crate::assistant::format_utc8_datetime(next_day)),
                            );
                        }
                    }
                }
                if let Some(ts) = start_at {
                    ticket_meta
                        .entry("start_time".to_owned())
                        .or_insert_with(|| json!(crate::assistant::format_utc8_datetime(ts)));
                }
                if let Some(ts) = end_at {
                    ticket_meta
                        .entry("end_time".to_owned())
                        .or_insert_with(|| json!(crate::assistant::format_utc8_datetime(ts)));
                }

                let notes = args
                    .get("notes")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let ticket_meta_val = Value::Object(ticket_meta);

                let (note, sched) = app
                    .upsert_ticket(
                        &id,
                        title,
                        category,
                        &ticket_meta_val,
                        start_at,
                        end_at,
                        &notes,
                        now,
                    )
                    .map_err(|e| format!("TICKET_ERROR: {e:?}"))?;

                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "note": note,
                        "schedule": sched
                    }),
                    card: None,
                })
            }
            "decode_qr_image" => {
                let res = if let Some(b64) = args
                    .get("data_base64")
                    .or_else(|| args.get("data_url"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    crate::barcode::decode_barcode_from_base64(b64)
                } else if let Some(path_str) = args
                    .get("image_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    crate::barcode::decode_barcode_from_path(std::path::Path::new(path_str))
                } else {
                    return Err("MISSING_IMAGE_PATH_OR_DATA_BASE64".to_string());
                };
                match res {
                    Ok(decoded) => Ok(ToolBusOutcome::Executed {
                        output: json!({
                            "found": true,
                            "format": decoded.format,
                            "data": decoded.data,
                            "points": decoded.points,
                            "bcbp_info": decoded.bcbp_info,
                        }),
                        card: None,
                    }),
                    Err(reason) => Ok(ToolBusOutcome::Executed {
                        output: json!({
                            "found": false,
                            "reason": reason,
                        }),
                        card: None,
                    }),
                }
            }
            "dispatch_to_node_session" => {
                let conn_id = args
                    .get("connection_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let sess_id = args
                    .get("session_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let prompt = args
                    .get("prompt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();

                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "status": "dispatched",
                        "connection_id": conn_id,
                        "session_id": sess_id,
                        "prompt": prompt
                    }),
                    card: None,
                })
            }
            "project_create" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "PROJECT_TITLE_REQUIRED".to_string())?;
                if let Ok(Some(existing)) = app.find_active_project_by_title(title) {
                    return Ok(ToolBusOutcome::Executed {
                        output: json!({
                            "ok": true,
                            "existed": true,
                            "project_id": existing.id,
                            "title": existing.title,
                        }),
                        card: None,
                    });
                }
                let explicit_id = args
                    .get("project_id")
                    .or_else(|| args.get("projectId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let pid = if let Some(eid) = explicit_id {
                    eid.to_string()
                } else {
                    let slug: String = title
                        .to_ascii_lowercase()
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                        .collect::<String>()
                        .trim_matches('-')
                        .chars()
                        .take(32)
                        .collect();
                    let suffix = (crate::now_millis() as u64) & 0xfffff;
                    if slug.len() >= 2 {
                        format!("proj-{slug}-{suffix:05x}")
                    } else {
                        format!("proj-{suffix:05x}")
                    }
                };
                let created = app
                    .create_project(&pid, title, crate::now_millis())
                    .map_err(|e| format!("PROJECT_CREATE_FAILED: {e:?}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "ok": true,
                        "existed": false,
                        "project_id": created.id,
                        "title": created.title,
                    }),
                    card: None,
                })
            }
            "node_bootstrap_workspace" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let conn_id = args
                    .get("connection_id")
                    .and_then(Value::as_str)
                    .unwrap_or("local");
                if conn_id != "local" {
                    return Err("NODE_BOOTSTRAP_REMOTE_BRIDGE_REQUIRED".to_string());
                }
                let out = crate::orchestrator::bootstrap_workspace_local(dir, args)
                    .map_err(|e| format!("NODE_BOOTSTRAP_FAILED: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: out,
                    card: None,
                })
            }
            "orchestration_status" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let store = crate::orchestrator::OrchestrationStore::open(dir)
                    .map_err(|e| format!("ORCHESTRATION_STORE_ERROR: {e}"))?;
                let active_only = args
                    .get("active_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let conv_id = args.get("conversation_id").and_then(Value::as_str);
                let runs = if active_only {
                    store.list_active_runs()
                } else {
                    store.list_runs(conv_id)
                };
                Ok(ToolBusOutcome::Executed {
                    output: json!({ "runs": runs }),
                    card: None,
                })
            }
            "cluster_compute_status" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let local_res = crate::offload::probe_host_resources(dir);
                let local_gpus = crate::orchestrator::probe_local_gpus();
                let ssot = crate::orchestrator::discover_compute_nodes(dir);
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "local": {
                            "gpus": local_gpus,
                            "resources": local_res,
                        },
                        "ssot_compute_nodes": ssot,
                    }),
                    card: None,
                })
            }
            "project_workspace_status" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let conn_id = args
                    .get("connection_id")
                    .or_else(|| args.get("connectionId"))
                    .and_then(Value::as_str)
                    .unwrap_or("local");
                if conn_id != "local" {
                    return Err("PROJECT_STATUS_REMOTE_BRIDGE_REQUIRED".to_string());
                }
                let out = crate::offload::inspect_project_workspace_local(dir, args)
                    .map_err(|e| format!("PROJECT_STATUS_FAILED: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: out,
                    card: None,
                })
            }
            "offload_compute_job" => Err("OFFLOAD_NODE_BRIDGE_REQUIRED".to_string()),
            "session_archive_list" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let project = args.get("project").and_then(Value::as_str);
                let node = args.get("node").and_then(Value::as_str);
                let query = args.get("query").and_then(Value::as_str);
                let archives = crate::session_archive::list_archives(dir, project, node, query);
                Ok(ToolBusOutcome::Executed {
                    output: json!({ "count": archives.len(), "archives": archives }),
                    card: None,
                })
            }
            "session_archive_read" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let id = args
                    .get("archive_id")
                    .or_else(|| args.get("session_id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "SESSION_ARCHIVE_ID_REQUIRED".to_string())?;
                let digest = crate::session_archive::get_archive(dir, id)
                    .map_err(|e| format!("SESSION_ARCHIVE_ERROR: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: serde_json::to_value(digest).map_err(|e| format!("SERIALIZE_ERROR: {e}"))?,
                    card: None,
                })
            }
            "feature_create" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "FEATURE_NAME_REQUIRED".to_string())?;
                let title = args.get("title").and_then(Value::as_str).unwrap_or(name);
                let desc = args
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let widget_html = args
                    .get("widget_html")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                let routes: HashMap<String, crate::features::FeatureRouteSpec> = args
                    .get("routes")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let tools: Vec<crate::features::FeatureToolSpec> = args
                    .get("tools")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let storage = args
                    .get("storage")
                    .or_else(|| args.get("initial_storage"))
                    .cloned();

                let mut store = crate::features::FeatureStore::open(dir)
                    .map_err(|e| format!("FEATURE_STORE_ERROR: {e}"))?;
                let feat = store
                    .create_or_update(
                        name,
                        title,
                        desc,
                        widget_html,
                        routes,
                        tools,
                        storage,
                        now,
                    )
                    .map_err(|e| format!("FEATURE_CREATE_FAILED: {e}"))?;

                let card = StructuredCard {
                    id: format!("card-feat-{}", now),
                    kind: "info".to_string(),
                    icon: Some("package".to_string()),
                    title: format!("Feature in Trial: {}", feat.title),
                    summary: format!(
                        "Feature '{}' installed into 3-minute trial sandbox. Click Keep to confirm or Undo to revert.",
                        feat.name
                    ),
                    risk_level: ActionRiskLevel::ReadOnly,
                    fields: vec![
                        CardField {
                            label: "Package".to_string(),
                            value: feat.name.clone(),
                        },
                        CardField {
                            label: "Version".to_string(),
                            value: format!("v{}", feat.version),
                        },
                        CardField {
                            label: "Trial Status".to_string(),
                            value: "Active (3-minute sandbox)".to_string(),
                        },
                    ],
                    items: vec![],
                    status: Some("trial".to_string()),
                    technical_detail: None,
                };

                Ok(ToolBusOutcome::Executed {
                    output: json!(feat),
                    card: Some(card),
                })
            }
            "feature_list" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let mut store = crate::features::FeatureStore::open(dir)
                    .map_err(|e| format!("FEATURE_STORE_ERROR: {e}"))?;
                let list = store.list(now);
                Ok(ToolBusOutcome::Executed {
                    output: json!(list),
                    card: None,
                })
            }
            "feature_rollback" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "FEATURE_NAME_REQUIRED".to_string())?;
                let target_version = args
                    .get("target_version")
                    .or_else(|| args.get("targetVersion"))
                    .and_then(Value::as_u64)
                    .map(|v| v as u32);
                let mut store = crate::features::FeatureStore::open(dir)
                    .map_err(|e| format!("FEATURE_STORE_ERROR: {e}"))?;
                let rolled = store
                    .rollback_feature(name, target_version, now)
                    .map_err(|e| format!("FEATURE_ROLLBACK_FAILED: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "rolled_back": true,
                        "feature": rolled,
                    }),
                    card: None,
                })
            }
            "skill_create" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "SKILL_NAME_REQUIRED".to_string())?;
                let title = args.get("title").and_then(Value::as_str).unwrap_or(name);
                let instructions = args
                    .get("instructions")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "SKILL_INSTRUCTIONS_REQUIRED".to_string())?;
                let triggers: Vec<String> = args
                    .get("triggers")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let mut store = crate::features::SkillStore::open(dir)
                    .map_err(|e| format!("SKILL_STORE_ERROR: {e}"))?;
                let skill = store
                    .create_or_update(name, title, instructions, triggers, now)
                    .map_err(|e| format!("SKILL_CREATE_FAILED: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: json!(skill),
                    card: None,
                })
            }
            "skill_list" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let store = crate::features::SkillStore::open(dir)
                    .map_err(|e| format!("SKILL_STORE_ERROR: {e}"))?;
                let list = store.list();
                Ok(ToolBusOutcome::Executed {
                    output: json!(list),
                    card: None,
                })
            }
            "mcp_add" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MCP_NAME_REQUIRED".to_string())?;
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "MCP_URL_REQUIRED".to_string())?;
                let desc = args
                    .get("description")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                let mut store = crate::features::McpStore::open(dir)
                    .map_err(|e| format!("MCP_STORE_ERROR: {e}"))?;
                let srv = store
                    .add_server(name, url, desc, now)
                    .map_err(|e| format!("MCP_ADD_FAILED: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: json!(srv),
                    card: None,
                })
            }
            "mcp_list" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let store = crate::features::McpStore::open(dir)
                    .map_err(|e| format!("MCP_STORE_ERROR: {e}"))?;
                let list = store.list();
                Ok(ToolBusOutcome::Executed {
                    output: json!(list),
                    card: None,
                })
            }
            "routine_save" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "ROUTINE_TITLE_REQUIRED".to_string())?;
                let prompt_instruction = args
                    .get("prompt_instruction")
                    .or_else(|| args.get("promptInstruction"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let recurrence: crate::routines::RecurrenceRule = if let Some(rec) = args.get("recurrence") {
                    serde_json::from_value(rec.clone())
                        .map_err(|e| format!("INVALID_RECURRENCE_RULE: {e}"))?
                } else {
                    crate::routines::RecurrenceRule::Daily { hour: 8, minute: 0 }
                };
                let steps: Vec<crate::routines::RoutineStep> = args
                    .get("routine_steps")
                    .or_else(|| args.get("routineSteps"))
                    .or_else(|| args.get("steps"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .enumerate()
                            .filter_map(|(idx, v)| {
                                let tool = v.get("tool_name").or_else(|| v.get("toolName")).and_then(Value::as_str)?;
                                let desc = v.get("description").and_then(Value::as_str).unwrap_or("");
                                let template = v.get("args_template").or_else(|| v.get("argsTemplate")).or_else(|| v.get("args")).cloned().unwrap_or(json!({}));
                                Some(crate::routines::RoutineStep {
                                    step_index: idx,
                                    tool_name: tool.to_string(),
                                    description: desc.to_string(),
                                    args_template: template,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let offset = args
                    .get("utc_offset_minutes")
                    .or_else(|| args.get("utcOffsetMinutes"))
                    .and_then(Value::as_i64)
                    .map(|v| v as i32)
                    .unwrap_or(crate::routines::DEFAULT_UTC_OFFSET_MINUTES);
                let id = args
                    .get("id")
                    .and_then(Value::as_str);

                let routine = crate::routines::capture_walkthrough_to_routine(
                    id,
                    title,
                    prompt_instruction,
                    recurrence,
                    steps,
                    Some(offset),
                );
                let mut store = crate::routines::RoutineStore::open(dir)
                    .map_err(|e| format!("ROUTINES_STORE_ERROR: {e}"))?;
                let saved = store
                    .save_routine(routine)
                    .map_err(|e| format!("ROUTINE_SAVE_FAILED: {e}"))?;
                let card = StructuredCard {
                    id: format!("card-routine-{}", saved.id),
                    kind: "routine_draft".to_string(),
                    icon: Some("clock".to_string()),
                    title: format!("Routine Draft: {}", saved.title),
                    summary: "Routine authored as draft. A mandatory trial run is required before automatic scheduling can be enabled.".to_string(),
                    risk_level: ActionRiskLevel::ReadOnly,
                    fields: vec![
                        CardField {
                            label: "Recurrence".to_string(),
                            value: format!("{:?}", saved.recurrence),
                        },
                        CardField {
                            label: "Trial Status".to_string(),
                            value: "Trial Required".to_string(),
                        },
                    ],
                    items: vec![],
                    status: Some("pending_trial".to_string()),
                    technical_detail: Some(serde_json::to_string(&saved).unwrap_or_default()),
                };
                Ok(ToolBusOutcome::Executed {
                    output: json!(saved),
                    card: Some(card),
                })
            }
            "routine_trial_run" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let id = args
                    .get("id")
                    .or_else(|| args.get("routine_id"))
                    .or_else(|| args.get("routineId"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "ROUTINE_ID_REQUIRED".to_string())?;
                let mut store = crate::routines::RoutineStore::open(dir)
                    .map_err(|e| format!("ROUTINES_STORE_ERROR: {e}"))?;
                let mut draft_store = crate::routines::UnattendedDraftStore::open(dir)
                    .map_err(|e| format!("DRAFT_STORE_ERROR: {e}"))?;
                let mut bus = BobToolBus::with_approval_store(dir)
                    .map_err(|e| format!("BUS_INIT_ERROR: {e}"))?;
                let (routine, report, drafts) = store
                    .run_trial(id, &mut bus, &mut draft_store, app, now)
                    .map_err(|e| format!("TRIAL_RUN_FAILED: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "routine": routine,
                        "report": report,
                        "drafts": drafts,
                    }),
                    card: None,
                })
            }
            "routine_enable" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let id = args
                    .get("id")
                    .or_else(|| args.get("routine_id"))
                    .or_else(|| args.get("routineId"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "ROUTINE_ID_REQUIRED".to_string())?;
                let enabled = args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "ROUTINE_ENABLED_REQUIRED".to_string())?;
                let mut store = crate::routines::RoutineStore::open(dir)
                    .map_err(|e| format!("ROUTINES_STORE_ERROR: {e}"))?;
                let updated = store
                    .enable_routine(id, enabled, now)
                    .map_err(|e| e.to_string())?;
                Ok(ToolBusOutcome::Executed {
                    output: json!(updated),
                    card: None,
                })
            }
            "routine_list" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let store = crate::routines::RoutineStore::open(dir)
                    .map_err(|e| format!("ROUTINES_STORE_ERROR: {e}"))?;
                let mut draft_store = crate::routines::UnattendedDraftStore::open(dir)
                    .map_err(|e| format!("DRAFT_STORE_ERROR: {e}"))?;
                let routines = store.list();
                let drafts = draft_store.list_pending(now);
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "routines": routines,
                        "drafts": drafts,
                    }),
                    card: None,
                })
            }
            "run_report" => {
                let goal_achieved = args
                    .get("goal_achieved")
                    .or_else(|| args.get("goalAchieved"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let summary = args
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let needs_reauth = args
                    .get("needs_reauth")
                    .or_else(|| args.get("needsReauth"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let error = args
                    .get("error")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "status": "recorded",
                        "goal_achieved": goal_achieved,
                        "summary": summary,
                        "needs_reauth": needs_reauth,
                        "error": error,
                    }),
                    card: None,
                })
            }
            "followup_dismiss" => {
                let id = args.get("id").and_then(Value::as_str);
                let query = args.get("query").and_then(Value::as_str);
                let conv_id = args.get("conversation_id").and_then(Value::as_str);
                let mut dismissed_ids = Vec::new();
                if let Some(dir) = self.data_dir.as_deref() {
                    if let Ok(mut store) = PendingApprovalStore::open(dir) {
                        dismissed_ids = store.dismiss_soft_cards(id, query, conv_id);
                    }
                }
                Ok(ToolBusOutcome::Executed {
                    output: json!({
                        "ok": true,
                        "dismissed_count": dismissed_ids.len(),
                        "dismissed_ids": dismissed_ids
                    }),
                    card: None,
                })
            }
            "kb_search" => {
                // Fail-closed: NEVER call unrestricted `app.kb_search()` from the tool bus.
                // All harness turns (Standard, Clerk, Worker) must bind `kb_search` to a real
                // conversation scope via `assistant_context::install_scoped_kb_search`.
                Err("KB_SEARCH_SCOPE_REQUIRED: kb_search requires an active conversation scope".to_string())
            }
            "morning_brief" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let brief = crate::growth::generate_morning_brief(dir, app, now)
                    .map_err(|e| format!("BRIEF_ERROR: {e}"))?;
                let card = brief.card.clone();
                Ok(ToolBusOutcome::Executed {
                    output: json!(brief),
                    card: Some(card),
                })
            }
            "soul_update" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "CONTENT_REQUIRED".to_string())?;
                let soul_path = dir.join("SOUL.md");
                std::fs::write(&soul_path, content.as_bytes())
                    .map_err(|e| format!("SOUL_WRITE_ERROR: {e}"))?;
                Ok(ToolBusOutcome::Executed {
                    output: json!({ "ok": true, "path": soul_path.display().to_string() }),
                    card: None,
                })
            }
            "host_list_files" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let dir_path = args
                    .get("dir_path")
                    .or_else(|| args.get("path"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "DIR_PATH_REQUIRED".to_string())?;
                let max_entries = args
                    .get("max_entries")
                    .or_else(|| args.get("maxEntries"))
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let res = crate::host_tools::host_list_files(dir, dir_path, max_entries)?;
                Ok(ToolBusOutcome::Executed {
                    output: res,
                    card: None,
                })
            }
            "host_read_file" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let file_path = args
                    .get("file_path")
                    .or_else(|| args.get("path"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "FILE_PATH_REQUIRED".to_string())?;
                let max_bytes = args
                    .get("max_bytes")
                    .or_else(|| args.get("maxBytes"))
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let res = crate::host_tools::host_read_file(dir, file_path, max_bytes)?;
                Ok(ToolBusOutcome::Executed {
                    output: res,
                    card: None,
                })
            }
            "host_write_file" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let file_path = args
                    .get("file_path")
                    .or_else(|| args.get("path"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "FILE_PATH_REQUIRED".to_string())?;
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "CONTENT_REQUIRED".to_string())?;
                let res = crate::host_tools::host_write_file(dir, file_path, content)?;
                Ok(ToolBusOutcome::Executed {
                    output: res,
                    card: None,
                })
            }
            "host_run_command" => {
                let dir = self.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let command = args
                    .get("command")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "COMMAND_REQUIRED".to_string())?;
                let cwd = args
                    .get("cwd")
                    .or_else(|| args.get("working_dir"))
                    .and_then(Value::as_str);
                let timeout_ms = args
                    .get("timeout_ms")
                    .or_else(|| args.get("timeoutMs"))
                    .and_then(Value::as_u64);
                let res = crate::host_tools::host_run_command(dir, command, cwd, timeout_ms)?;
                Ok(ToolBusOutcome::Executed {
                    output: res,
                    card: None,
                })
            }
            other => Err(format!("UNKNOWN_TOOL: {other}")),
        }
    }

    fn resolve_node_display(&self, raw_conn: &str) -> String {
        let trimmed = raw_conn.trim();
        if trimmed.is_empty() {
            return "自动选择".to_string();
        }
        if let Some(dir) = self.data_dir.as_deref() {
            return crate::offload::display_node_label(dir, trimmed);
        }
        if trimmed.len() > 24 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            return trimmed.chars().take(12).collect();
        }
        trimmed.to_string()
    }

    fn truncate_single_line(raw: &str, max_chars: usize) -> String {
        let collapsed: String = raw
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let count = collapsed.chars().count();
        if count <= max_chars {
            collapsed
        } else {
            let cut: String = collapsed.chars().take(max_chars.saturating_sub(1)).collect();
            format!("{cut}…")
        }
    }

    fn create_approval_card(
        &self,
        approval_id: &str,
        spec: &ToolSpec,
        args: &Value,
    ) -> StructuredCard {
        let title = match spec.name.as_str() {
            "schedule_delete" => "确认删除日程/待办".to_string(),
            "dispatch_to_node_session" => "确认派发远程节点任务".to_string(),
            "node_bootstrap_workspace" => "确认初始化项目工作区".to_string(),
            "offload_compute_job" => "确认派发算力 / GPU 任务".to_string(),
            "mcp_add" => "确认接入外部 MCP 服务".to_string(),
            "soul_update" => "确认更新 Bob 助手设定".to_string(),
            "host_write_file" => "确认写入本机文件".to_string(),
            "host_run_command" => "确认执行本机命令".to_string(),
            other => format!("确认执行操作：{other}"),
        };

        let mut fields: Vec<CardField> = Vec::new();
        let summary = match spec.name.as_str() {
            "schedule_delete" => {
                let id = args.get("id").and_then(Value::as_str).unwrap_or("unknown");
                fields.push(CardField {
                    label: "条目 ID".to_string(),
                    value: id.to_string(),
                });
                fields.push(CardField {
                    label: "确认进度".to_string(),
                    value: "最终确认 · 批准后立即删除".to_string(),
                });
                format!("即将删除日程/待办条目「{id}」。")
            }
            "dispatch_to_node_session" => {
                let raw_conn = args
                    .get("connection_id")
                    .or_else(|| args.get("connectionId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let node_display = raw_conn
                    .map(|c| self.resolve_node_display(c))
                    .unwrap_or_else(|| "自动路由节点".to_string());
                let proj = args
                    .get("project")
                    .or_else(|| args.get("project_id"))
                    .or_else(|| args.get("projectId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let task_title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let goal = args
                    .get("goal")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let prompt = args
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                let sess = args
                    .get("session_id")
                    .or_else(|| args.get("sessionId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let harness = args
                    .get("harness")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("codex");
                let model = args
                    .get("model")
                    .or_else(|| args.get("modelOverride"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let ws = args
                    .get("workspace")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let mode = args
                    .get("autonomy_mode")
                    .or_else(|| args.get("autonomyMode"))
                    .and_then(Value::as_str)
                    .unwrap_or("L1");
                let stage = args
                    .get("stage")
                    .and_then(Value::as_str)
                    .unwrap_or("execute");
                let has_verify = args
                    .get("verify_offload")
                    .or_else(|| args.get("verifyOffload"))
                    .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false));
                let dod_count = args
                    .get("dod")
                    .and_then(Value::as_array)
                    .map(|a| a.len())
                    .unwrap_or(0);

                let harness_label = match harness.to_ascii_lowercase().as_str() {
                    "agy" => "AGY",
                    "codex" => "Codex",
                    "claude" => "Claude",
                    "dsh" => "DSH",
                    "grok" => "Grok",
                    "pi" => "Pi",
                    "copilot" => "Copilot",
                    _ => harness,
                };
                let target_tool = match model {
                    Some(m) => format!("{node_display} · {harness_label} ({m})"),
                    None => format!("{node_display} · {harness_label}"),
                };

                if let Some(t) = task_title {
                    fields.push(CardField {
                        label: "任务".to_string(),
                        value: Self::truncate_single_line(t, 96),
                    });
                }
                fields.push(CardField {
                    label: "执行节点与工具".to_string(),
                    value: target_tool,
                });
                if let Some(w) = ws {
                    fields.push(CardField {
                        label: "工作目录".to_string(),
                        value: w.to_string(),
                    });
                } else if let Some(p) = proj {
                    fields.push(CardField {
                        label: "所属项目".to_string(),
                        value: p.to_string(),
                    });
                }
                let session_mode = if sess.is_some() { "续接已有会话" } else { "新建独立会话" };
                let auto_desc = match mode {
                    "L2" => "自动迭代修错 (L2)",
                    "L3" => "多轮自主推进 (L3)",
                    _ => "单轮完成后汇报 (L1)",
                };
                let mut exec_parts = vec![session_mode.to_string(), auto_desc.to_string()];
                if has_verify {
                    exec_parts.push("含 GPU 渲染与视觉评审".to_string());
                }
                if dod_count > 0 {
                    exec_parts.push(format!("{dod_count} 项验收条件"));
                }
                fields.push(CardField {
                    label: "执行方式".to_string(),
                    value: exec_parts.join(" · "),
                });
                fields.push(CardField {
                    label: "确认进度".to_string(),
                    value: if stage == "release" {
                        "发布前最终确认 · 批准后才推进发布".to_string()
                    } else {
                        "最终确认 · 批准后直接派发后台运行，无需再次审批".to_string()
                    },
                });

                let concise_goal = goal
                    .or(task_title)
                    .unwrap_or(prompt);
                Self::truncate_single_line(concise_goal, 130)
            }
            "node_bootstrap_workspace" => {
                let raw_conn = args.get("connection_id").and_then(Value::as_str).unwrap_or("local");
                let node_display = self.resolve_node_display(raw_conn);
                let slug = args.get("slug").and_then(Value::as_str).unwrap_or("");
                let git_url = args.get("git_url").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
                fields.push(CardField { label: "目标节点".to_string(), value: node_display.clone() });
                if !slug.is_empty() {
                    fields.push(CardField { label: "目录名称".to_string(), value: slug.to_string() });
                }
                if let Some(url) = git_url {
                    fields.push(CardField { label: "Git 仓库".to_string(), value: Self::truncate_single_line(url, 100) });
                }
                fields.push(CardField { label: "确认进度".to_string(), value: "最终确认 · 批准后立即创建并授权工作区".to_string() });
                if let Some(url) = git_url {
                    format!("将在 {node_display} 克隆仓库并授权工作区「{slug}」（{url}）。")
                } else {
                    format!("将在 {node_display} 创建并授权项目目录「{slug}」。")
                }
            }
            "offload_compute_job" => {
                let jt = args
                    .get("job_type")
                    .or_else(|| args.get("jobType"))
                    .and_then(Value::as_str)
                    .unwrap_or("webgl_verify");
                let proj = args
                    .get("project")
                    .or_else(|| args.get("project_id"))
                    .or_else(|| args.get("projectId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let raw_src = args
                    .get("source_connection_id")
                    .or_else(|| args.get("sourceConnectionId"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let src_display = raw_src
                    .map(|c| self.resolve_node_display(c))
                    .or_else(|| proj.map(ToString::to_string))
                    .unwrap_or_else(|| "自动定位项目".to_string());
                let raw_tgt = args
                    .get("target_connection_id")
                    .or_else(|| args.get("targetConnectionId"))
                    .and_then(Value::as_str)
                    .unwrap_or("auto");
                let tgt_display = if raw_tgt.eq_ignore_ascii_case("auto") {
                    "自动挑选在线 GPU 节点".to_string()
                } else {
                    self.resolve_node_display(raw_tgt)
                };
                let mut details: Vec<String> = Vec::new();
                if let Some(m) = args.get("mode").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                    details.push(format!("mode={m}"));
                }
                if let Some(bf) = args
                    .get("blend_file")
                    .or_else(|| args.get("blendFile"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    details.push(format!("blend={bf}"));
                }
                if let Some(sc) = args.get("scene").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                    details.push(format!("scene={sc}"));
                }
                if let Some(en) = args
                    .get("export_name")
                    .or_else(|| args.get("exportName"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    details.push(format!("export={en}"));
                }
                let has_inline_script = args
                    .get("script_content")
                    .or_else(|| args.get("scriptContent"))
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                let script_path = args
                    .get("script_path")
                    .or_else(|| args.get("scriptPath"))
                    .or_else(|| args.get("script"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if has_inline_script {
                    details.push("含自定义脚本执行".to_string());
                } else if let Some(sp) = script_path {
                    details.push(format!("脚本 {sp}"));
                }
                fields.push(CardField { label: "算力类型".to_string(), value: jt.to_string() });
                fields.push(CardField { label: "来源项目".to_string(), value: src_display.clone() });
                fields.push(CardField { label: "目标算力节点".to_string(), value: tgt_display.clone() });
                if !details.is_empty() {
                    fields.push(CardField { label: "参数摘要".to_string(), value: details.join(" · ") });
                }
                fields.push(CardField { label: "确认进度".to_string(), value: "最终确认 · 批准后直接派发算力执行".to_string() });
                format!("将把「{src_display}」的 {jt} 任务派发至 {tgt_display} 执行。")
            }
            "mcp_add" => {
                let name = args.get("name").and_then(Value::as_str).unwrap_or("unknown");
                let url = args.get("url").and_then(Value::as_str).unwrap_or("");
                fields.push(CardField { label: "服务名称".to_string(), value: name.to_string() });
                fields.push(CardField { label: "服务地址".to_string(), value: Self::truncate_single_line(url, 120) });
                fields.push(CardField { label: "确认进度".to_string(), value: "最终确认 · 批准后立即接入".to_string() });
                format!("即将接入外部 HTTPS MCP 服务「{name}」。")
            }
            "soul_update" => {
                fields.push(CardField { label: "目标文件".to_string(), value: "SOUL.md".to_string() });
                fields.push(CardField { label: "确认进度".to_string(), value: "最终确认 · 批准后更新助手设定".to_string() });
                "基于近期协作偏好更新 Bob 助手核心设定（SOUL.md）。".to_string()
            }
            "host_write_file" => {
                let p = args.get("file_path").or_else(|| args.get("path")).and_then(Value::as_str).unwrap_or("unknown");
                let len = args.get("content").and_then(Value::as_str).map(|s| s.len()).unwrap_or(0);
                fields.push(CardField { label: "目标文件".to_string(), value: p.to_string() });
                fields.push(CardField { label: "写入大小".to_string(), value: format!("{len} 字节") });
                fields.push(CardField { label: "确认进度".to_string(), value: "单步写入确认".to_string() });
                format!("即将写入文件「{p}」（{len} 字节）。")
            }
            "host_run_command" => {
                let cmd = args.get("command").and_then(Value::as_str).unwrap_or("");
                let cwd = args.get("cwd").and_then(Value::as_str).unwrap_or("workspace");
                let cmd_preview = Self::truncate_single_line(cmd, 110);
                fields.push(CardField { label: "命令摘要".to_string(), value: cmd_preview.clone() });
                fields.push(CardField { label: "工作目录".to_string(), value: cwd.to_string() });
                fields.push(CardField { label: "确认进度".to_string(), value: "单步命令确认 · 完整脚本见下方细节".to_string() });
                format!("将在 {cwd} 执行命令：{cmd_preview}")
            }
            _ => {
                if let Value::Object(map) = args {
                    for (k, v) in map {
                        let low = k.to_ascii_lowercase();
                        if matches!(
                            low.as_str(),
                            "prompt" | "dod" | "content" | "script_content" | "scriptcontent" | "conversation_id" | "conversationid" | "request_id" | "requestid"
                        ) {
                            continue;
                        }
                        let raw_val = match v {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        fields.push(CardField {
                            label: k.clone(),
                            value: Self::truncate_single_line(&raw_val, 140),
                        });
                    }
                }
                Self::truncate_single_line(&spec.description, 140)
            }
        };

        let technical_detail = serde_json::to_string_pretty(args)
            .or_else(|_| serde_json::to_string(args))
            .unwrap_or_default();

        StructuredCard {
            id: approval_id.to_string(),
            kind: "approval".to_string(),
            icon: Some("shield-alert".to_string()),
            title,
            summary,
            risk_level: spec.risk_level,
            fields,
            items: Vec::new(),
            status: Some("pending".to_string()),
            technical_detail: Some(technical_detail),
        }
    }

    fn create_routine_draft_card(
        &self,
        draft_id: &str,
        spec: &ToolSpec,
        args: &Value,
    ) -> StructuredCard {
        let mut card = self.create_approval_card(draft_id, spec, args);
        card.kind = "routine_draft".to_string();
        card.icon = Some("file-text".to_string());
        card.status = Some("saved_as_draft".to_string());
        card
    }

    pub fn approve_once(
        &mut self,
        approval_id: &str,
        app: &mut LocalApp,
    ) -> Result<ToolBusOutcome, String> {
        let approval = self
            .approval_store
            .as_ref()
            .and_then(|s| s.get(approval_id))
            .cloned()
            .ok_or_else(|| "APPROVAL_NOT_FOUND".to_string())?;

        let now = crate::now_millis();
        if approval.status != ApprovalStatus::Pending {
            return Err("APPROVAL_NOT_PENDING".to_string());
        }
        if now >= approval.expires_at {
            if let Some(store) = self.approval_store.as_mut() {
                if let Some(a) = store.data.approvals.iter_mut().find(|a| a.id == approval_id) {
                    a.status = ApprovalStatus::Expired;
                    let _ = store.save_atomic();
                }
            }
            return Err("APPROVAL_EXPIRED".to_string());
        }

        match self.execute_bypassing_approval(&approval.tool_name, &approval.args, app) {
            Ok(outcome) => {
                if let Some(store) = self.approval_store.as_mut() {
                    if let Some(a) = store.data.approvals.iter_mut().find(|a| a.id == approval_id) {
                        a.status = ApprovalStatus::Approved;
                        a.error_message = None;
                        let _ = store.save_atomic();
                    }
                }
                Ok(outcome)
            }
            Err(err) => {
                if let Some(store) = self.approval_store.as_mut() {
                    if let Some(a) = store.data.approvals.iter_mut().find(|a| a.id == approval_id) {
                        a.status = ApprovalStatus::Failed;
                        a.error_message = Some(err.clone());
                        let _ = store.save_atomic();
                    }
                }
                Err(format!("APPROVAL_EXECUTION_FAILED: {err}"))
            }
        }
    }

    pub fn reject(&mut self, approval_id: &str) -> Result<(String, Value), &'static str> {
        let store = self.approval_store.as_mut().ok_or("NO_APPROVAL_STORE")?;
        store.reject(approval_id)
    }

    /// Exposes tools list in standard MCP format: `{"tools": [{"name": "...", "description": "...", "inputSchema": {...}}]}`.
    pub fn export_mcp_tools_list(&self) -> Value {
        let mut list = Vec::new();
        let mut sorted_specs: Vec<&ToolSpec> = self.specs.values().collect();
        sorted_specs.sort_by(|a, b| a.name.cmp(&b.name));

        for spec in sorted_specs {
            list.push(json!({
                "name": spec.name,
                "description": spec.description,
                "inputSchema": spec.input_schema,
            }));
        }
        json!({ "tools": list })
    }

    /// Exposes tools in OpenAI tool calling format.
    pub fn export_openai_tools(&self) -> Vec<Value> {
        let mut list = Vec::new();
        let mut sorted_specs: Vec<&ToolSpec> = self.specs.values().collect();
        sorted_specs.sort_by(|a, b| a.name.cmp(&b.name));

        for spec in sorted_specs {
            list.push(json!({
                "type": "function",
                "function": {
                    "name": spec.name,
                    "description": spec.description,
                    "parameters": spec.input_schema
                }
            }));
        }
        list
    }

    /// Exposes tools in Anthropic messages tool calling format.
    pub fn export_anthropic_tools(&self) -> Vec<Value> {
        let mut list = Vec::new();
        let mut sorted_specs: Vec<&ToolSpec> = self.specs.values().collect();
        sorted_specs.sort_by(|a, b| a.name.cmp(&b.name));

        for spec in sorted_specs {
            list.push(json!({
                "name": spec.name,
                "description": spec.description,
                "input_schema": spec.input_schema
            }));
        }
        list
    }

    /// Exposes tools in Gemini generateContent tool calling format.
    pub fn export_gemini_tools(&self) -> Value {
        let mut decls = Vec::new();
        let mut sorted_specs: Vec<&ToolSpec> = self.specs.values().collect();
        sorted_specs.sort_by(|a, b| a.name.cmp(&b.name));

        for spec in sorted_specs {
            decls.push(json!({
                "name": spec.name,
                "description": spec.description,
                "parameters": gemini_parameter_schema(&spec.input_schema)
            }));
        }
        json!({ "functionDeclarations": decls })
    }

    pub fn is_clerk_fast_tool(name: &str) -> bool {
        matches!(
            name,
            "show_card"
                | "platform_overview"
                | "request_plan"
                | "request_answer"
                | "todo_add"
                | "ticket_list"
                | "ticket_save"
                | "decode_qr_image"
                | "read_document"
                | "web_search"
                | "get_weather"
                | "kb_search"
                | "morning_brief"
                | "feature_list"
                | "skill_list"
                | "routine_list"
                | "orchestration_status"
        ) || name.starts_with("schedule_")
            || name.starts_with("note_")
            || name.starts_with("inbox_")
            || name.starts_with("memory_")
            || name.starts_with("weather_")
            || name.starts_with("f_weather")
    }

    pub fn clerk_dispatch_tool_spec() -> ToolSpec {
        ToolSpec {
            name: "dispatch_background_task".to_string(),
            description: "Dispatches a multi-step, web-research, coding, host-workspace, routine, or widget-building task to the asynchronous background Worker so Clerk can reply immediately.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Concise task title (3-8 words)"
                    },
                    "objective": {
                        "type": "string",
                        "description": "Complete instructions for what the background Worker should accomplish"
                    },
                    "context_summary": {
                        "type": "string",
                        "description": "Relevant user context, constraints, or conversation summary"
                    }
                },
                "required": ["title", "objective"]
            }),
            risk_level: ActionRiskLevel::ReadOnly,
        }
    }

    fn collect_clerk_specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<ToolSpec> = self
            .specs
            .values()
            .filter(|s| Self::is_clerk_fast_tool(&s.name))
            .cloned()
            .collect();
        specs.push(Self::clerk_dispatch_tool_spec());
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        specs
    }

    pub fn export_clerk_openai_tools(&self) -> Vec<Value> {
        self.collect_clerk_specs()
            .into_iter()
            .map(|spec| {
                json!({
                    "type": "function",
                    "function": {
                        "name": spec.name,
                        "description": spec.description,
                        "parameters": spec.input_schema
                    }
                })
            })
            .collect()
    }

    pub fn export_clerk_anthropic_tools(&self) -> Vec<Value> {
        self.collect_clerk_specs()
            .into_iter()
            .map(|spec| {
                json!({
                    "name": spec.name,
                    "description": spec.description,
                    "input_schema": spec.input_schema
                })
            })
            .collect()
    }

    pub fn export_clerk_gemini_tools(&self) -> Value {
        let decls: Vec<Value> = self
            .collect_clerk_specs()
            .into_iter()
            .map(|spec| {
                json!({
                    "name": spec.name,
                    "description": spec.description,
                    "parameters": gemini_parameter_schema(&spec.input_schema)
                })
            })
            .collect();
        json!({ "functionDeclarations": decls })
    }
}

// Gemini parameters use OpenAPI Schema: nullable is separate from the scalar type.
fn gemini_parameter_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out: serde_json::Map<String,Value> = map.iter().map(|(k,v)| (k.clone(),gemini_parameter_schema(v))).collect();
            if let Some(types) = map.get("type").and_then(Value::as_array) {
                if types.len() == 2 && types.iter().any(|t| t == "null") {
                    if let Some(kind) = types.iter().find(|t| *t != "null") {
                        out.insert("type".to_owned(),kind.clone());
                        out.insert("nullable".to_owned(),json!(true));
                    }
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(gemini_parameter_schema).collect()),
        _ => schema.clone(),
    }
}

fn resolve_tool_time_arg(
    args: &Value,
    str_keys: &[&str],
    int_keys: &[&str],
    now: i64,
) -> Result<Option<i64>, String> {
    for key in str_keys {
        if let Some(val) = args.get(*key) {
            if let Some(raw) = val.as_str() {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed = crate::assistant::parse_flexible_datetime_utc8_ms(trimmed, now)
                    .ok_or_else(|| {
                        format!(
                            "INVALID_DATETIME: cannot parse {key}='{trimmed}'. Expected 'YYYY-MM-DD HH:mm' or 'YYYY-MM-DD'. Current local time is '{}'.",
                            crate::assistant::format_utc8_datetime(now)
                        )
                    })?;
                return Ok(Some(parsed));
            } else if !val.is_null() {
                return Err(format!(
                    "INVALID_DATETIME: {key} must be a string in 'YYYY-MM-DD HH:mm' or 'YYYY-MM-DD' format. Current local time is '{}'.",
                    crate::assistant::format_utc8_datetime(now)
                ));
            }
        }
    }
    for key in int_keys {
        if let Some(ms) = args.get(*key).and_then(Value::as_i64) {
            return Ok(Some(ms));
        }
    }
    Ok(None)
}

fn validate_not_hallucinated_year(
    ts_ms: i64,
    now: i64,
    allow_past: bool,
    field_name: &str,
) -> Result<(), String> {
    if allow_past || ts_ms <= 0 {
        return Ok(());
    }
    let (parsed_year, parsed_month, parsed_day) = crate::assistant::utc8_civil_date(ts_ms);
    let (cur_year, _, _) = crate::assistant::utc8_civil_date(now);
    if parsed_year < cur_year || parsed_year > cur_year + 5 {
        return Err(format!(
            "SCHEDULE_YEAR_OUT_OF_RANGE: {field_name} resolved to '{}' (year {parsed_year}), but current local time is '{}' (year {cur_year}). Re-call using year {cur_year} (e.g. '{cur_year:04}-{parsed_month:02}-{parsed_day:02}'), or set allow_past=true ONLY if the user explicitly requested year {parsed_year}.",
            crate::assistant::format_utc8_datetime(ts_ms),
            crate::assistant::format_utc8_datetime(now)
        ));
    }
    Ok(())
}

fn annotate_schedule_item_json(item: &bob_kernel::personal_ops::ScheduleItem) -> Result<Value, String> {
    let mut val = serde_json::to_value(item).map_err(|e| format!("SERIALIZATION_ERROR: {e}"))?;
    if let Some(obj) = val.as_object_mut() {
        let start_local = if item.start_at > 0 {
            Value::String(crate::assistant::format_utc8_datetime(item.start_at))
        } else {
            Value::Null
        };
        let end_local = item
            .end_at
            .filter(|&v| v > 0)
            .map(|v| Value::String(crate::assistant::format_utc8_datetime(v)))
            .unwrap_or(Value::Null);
        obj.insert("start_local".to_string(), start_local);
        obj.insert("end_local".to_string(), end_local);
    }
    Ok(val)
}

const DESKTOP_BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const WECHAT_MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 11; Pixel 5) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/90.0.4430.210 Mobile Safari/537.36 MicroMessenger/8.0.22.2140(0x28001633) WeChat/arm64 Weixin NetType/WIFI Language/zh_CN ABI/arm64";

fn is_valid_yt_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn extract_youtube_video_id(raw_url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw_url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "youtu.be" {
        let seg = parsed.path_segments()?.next()?;
        return is_valid_yt_id(seg).then(|| seg.to_string());
    }
    if host == "youtube.com" || host.ends_with(".youtube.com") || host == "youtube-nocookie.com" {
        let path = parsed.path();
        if path == "/watch" {
            for (k, v) in parsed.query_pairs() {
                if k == "v" && is_valid_yt_id(&v) {
                    return Some(v.into_owned());
                }
            }
        }
        for prefix in ["/shorts/", "/live/", "/embed/", "/v/"] {
            if let Some(rest) = path.strip_prefix(prefix) {
                let id = rest.split('/').next().unwrap_or("");
                if is_valid_yt_id(id) {
                    return Some(id.to_string());
                }
            }
        }
    }
    None
}

fn is_wechat_article_url(raw_url: &str) -> bool {
    reqwest::Url::parse(raw_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.eq_ignore_ascii_case("mp.weixin.qq.com")))
        .unwrap_or(false)
}

fn looks_like_html(text: &str) -> bool {
    let head = text.chars().take(600).collect::<String>().to_ascii_lowercase();
    head.contains("<!doctype html") || head.contains("<html") || head.contains("<body")
}

fn extract_json_object_after<'a>(haystack: &'a str, marker: &str) -> Option<&'a str> {
    let start_after = haystack.find(marker)? + marker.len();
    let rest = &haystack[start_after..];
    let open_rel = rest.find('{')?;
    let json_slice = &rest[open_rel..];
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;
    for (i, ch) in json_slice.char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(&json_slice[..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = input[i..].find(';') {
                if semi_rel <= 12 {
                    let entity = &input[i + 1..i + semi_rel];
                    let decoded = match entity {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" | "#39" => Some('\''),
                        "nbsp" => Some(' '),
                        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                            u32::from_str_radix(&entity[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                        }
                        _ if entity.starts_with('#') => {
                            entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                        }
                        _ => None,
                    };
                    if let Some(c) = decoded {
                        out.push(c);
                        i += semi_rel + 1;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn format_mm_ss(total_secs: u64) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn extract_attr_value(tag_attrs: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    if let Some(pos) = tag_attrs.find(&needle) {
        let rest = &tag_attrs[pos + needle.len()..];
        if let Some(end) = rest.find('"') {
            return Some(rest[..end].to_string());
        }
    }
    let needle_sq = format!("{name}='");
    if let Some(pos) = tag_attrs.find(&needle_sq) {
        let rest = &tag_attrs[pos + needle_sq.len()..];
        if let Some(end) = rest.find('\'') {
            return Some(rest[..end].to_string());
        }
    }
    None
}

fn parse_caption_xml(xml: &str, max_chars: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    let mut prev_text = String::new();
    let mut pos = 0usize;
    while pos < xml.len() && total_chars < max_chars {
        let next_text = xml[pos..].find("<text").map(|i| (pos + i, "text", "</text>"));
        let next_p = xml[pos..].find("<p ").map(|i| (pos + i, "p", "</p>"));
        let chosen = match (next_text, next_p) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some((tag_start, tag_name, close_tag)) = chosen else {
            break;
        };
        let after_open = tag_start + tag_name.len() + 1;
        let Some(gt_rel) = xml[after_open..].find('>') else {
            break;
        };
        let attrs = &xml[after_open..after_open + gt_rel];
        let content_start = after_open + gt_rel + 1;
        let Some(close_rel) = xml[content_start..].find(close_tag) else {
            break;
        };
        let raw_inner = &xml[content_start..content_start + close_rel];
        pos = content_start + close_rel + close_tag.len();

        let ts_secs = if tag_name == "text" {
            extract_attr_value(attrs, "start")
                .and_then(|s| s.parse::<f64>().ok())
                .map(|v| v.max(0.0) as u64)
                .unwrap_or(0)
        } else {
            extract_attr_value(attrs, "t")
                .and_then(|s| s.parse::<u64>().ok())
                .map(|ms| ms / 1000)
                .unwrap_or(0)
        };
        let stripped = strip_html_tags(raw_inner);
        let cleaned = decode_html_entities(&stripped)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if cleaned.is_empty() || cleaned == prev_text {
            continue;
        }
        prev_text = cleaned.clone();
        let line = format!("[{}] {}", format_mm_ss(ts_secs), cleaned);
        total_chars += line.chars().count() + 1;
        lines.push(line);
    }
    lines.join("\n")
}

fn parse_caption_json3(body: &str, max_chars: usize) -> String {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return String::new();
    };
    let Some(events) = val.get("events").and_then(Value::as_array) else {
        return String::new();
    };
    let mut lines: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    let mut prev_text = String::new();
    for ev in events {
        if total_chars >= max_chars {
            break;
        }
        let Some(segs) = ev.get("segs").and_then(Value::as_array) else {
            continue;
        };
        let mut text = String::new();
        for seg in segs {
            if let Some(u) = seg.get("utf8").and_then(Value::as_str) {
                text.push_str(u);
            }
        }
        let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if cleaned.is_empty() || cleaned == prev_text {
            continue;
        }
        prev_text = cleaned.clone();
        let ts_secs = ev.get("tStartMs").and_then(Value::as_u64).unwrap_or(0) / 1000;
        let line = format!("[{}] {}", format_mm_ss(ts_secs), cleaned);
        total_chars += line.chars().count() + 1;
        lines.push(line);
    }
    lines.join("\n")
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn remove_html_block(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while cursor < html.len() {
        let Some(rel_start) = lower[cursor..].find(&open) else {
            out.push_str(&html[cursor..]);
            break;
        };
        let start = cursor + rel_start;
        out.push_str(&html[cursor..start]);
        let Some(rel_end) = lower[start..].find(&close) else {
            break;
        };
        cursor = start + rel_end + close.len();
    }
    out
}

fn extract_readable_html_text(html: &str, is_wechat: bool, max_chars: usize) -> String {
    let scoped = if is_wechat {
        html.find("id=\"js_content\"")
            .map(|idx| &html[idx..])
            .unwrap_or(html)
    } else {
        html
    };
    let mut cleaned = scoped.to_string();
    for tag in ["script", "style", "noscript", "svg"] {
        cleaned = remove_html_block(&cleaned, tag);
    }
    for br in ["<br>", "<br/>", "<br />", "</p>", "</div>", "</li>", "</h1>", "</h2>", "</h3>", "</h4>", "</h5>", "</h6>", "</section>"] {
        cleaned = cleaned.replace(br, "\n");
    }
    let text = decode_html_entities(&strip_html_tags(&cleaned));
    let mut lines: Vec<String> = text
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    if is_wechat {
        let cutoffs = [
            "微信扫一扫可打开此内容",
            "微信扫一扫关注该公众号",
            "预览时标签不可点",
            "轻点两下取消赞",
            "轻点两下取消在看",
        ];
        if let Some(pos) = lines.iter().position(|l| cutoffs.iter().any(|k| l.contains(k))) {
            lines.truncate(pos);
        }
    }
    let joined = lines.join("\n");
    joined.chars().take(max_chars).collect()
}

fn caption_track_priority(track: &Value) -> u8 {
    let lang = track
        .get("languageCode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_auto = track
        .get("kind")
        .and_then(Value::as_str)
        .map(|k| k == "asr")
        .unwrap_or(false);
    let is_zh = lang == "zh" || lang.starts_with("zh-");
    let is_en = lang == "en" || lang.starts_with("en-");
    match (is_zh, is_en, is_auto) {
        (true, _, false) => 0,
        (_, true, false) => 1,
        (true, _, true) => 2,
        (_, true, true) => 3,
        (_, _, false) => 4,
        _ => 5,
    }
}

fn fetch_youtube_digest(video_id: &str) -> Result<(String, u16, String, usize), &'static str> {
    let canonical = format!("https://www.youtube.com/watch?v={video_id}");
    let oembed_url = format!("https://www.youtube.com/oembed?url={canonical}&format=json");
    let mut title = String::new();
    let mut author = String::new();
    let mut status = 200u16;
    let mut total_bytes = 0usize;

    if let Ok(oe) = crate::net_guard::fetch_public_text_with_ua(&oembed_url, 64 * 1024, 12_000, DESKTOP_BROWSER_UA) {
        status = oe.status;
        total_bytes += oe.bytes;
        if let Ok(v) = serde_json::from_str::<Value>(&oe.text) {
            title = v.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            author = v.get("author_name").and_then(Value::as_str).unwrap_or("").to_string();
        }
    }

    let watch_url = format!("{canonical}&hl=en");
    let mut description = String::new();
    let mut duration_secs = 0u64;
    let mut transcript = String::new();
    let mut transcript_meta = "unavailable (title/description only)".to_string();

    if let Ok(page) = crate::net_guard::fetch_public_text_with_ua(&watch_url, 1_500_000, 20_000, DESKTOP_BROWSER_UA) {
        status = page.status;
        total_bytes += page.bytes;
        if let Some(json_str) = extract_json_object_after(&page.text, "var ytInitialPlayerResponse =")
            .or_else(|| extract_json_object_after(&page.text, "ytInitialPlayerResponse ="))
        {
            if let Ok(player) = serde_json::from_str::<Value>(json_str) {
                if let Some(details) = player.get("videoDetails") {
                    if title.is_empty() {
                        title = details.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                    }
                    if author.is_empty() {
                        author = details.get("author").and_then(Value::as_str).unwrap_or("").to_string();
                    }
                    description = details
                        .get("shortDescription")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .chars()
                        .take(2_000)
                        .collect();
                    duration_secs = details
                        .get("lengthSeconds")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                }

                if let Some(tracks) = player
                    .pointer("/captions/playerCaptionsTracklistRenderer/captionTracks")
                    .and_then(Value::as_array)
                {
                    let mut best: Option<&Value> = None;
                    let mut best_rank = u8::MAX;
                    for tr in tracks {
                        let rank = caption_track_priority(tr);
                        if rank < best_rank && tr.get("baseUrl").and_then(Value::as_str).is_some() {
                            best_rank = rank;
                            best = Some(tr);
                        }
                    }
                    if let Some(track) = best {
                        if let Some(base_url) = track.get("baseUrl").and_then(Value::as_str) {
                            let lang = track.get("languageCode").and_then(Value::as_str).unwrap_or("unknown");
                            let kind = if track.get("kind").and_then(Value::as_str) == Some("asr") {
                                "auto"
                            } else {
                                "manual"
                            };
                            if let Ok(cap) = crate::net_guard::fetch_public_text_with_ua(base_url, 512 * 1024, 15_000, DESKTOP_BROWSER_UA) {
                                total_bytes += cap.bytes;
                                let parsed = if cap.text.trim_start().starts_with('{') {
                                    parse_caption_json3(&cap.text, 24_000)
                                } else {
                                    parse_caption_xml(&cap.text, 24_000)
                                };
                                if !parsed.is_empty() {
                                    transcript = parsed;
                                    transcript_meta = format!("{lang} ({kind})");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if title.is_empty() && description.is_empty() && transcript.is_empty() {
        return Err("YOUTUBE_FETCH_FAILED");
    }

    let mut out = String::new();
    out.push_str(&format!("YouTube Video: {}\n", if title.is_empty() { video_id } else { &title }));
    if !author.is_empty() {
        out.push_str(&format!("Channel: {author}\n"));
    }
    if duration_secs > 0 {
        out.push_str(&format!("Duration: {}\n", format_mm_ss(duration_secs)));
    }
    out.push_str(&format!("URL: {canonical}\n"));
    out.push_str(&format!("Transcript Source: {transcript_meta}\n"));
    if !description.is_empty() {
        out.push_str("\n--- Description ---\n");
        out.push_str(&description);
        out.push('\n');
    }
    if !transcript.is_empty() {
        out.push_str("\n--- Transcript ---\n");
        out.push_str(&transcript);
        out.push('\n');
    }
    Ok((canonical, status, out, total_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_app(dir: &Path) -> LocalApp {
        let db_path = dir.join("test_app.db");
        LocalApp::open(&db_path).expect("LocalApp::open should succeed")
    }

    #[test]
    fn calendar_patch_preserves_deadline_identity_and_rejects_stale_version() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let now = crate::now_millis();
        let due = now + 86400000;
        app.create_schedule_item_with_kind("todo-edit",None,None,"Report","todo",0,Some(due),None,"Original",now).unwrap();
        let mut bus = BobToolBus::new();
        let outcome = bus.execute("schedule_update",&json!({"id":"todo-edit","expected_version":1,"append_notes":"Plan"}),
            ToolExecutionMode::Interactive,&mut app).unwrap();
        let ToolBusOutcome::Executed { output, .. } = outcome else { panic!("not executed") };
        assert_eq!(output["end_at"],due);
        assert_eq!(output["start_at"],0);
        assert_eq!(output["notes"],"Original\n\nPlan");
        assert_eq!(app.list_schedule_items().unwrap().len(),1);
        assert!(bus.execute("schedule_update",&json!({"id":"todo-edit","expected_version":1,"notes":"stale"}),
            ToolExecutionMode::Interactive,&mut app).is_err());
        assert!(bus.execute("schedule_update",&json!({"id":"missing","expected_version":1,"notes":"x"}),
            ToolExecutionMode::Interactive,&mut app).is_err());
        bus.execute("schedule_update",&json!({"id":"todo-edit","expected_version":2,"end_time":"2030-12-15"}),
            ToolExecutionMode::Interactive,&mut app).unwrap();
        let saved = app.list_schedule_items().unwrap().remove(0);
        assert_eq!(saved.timing.due_date.as_deref(),Some("2030-12-15"));
        assert_eq!(saved.end_at,None);
        assert!(bus.export_clerk_openai_tools().iter().any(|t| t["function"]["name"]=="schedule_update"));
        let tools = bus.export_clerk_gemini_tools();
        let edit = tools["functionDeclarations"].as_array().unwrap().iter().find(|t| t["name"]=="schedule_update").unwrap();
        assert_eq!(edit["parameters"]["properties"]["start_time"]["type"],"string");
        assert_eq!(edit["parameters"]["properties"]["start_time"]["nullable"],true);
    }

    #[test]
    fn test_core_tools_registration_and_mcp_export() {
        let bus = BobToolBus::new();
        assert!(bus.get_spec("show_card").is_some());
        assert!(bus.get_spec("web_fetch").is_some());
        assert!(bus.get_spec("todo_add").is_some());
        assert!(bus.get_spec("schedule_create").is_some());
        assert!(bus.get_spec("schedule_delete").is_some());
        assert!(bus.get_spec("dispatch_to_node_session").is_some());

        let mcp = bus.export_mcp_tools_list();
        let tools = mcp.get("tools").and_then(Value::as_array).unwrap();
        assert!(tools.len() >= 8);

        let openai_tools = bus.export_openai_tools();
        assert!(openai_tools.iter().any(|t| t["function"]["name"] == "todo_add"));

        let anthropic_tools = bus.export_anthropic_tools();
        assert!(anthropic_tools.iter().any(|t| t["name"] == "todo_add"));

        let gemini_tools = bus.export_gemini_tools();
        assert!(gemini_tools["functionDeclarations"].as_array().unwrap().len() >= 8);
    }

    #[test]
    fn test_show_card_generates_structured_card() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let mut bus = BobToolBus::new();

        let args = json!({
            "title": "Beijing Weather",
            "summary": "Clear, 18C, light breeze",
            "fields": [
                { "label": "Temp", "value": "18C" },
                { "label": "Humidity", "value": "45%" }
            ],
            "items": [
                { "title": "Tomorrow", "subtitle": "Sunny", "badge": "High 20C" }
            ]
        });

        let outcome = bus
            .execute("show_card", &args, ToolExecutionMode::Interactive, &mut app)
            .unwrap();

        match outcome {
            ToolBusOutcome::Executed { output, card } => {
                assert_eq!(output["status"], "card_rendered");
                let card = card.expect("show_card should emit StructuredCard");
                assert_eq!(card.title, "Beijing Weather");
                assert_eq!(card.fields.len(), 2);
                assert_eq!(card.items.len(), 1);
            }
            _ => panic!("Expected Executed outcome for show_card"),
        }
    }

    #[test]
    fn test_graded_action_gates_interactive_pause_and_resume() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let mut bus = BobToolBus::with_approval_store(dir.path()).unwrap();

        // 1. Create a schedule item first
        let create_args = json!({
            "title": "Doctor Appointment",
            "notes": "Bring medical card"
        });
        let outcome = bus
            .execute("todo_add", &create_args, ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        let created_id = match outcome {
            ToolBusOutcome::Executed { output, .. } => output["id"].as_str().unwrap().to_string(),
            _ => panic!("Expected Executed for todo_add"),
        };

        // 2. Calling schedule_delete (SideEffect) in Interactive mode must pause with RequiresApproval
        let del_args = json!({ "id": created_id });
        let outcome = bus
            .execute("schedule_delete", &del_args, ToolExecutionMode::Interactive, &mut app)
            .unwrap();

        let approval_id = match outcome {
            ToolBusOutcome::RequiresApproval { approval } => {
                assert_eq!(approval.tool_name, "schedule_delete");
                assert_eq!(approval.status, ApprovalStatus::Pending);
                assert_eq!(approval.card.kind, "approval");
                approval.id
            }
            _ => panic!("Expected RequiresApproval for schedule_delete in Interactive mode"),
        };

        // Verify stored in approval store
        let pending = bus.approval_store.as_mut().unwrap().list_pending(crate::now_millis());
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, approval_id);

        // 3. Approve once executes and deletes the item
        let approved_outcome = bus.approve_once(&approval_id, &mut app).unwrap();
        match approved_outcome {
            ToolBusOutcome::Executed { output, .. } => {
                assert_eq!(output["id"], created_id);
            }
            _ => panic!("Expected Executed outcome after approve_once"),
        }

        // Verify the schedule item was really deleted from LocalApp
        let remaining = app.list_schedule_items().unwrap();
        assert!(!remaining.iter().any(|s| s.id == created_id));
    }

    #[test]
    fn test_unattended_routine_saves_draft_for_side_effect() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let mut bus = BobToolBus::with_approval_store(dir.path()).unwrap();

        let del_args = json!({ "id": "sched-12345" });
        let outcome = bus
            .execute("schedule_delete", &del_args, ToolExecutionMode::UnattendedRoutine, &mut app)
            .unwrap();

        match outcome {
            ToolBusOutcome::SavedAsDraft { draft } => {
                assert_eq!(draft.tool_name, "schedule_delete");
                assert_eq!(draft.card.kind, "routine_draft");
            }
            _ => panic!("Expected SavedAsDraft for SideEffect in UnattendedRoutine mode"),
        }
    }

    #[test]
    fn test_approval_rejection_returns_tool_and_args() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let mut bus = BobToolBus::with_approval_store(dir.path()).unwrap();

        let dispatch_args = json!({
            "connection_id": "conn-vps-1",
            "session_id": "sess-main",
            "stage": "release",
            "prompt": "Run cargo check"
        });

        let outcome = bus
            .execute("dispatch_to_node_session", &dispatch_args, ToolExecutionMode::Interactive, &mut app)
            .unwrap();

        let approval_id = match outcome {
            ToolBusOutcome::RequiresApproval { approval } => approval.id,
            _ => panic!("Expected RequiresApproval"),
        };

        let (tool, args) = bus.reject(&approval_id).unwrap();
        assert_eq!(tool, "dispatch_to_node_session");
        assert_eq!(args["connection_id"], "conn-vps-1");

        // Trying to approve a rejected action must fail
        assert_eq!(
            bus.approve_once(&approval_id, &mut app).unwrap_err(),
            "APPROVAL_NOT_PENDING"
        );
    }

    #[test]
    fn test_platform_overview_exposes_subscription_quotas_and_dispatch_model_schema() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let mut bus = BobToolBus::with_approval_store(dir.path()).unwrap();

        let dispatch_spec = bus.get_spec("dispatch_to_node_session").unwrap();
        assert!(
            dispatch_spec
                .input_schema
                .pointer("/properties/model")
                .is_some(),
            "dispatch_to_node_session schema must expose optional model property"
        );

        let outcome = bus
            .execute("platform_overview", &json!({}), ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        match outcome {
            ToolBusOutcome::Executed { output, .. } => {
                assert!(output.get("subscription_quotas").is_some());
                let policy = output["quota_routing_policy"].as_str().unwrap_or("");
                assert!(policy.contains("subscription"), "missing subscription policy: {policy}");
                assert!(policy.contains("OpenRouter"), "missing OpenRouter guard: {policy}");
            }
            _ => panic!("Expected Executed outcome for platform_overview"),
        }
    }

    #[test]
    fn test_routine_tools_save_trial_enable_flow() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let mut bus = BobToolBus::with_approval_store(dir.path()).unwrap();

        // 1. routine_save
        let save_args = json!({
            "id": "rtn-bus-test",
            "title": "Daily Backup",
            "prompt_instruction": "Perform daily backup",
            "recurrence": { "type": "daily", "hour": 2, "minute": 0 },
            "routine_steps": [
                { "tool_name": "inbox_capture", "description": "Capture backup note", "args": { "content": "Backup started" } }
            ]
        });
        let outcome = bus
            .execute("routine_save", &save_args, ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        match outcome {
            ToolBusOutcome::Executed { output, card } => {
                assert_eq!(output["id"], "rtn-bus-test");
                let card = card.expect("card must be present");
                assert_eq!(card.kind, "routine_draft");
            }
            _ => panic!("Expected Executed for routine_save"),
        }

        // 2. routine_enable before trial must fail with ROUTINE_TRIAL_REQUIRED
        let enable_args = json!({ "id": "rtn-bus-test", "enabled": true });
        let err = bus
            .execute("routine_enable", &enable_args, ToolExecutionMode::Interactive, &mut app)
            .unwrap_err();
        assert_eq!(err, "ROUTINE_TRIAL_REQUIRED");

        // 3. routine_trial_run
        let trial_args = json!({ "id": "rtn-bus-test" });
        let outcome = bus
            .execute("routine_trial_run", &trial_args, ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        match outcome {
            ToolBusOutcome::Executed { output, .. } => {
                assert_eq!(output["routine"]["trial_passed"], true);
                assert_eq!(output["report"]["goal_achieved"], true);
            }
            _ => panic!("Expected Executed for routine_trial_run"),
        }

        // 4. routine_enable after trial succeeds
        let outcome = bus
            .execute("routine_enable", &enable_args, ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        match outcome {
            ToolBusOutcome::Executed { output, .. } => {
                assert_eq!(output["enabled"], true);
            }
            _ => panic!("Expected Executed for routine_enable"),
        }

        // 5. routine_list
        let outcome = bus
            .execute("routine_list", &json!({}), ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        match outcome {
            ToolBusOutcome::Executed { output, .. } => {
                let routines = output["routines"].as_array().unwrap();
                assert_eq!(routines.len(), 1);
            }
            _ => panic!("Expected Executed for routine_list"),
        }
    }

    #[test]
    fn test_schedule_create_iso_string_and_year_guardrail() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_test_app(dir.path());
        let mut bus = BobToolBus::with_approval_store(dir.path()).unwrap();

        let (cur_year, _, _) = crate::assistant::utc8_civil_date(crate::now_millis());
        let valid_date = format!("{cur_year:04}-11-17");

        // 1. ISO date string succeeds seamlessly without confirmation card
        let ok_outcome = bus
            .execute(
                "schedule_create",
                &json!({
                    "title": "白鹅潭高品质现场交流会",
                    "start_time": valid_date,
                    "notes": "RMeet号：987500685"
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        match ok_outcome {
            ToolBusOutcome::Executed { output, card } => {
                assert!(card.is_none());
                assert_eq!(output["title"], "白鹅潭高品质现场交流会");
                assert_eq!(output["start_local"], format!("{cur_year:04}-11-17 09:00"));
            }
            _ => panic!("Expected Executed for schedule_create"),
        }

        // 2. schedule_list annotates items with human-readable start_local
        let list_outcome = bus
            .execute("schedule_list", &json!({}), ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        match list_outcome {
            ToolBusOutcome::Executed { output, card } => {
                assert!(card.is_none());
                let arr = output.as_array().unwrap();
                assert_eq!(arr.len(), 1);
                assert_eq!(arr[0]["start_local"], format!("{cur_year:04}-11-17 09:00"));
            }
            _ => panic!("Expected Executed for schedule_list"),
        }

        // 3. Past-year ISO string (cur_year - 3) is deterministically rejected without persisting
        let past_str = format!("{:04}-11-18 08:00", cur_year - 3);
        let past_err = bus
            .execute(
                "schedule_create",
                &json!({
                    "title": "Past Hallucination",
                    "start_time": past_str
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap_err();
        assert!(past_err.contains("SCHEDULE_YEAR_OUT_OF_RANGE"));

        // 4. Legacy 2023 epoch millis (1700265600000) is also rejected without persisting
        let legacy_err = bus
            .execute(
                "schedule_create",
                &json!({
                    "title": "Epoch Hallucination",
                    "start_at": 1700265600000_i64
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap_err();
        assert!(legacy_err.contains("SCHEDULE_YEAR_OUT_OF_RANGE"));
        assert_eq!(app.list_schedule_items().unwrap().len(), 1);

        // 5. Explicit allow_past: true permits historical events intentionally
        let allow_past_outcome = bus
            .execute(
                "schedule_create",
                &json!({
                    "title": "Historical Retrospective",
                    "start_time": past_str,
                    "allow_past": true
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        match allow_past_outcome {
            ToolBusOutcome::Executed { output, card } => {
                assert!(card.is_none());
                assert_eq!(output["start_local"], past_str);
            }
            _ => panic!("Expected Executed for allow_past schedule_create"),
        }

        // 6. Yearless shorthand "11.17" resolves to current/next year cleanly
        let short_outcome = bus
            .execute(
                "schedule_create",
                &json!({
                    "title": "Yearless Shorthand",
                    "start_time": "11.17 14:30"
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        match short_outcome {
            ToolBusOutcome::Executed { output, card } => {
                assert!(card.is_none());
                let start_local = output["start_local"].as_str().unwrap();
                assert!(start_local.ends_with("-11-17 14:30"));
                assert!(!start_local.starts_with("2023"));
            }
            _ => panic!("Expected Executed for yearless schedule_create"),
        }
    }

    #[test]
    fn test_youtube_id_and_caption_parsers() {
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/NHIq3HnokOI?is=aDECLUD4Xwuj7ak3"),
            Some("NHIq3HnokOI".to_string())
        );
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/watch?v=NHIq3HnokOI&t=30"),
            Some("NHIq3HnokOI".to_string())
        );
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/shorts/NHIq3HnokOI"),
            Some("NHIq3HnokOI".to_string())
        );
        assert_eq!(extract_youtube_video_id("https://example.com/NHIq3HnokOI"), None);

        let xml = r#"<transcript><text start="5.2" dur="2.0">Hello &amp; welcome</text><text start="75.0" dur="3.0">Next &lt;point&gt;</text></transcript>"#;
        let parsed = parse_caption_xml(xml, 1000);
        assert!(parsed.contains("[00:05] Hello & welcome"));
        assert!(parsed.contains("[01:15] Next <point>"));

        let json3 = r#"{"events":[{"tStartMs":12000,"segs":[{"utf8":"First line"}]},{"tStartMs":65000,"segs":[{"utf8":"Second "},{"utf8":"line"}]}]}"#;
        let parsed_j = parse_caption_json3(json3, 1000);
        assert!(parsed_j.contains("[00:12] First line"));
        assert!(parsed_j.contains("[01:05] Second line"));

        let wx = r#"<html><head><style>.a{color:red}</style></head><body><div id="js_content"><p>核心内容一</p><p>核心内容二</p></div><div>微信扫一扫可打开此内容</div></body></html>"#;
        let wx_text = extract_readable_html_text(wx, true, 1000);
        assert!(wx_text.contains("核心内容一"));
        assert!(wx_text.contains("核心内容二"));
        assert!(!wx_text.contains("微信扫一扫"));
        assert!(!wx_text.contains("color:red"));
    }

    #[test]
    fn test_schedule_list_and_update_bridge_external_design_platform() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex as StdMutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured_posts: Arc<StdMutex<Vec<Value>>> = Arc::new(StdMutex::new(Vec::new()));
        let posts_bg = Arc::clone(&captured_posts);

        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                let parts: Vec<&str> = req_line.split_whitespace().collect();
                let method = parts.first().copied().unwrap_or("");
                let path = parts.get(1).copied().unwrap_or("");
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.trim().split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let resp_json = if method == "GET" && path == "/api/todo" {
                    json!({
                        "items": [
                            {
                                "id": "TODO-20261010-03",
                                "title": "MUJI店铺轮廓调整",
                                "status": "待处理",
                                "priority": "P1",
                                "next_action": "核对东侧柱位尺寸"
                            },
                            {
                                "id": "TODO-20261010-99",
                                "title": "历史已完成施工图",
                                "status": "已完成",
                                "priority": "P2"
                            },
                            {
                                "id": "TODO-20261216-01",
                                "title": "自动扫描3D模型",
                                "status": "待处理",
                                "assignee_kind": "agent"
                            }
                        ]
                    })
                    .to_string()
                } else {
                    if let Ok(v) = serde_json::from_slice::<Value>(&body) {
                        posts_bg.lock().unwrap().push(v);
                    }
                    json!({
                        "ok": true,
                        "item": {
                            "id": "TODO-20261010-03",
                            "title": "MUJI店铺轮廓调整",
                            "status": "已完成",
                            "next_action": "核对东侧柱位尺寸\n\n已确认无误"
                        }
                    })
                    .to_string()
                };
                let mut s = stream;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_json.len(),
                    resp_json
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let td = tempfile::tempdir().unwrap();
        std::fs::write(
            td.path().join("external_todos.json"),
            json!({
                "sources": [{
                    "id": "longhua",
                    "label": "万象龙华",
                    "project_id": "万象龙华",
                    "list_url": format!("http://{addr}/api/todo"),
                    "upsert_url": format!("http://{addr}/api/v1/issues/upsert"),
                    "web_url": "https://map.example.com/cadence/#todo"
                }]
            })
            .to_string(),
        )
        .unwrap();

        let mut app = bob_kernel::app::LocalApp::open(&td.path().join("kernel.sqlite")).unwrap();
        let mut bus = BobToolBus::with_approval_store(td.path()).unwrap();
        bus.execute(
            "todo_add",
            &json!({ "title": "买二手 PC 替换 MiniPC" }),
            ToolExecutionMode::Interactive,
            &mut app,
        )
        .unwrap();

        // 1. Default schedule_list returns BOTH local daily todo AND open design-platform todo (excluding agent tasks & completed external items).
        let list_out = bus
            .execute("schedule_list", &json!({}), ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        let ToolBusOutcome::Executed { output, .. } = list_out else {
            panic!("expected Executed");
        };
        let arr = output.as_array().unwrap();
        assert_eq!(arr.len(), 2, "expected 1 local + 1 open external todo, got {arr:?}");
        assert!(arr.iter().any(|x| x["source_type"] == "local" && x["title"] == "买二手 PC 替换 MiniPC"));
        assert!(arr.iter().any(|x| x["source_type"] == "external" && x["source_label"] == "万象龙华" && x["id"] == "ext:longhua:TODO-20261010-03"));

        // 2. Query filter locates design-platform work item by keyword.
        let q_out = bus
            .execute("schedule_list", &json!({ "query": "MUJI" }), ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        if let ToolBusOutcome::Executed { output, .. } = q_out {
            assert_eq!(output.as_array().unwrap().len(), 1);
        }

        // 3. include_completed: true surfaces completed external history too.
        let all_out = bus
            .execute("schedule_list", &json!({ "source": "万象龙华", "include_completed": true }), ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        if let ToolBusOutcome::Executed { output, .. } = all_out {
            assert_eq!(output.as_array().unwrap().len(), 2);
        }

        // 4. schedule_update writes both appended note and status back to design platform in place.
        let upd_out = bus
            .execute(
                "schedule_update",
                &json!({
                    "id": "ext:longhua:TODO-20261010-03",
                    "append_notes": "已确认无误",
                    "status": "completed"
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        if let ToolBusOutcome::Executed { output, .. } = upd_out {
            assert_eq!(output["status"], "completed");
            assert_eq!(output["source_type"], "external");
        }
        let posts = captured_posts.lock().unwrap();
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[0]["todo_id"], "TODO-20261010-03");
        assert!(posts[0]["next_action"].as_str().unwrap().contains("已确认无误"));
        assert_eq!(posts[1]["status"], "已完成");
    }

    #[test]
    fn ticket_save_normalizes_aliases_and_links_schedule() {
        let td = tempfile::tempdir().unwrap();
        let mut app = bob_kernel::app::LocalApp::open(&td.path().join("kernel.sqlite")).unwrap();
        let mut bus = BobToolBus::with_approval_store(td.path()).unwrap();
        let future_date = crate::assistant::format_utc8_datetime(
            now_ms_for_test() + 2 * 86_400_000,
        )[..10]
            .to_owned();

        let out = bus
            .execute(
                "ticket_save",
                &json!({
                    "title": "厦门航空 MF8366 深圳宝安T3 → 天津滨海T2",
                    "category": "flight",
                    "ticket_meta": {
                        "airline": "厦门航空",
                        "flight_no": "MF8366",
                        "date": future_date,
                        "departure_time": "19:50",
                        "arrival_time": "23:15",
                        "departure_airport": "深圳宝安机场T3",
                        "arrival_airport": "天津滨海机场T2",
                        "duration": "3h25m",
                        "cabin": "经济舱",
                        "aircraft": "波音737(中)",
                        "meal": "小食",
                        "passenger": "何伟",
                        "ticket_no": "731-2325771545",
                        "frequent_flyer": "厦门航空 1600990333",
                        "price": "¥550",
                        "perks": ["优惠券赠 3张未使用", "机场美食券赠"]
                    }
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();

        let ToolBusOutcome::Executed { output, .. } = out else {
            panic!("expected Executed");
        };
        let note_body: Value =
            serde_json::from_str(output["note"]["body_markdown"].as_str().unwrap()).unwrap();
        assert_eq!(note_body["origin"], "深圳宝安机场T3");
        assert_eq!(note_body["destination"], "天津滨海机场T2");
        assert_eq!(note_body["number"], "MF8366");
        assert_eq!(note_body["coach"], "经济舱");
        assert_eq!(note_body["booking_id"], "731-2325771545");
        assert_eq!(note_body["start_time"], format!("{future_date} 19:50"));
        assert_eq!(note_body["end_time"], format!("{future_date} 23:15"));
        assert_eq!(note_body["airline"], "厦门航空");
        assert_eq!(note_body["aircraft"], "波音737(中)");
        assert_eq!(note_body["duration"], "3h25m");
        assert_eq!(note_body["price"], "¥550");

        let sched = &output["schedule"];
        assert!(sched.is_object(), "expected linked schedule item, got {sched:?}");
        let start_at = sched["start_at"].as_i64().unwrap();
        let end_at = sched["end_at"].as_i64().unwrap();
        assert_eq!(end_at - start_at, (3 * 60 + 25) * 60 * 1000);

        // Verify ticket_list returns the saved ticket and ticket_save(id=...) merges qr_payload without losing fields.
        let saved_id = output["note"]["id"].as_str().unwrap().to_string();
        let list_out = bus
            .execute("ticket_list", &json!({ "query": "MF8366" }), ToolExecutionMode::Interactive, &mut app)
            .unwrap();
        let ToolBusOutcome::Executed { output: list_val, .. } = list_out else {
            panic!("expected Executed for ticket_list");
        };
        assert_eq!(list_val["count"], 1);
        assert_eq!(list_val["tickets"][0]["id"], saved_id);

        let upd_out = bus
            .execute(
                "ticket_save",
                &json!({
                    "id": saved_id,
                    "ticket_meta": {
                        "seat": "14A",
                        "gate": "308",
                        "qr_payload": "M1HE/WEI E7312325771545 SZXTSNMF 8366 363Y014A0042"
                    }
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        let ToolBusOutcome::Executed { output: upd_val, .. } = upd_out else {
            panic!("expected Executed for ticket_save update");
        };
        let upd_body: Value =
            serde_json::from_str(upd_val["note"]["body_markdown"].as_str().unwrap()).unwrap();
        assert_eq!(upd_body["origin"], "深圳宝安机场T3");
        assert_eq!(upd_body["booking_id"], "731-2325771545");
        assert_eq!(upd_body["seat"], "14A");
        assert_eq!(upd_body["gate"], "308");
        assert_eq!(
            upd_body["qr_payload"],
            "M1HE/WEI E7312325771545 SZXTSNMF 8366 363Y014A0042"
        );
    }

    #[test]
    fn unscoped_kb_search_fails_closed() {
        let td = tempfile::tempdir().unwrap();
        let mut app = create_test_app(td.path());
        let proj_b = app.create_project("proj-b", "Project B", 100).unwrap();
        app.upsert_note(
            "note-b-secret",
            Some(&proj_b.id),
            None,
            "Beta Secret",
            "UnscopedCanary confidential beta data",
            &[],
            101,
        )
        .unwrap();

        let mut bus = BobToolBus::new();
        let err = bus
            .execute(
                "kb_search",
                &json!({ "query": "UnscopedCanary" }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap_err();
        assert!(
            err.contains("KB_SEARCH_SCOPE_REQUIRED"),
            "expected KB_SEARCH_SCOPE_REQUIRED, got: {err}"
        );
    }

    #[test]
    fn approval_card_summarizes_dispatch_and_failed_approve_stops_zombie_pending() {
        let td = tempfile::tempdir().unwrap();
        let mut app = create_test_app(td.path());
        let mut bus = BobToolBus::with_approval_store(td.path()).unwrap();

        let giant_prompt = format!("LONG_RAW_PROMPT_HEADER\n{}", "detail line ".repeat(200));
        let dispatch_args = json!({
            "connection_id": "1111222233334444555566667777888899990000aaaabbbbccccddddeeeeffff",
            "conversation_id": "assistant:test-conv",
            "project_id": "demo_proj",
            "harness": "agy",
            "model": "gemini-4-neon-high",
            "workspace": "/home/dev/demo-proj",
            "title": "Demo Handoff Task",
            "goal": "Hand off Demo project cleanly from Codex to AGY",
            "stage": "release",
            "autonomy_mode": "L1",
            "dod": ["check 1", "check 2"],
            "prompt": giant_prompt
        });

        let outcome = bus
            .execute(
                "dispatch_to_node_session",
                &dispatch_args,
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        let ToolBusOutcome::RequiresApproval { approval } = outcome else {
            panic!("expected RequiresApproval");
        };

        // Top-level summary & fields must be concise and MUST NOT dump raw prompt or 64-char hex hash
        assert!(approval.card.summary.contains("Hand off Demo project"));
        assert!(!approval.card.summary.contains("LONG_RAW_PROMPT_HEADER"));
        assert!(!approval.card.summary.contains("11112222333344445555666677778888"));
        assert!(approval.card.fields.iter().all(|f| !f.value.contains("LONG_RAW_PROMPT_HEADER")));
        assert!(approval.card.fields.iter().all(|f| f.label != "prompt" && f.label != "dod" && f.label != "conversation_id"));
        assert!(approval.card.fields.iter().any(|f| f.label == "确认进度" && f.value.contains("最终确认")));
        // Full prompt remains inspectable inside technical_detail
        assert!(approval
            .card
            .technical_detail
            .as_deref()
            .unwrap_or("")
            .contains("LONG_RAW_PROMPT_HEADER"));

        // Register a failing custom handler to simulate remote dispatch execution error
        let spec = bus.get_spec("dispatch_to_node_session").cloned().unwrap();
        bus.register_custom_tool(
            spec,
            Arc::new(|_args, _app| Err("NODE_SESSION_SETUP_FAILED: HARNESS_AUTH_REQUIRED".to_string())),
        );

        let err = bus.approve_once(&approval.id, &mut app).unwrap_err();
        assert!(
            err.contains("HARNESS_AUTH_REQUIRED"),
            "expected real error propagated, got: {err}"
        );

        // Must transition to Failed (NOT stay stuck as zombie Pending!)
        let mut store = PendingApprovalStore::open(td.path()).unwrap();
        assert!(
            store.list_pending(now_ms_for_test()).is_empty(),
            "failed approval must not remain in list_pending"
        );
        let stored = store.get(&approval.id).unwrap();
        assert_eq!(stored.status, ApprovalStatus::Failed);
        assert!(stored
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("HARNESS_AUTH_REQUIRED"));
    }

    #[test]
    fn dispatch_execute_runs_directly_while_release_requires_approval() {
        let td = tempfile::tempdir().unwrap();
        let mut app = create_test_app(td.path());
        let mut bus = BobToolBus::with_approval_store(td.path()).unwrap();
        let spec = bus.get_spec("dispatch_to_node_session").cloned().unwrap();
        bus.register_custom_tool(
            spec,
            Arc::new(|_args, _app| Ok(json!({"status": "dispatched", "session_id": "agy:demo"}))),
        );

        let exec_outcome = bus
            .execute(
                "dispatch_to_node_session",
                &json!({
                    "connection_id": "local",
                    "harness": "agy",
                    "stage": "execute",
                    "title": "Dev Task",
                    "goal": "Continue feature development",
                    "prompt": "Implement feature"
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        match exec_outcome {
            ToolBusOutcome::Executed { output, card } => {
                assert_eq!(output["status"], "dispatched");
                let c = card.expect("direct dispatch should emit concise info card");
                assert_eq!(c.kind, "info");
                assert!(c.fields.iter().all(|f| f.label != "prompt"));
            }
            other => panic!("expected Executed for non-release interactive dispatch, got {other:?}"),
        }

        let release_outcome = bus
            .execute(
                "dispatch_to_node_session",
                &json!({
                    "connection_id": "local",
                    "harness": "agy",
                    "stage": "release",
                    "title": "Prod Release",
                    "prompt": "Deploy to production"
                }),
                ToolExecutionMode::Interactive,
                &mut app,
            )
            .unwrap();
        assert!(matches!(release_outcome, ToolBusOutcome::RequiresApproval { .. }));

        let routine_outcome = bus
            .execute(
                "dispatch_to_node_session",
                &json!({
                    "connection_id": "local",
                    "harness": "agy",
                    "stage": "execute",
                    "prompt": "Routine job"
                }),
                ToolExecutionMode::UnattendedRoutine,
                &mut app,
            )
            .unwrap();
        assert!(matches!(routine_outcome, ToolBusOutcome::SavedAsDraft { .. }));
    }

    fn now_ms_for_test() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }
}
