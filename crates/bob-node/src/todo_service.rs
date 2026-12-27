//! Shared application boundary for external transports. No arbitrary RPC forwarding.
use crate::NodeContext;
use serde_json::{json, Value};

pub(crate) fn execute(
    ctx: &mut NodeContext,
    actor: &str,
    projects: &[String],
    read: bool,
    create: bool,
    update: bool,
    unassigned: bool,
    name: &str,
    a: &Value,
    now: i64,
) -> Result<Value, &'static str> {
    let obj = a.as_object().ok_or("BOT_ARGUMENTS_INVALID")?;
    let fields: &[&str] = match name {
        "bob_todos" if read => &["project_id", "source", "query", "status", "include_completed", "offset"],
        "bob_todo_create" if create => &[
            "project_id",
            "source",
            "request_id",
            "title",
            "start_at",
            "due_at",
            "start_time",
            "due_time",
            "notes",
            "priority",
            "location",
            "counterparty",
            "timing",
        ],
        "bob_todo_update" if update => &[
            "id",
            "request_id",
            "expected_version",
            "project_id",
            "title",
            "status",
            "start_at",
            "due_at",
            "due_time",
            "notes",
            "append_notes",
            "priority",
            "location",
            "counterparty",
            "timing",
        ],
        _ => return Err("BOT_SCOPE_DENIED"),
    };
    if obj.keys().any(|k| !fields.contains(&k.as_str())) {
        return Err("BOT_ARGUMENTS_INVALID");
    }

    if name == "bob_todo_update" {
        let id = a.get("id").and_then(Value::as_str).ok_or("BOT_ARGUMENTS_INVALID")?;
        if bob_runtime::external_todos::parse_external_schedule_id(id).is_some() {
            if !unassigned {
                return Err("BOT_SCOPE_DENIED");
            }
            let dir = &ctx.runtime.data_dir;
            let mut edit_patch = serde_json::Map::new();
            if let Some(title) = a.get("title").and_then(Value::as_str) {
                edit_patch.insert("title".to_owned(), json!(title));
            }
            if let Some(priority) = a.get("priority").and_then(Value::as_str) {
                edit_patch.insert("priority".to_owned(), json!(priority));
            }
            if let Some(loc) = a.get("location").and_then(Value::as_str) {
                edit_patch.insert("location".to_owned(), json!(loc));
            }
            if let Some(cp) = a.get("counterparty").and_then(Value::as_str) {
                edit_patch.insert("counterparty".to_owned(), json!(cp));
            }
            if let Some(notes) = a.get("notes").and_then(Value::as_str) {
                edit_patch.insert("notes".to_owned(), json!(notes));
            } else if let Some(extra) = a
                .get("append_notes")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let existing_notes = bob_runtime::external_todos::fetch_external_schedules(dir)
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
            if let Some(due_v) = a.get("due_time") {
                let due = if due_v.is_null() {
                    Value::Null
                } else {
                    let raw = due_v.as_str().ok_or("BOT_ARGUMENTS_INVALID")?;
                    json!(raw.chars().take(10).collect::<String>())
                };
                edit_patch.insert("timing".to_owned(), json!({ "due_date": due }));
            }
            let mut last_result: Option<Value> = None;
            if !edit_patch.is_empty() {
                last_result = bob_runtime::external_todos::update_external_schedule_edit(
                    dir,
                    id,
                    &Value::Object(edit_patch),
                    now,
                )
                .map_err(|_| "BOT_TODO_DENIED_OR_REQUEST_CONFLICT")?;
            }
            if let Some(st) = a.get("status").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                last_result = bob_runtime::external_todos::update_external_schedule_status(dir, id, st, now)
                    .map_err(|_| "BOT_TODO_DENIED_OR_REQUEST_CONFLICT")?;
            }
            return last_result.ok_or("BOT_ARGUMENTS_INVALID");
        }
        return ctx
            .app
            .update_bot_todo(actor, projects, unassigned, a, now)
            .map_err(|_| "BOT_TODO_DENIED_OR_REQUEST_CONFLICT");
    }

    if name == "bob_todo_create" {
        let target_source = a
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
            if !unassigned {
                return Err("BOT_SCOPE_DENIED");
            }
            return bob_runtime::external_todos::create_external_schedule_item(
                &ctx.runtime.data_dir,
                src,
                a,
                now,
            )
            .map_err(|_| "BOT_TODO_DENIED_OR_REQUEST_CONFLICT");
        }
    }

    let project = match a.get("project_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(v)) if projects.contains(v) => Some(v.as_str()),
        _ => return Err("BOT_SCOPE_DENIED"),
    };
    if project.is_none() && !unassigned && (name == "bob_todo_create" || a.get("project_id").is_some()) {
        return Err("BOT_SCOPE_DENIED");
    }

    if name == "bob_todos" {
        let offset = match a.get("offset") {
            None => 0,
            Some(v) => v
                .as_u64()
                .filter(|v| *v <= 100000)
                .ok_or("BOT_ARGUMENTS_INVALID")? as usize,
        };
        let source_filter = a
            .get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("all")
            .to_ascii_lowercase();
        let status_filter = a
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let query_filter = a
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let include_completed = a
            .get("include_completed")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let mut combined: Vec<Value> = Vec::new();
        if source_filter != "external" {
            let all = ctx.app.list_schedule_items().map_err(|_| "BOT_READ_FAILED")?;
            let mut rows = all
                .into_iter()
                .filter(|r| {
                    r.kind == "todo"
                        && match project {
                            Some(id) => r.project_id.as_deref() == Some(id),
                            None if a.get("project_id").is_some() => r.project_id.is_none() && unassigned,
                            None => r.project_id.as_ref().map_or(unassigned, |id| projects.contains(id)),
                        }
                })
                .collect::<Vec<_>>();
            rows.sort_by(|x, y| x.created_at.cmp(&y.created_at).then(x.id.cmp(&y.id)));
            for r in rows {
                combined.push(json!({
                    "id": r.id,
                    "project_id": r.project_id,
                    "source_type": "local",
                    "source_label": "日常/本地",
                    "title": r.title,
                    "start_at": if r.start_at == 0 { None } else { Some(r.start_at) },
                    "due_at": r.end_at,
                    "notes": r.notes,
                    "status": r.status,
                    "version": r.version,
                    "updated_at": r.updated_at,
                    "created_at": r.created_at,
                    "timing": r.timing
                }));
            }
        }

        let allow_external = unassigned && a.get("project_id").is_none() && source_filter != "local";
        if allow_external {
            for mut ext in bob_runtime::external_todos::fetch_external_schedules(&ctx.runtime.data_dir) {
                if let Some(obj) = ext.as_object_mut() {
                    obj.insert("source_type".to_owned(), json!("external"));
                }
                combined.push(ext);
            }
        }

        let filtered: Vec<Value> = combined
            .into_iter()
            .filter(|item| {
                let is_ext = item.get("source_type").and_then(Value::as_str) == Some("external");
                if !matches!(source_filter.as_str(), "all" | "local" | "external") {
                    let label = item.get("source_label").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                    let proj = item.get("project_id").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                    let iid = item.get("id").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                    if !label.contains(&source_filter)
                        && !proj.contains(&source_filter)
                        && !iid.starts_with(&format!("ext:{source_filter}:"))
                    {
                        return false;
                    }
                }
                let st = item.get("status").and_then(Value::as_str).unwrap_or("scheduled").to_ascii_lowercase();
                let closed = matches!(st.as_str(), "completed" | "cancelled");
                match status_filter.as_deref() {
                    Some("all") => {}
                    Some("open") => {
                        if closed {
                            return false;
                        }
                    }
                    Some(exact) => {
                        if st != exact {
                            return false;
                        }
                    }
                    None => {
                        if is_ext && !include_completed && closed {
                            return false;
                        }
                    }
                }
                if let Some(ref q) = query_filter {
                    let hay = format!(
                        "{} {} {} {}",
                        item.get("id").and_then(Value::as_str).unwrap_or(""),
                        item.get("title").and_then(Value::as_str).unwrap_or(""),
                        item.get("notes").and_then(Value::as_str).unwrap_or(""),
                        item.get("source_label").and_then(Value::as_str).unwrap_or("")
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(q) {
                        return false;
                    }
                }
                true
            })
            .collect();

        let total = filtered.len();
        let items: Vec<Value> = filtered.into_iter().skip(offset).take(100).collect();
        return Ok(json!({
            "todos": items,
            "total": total,
            "next_offset": if offset.saturating_add(100) < total { Some(offset + 100) } else { None }
        }));
    }

    let request = a["request_id"].as_str().ok_or("BOT_ARGUMENTS_INVALID")?;
    let title = a["title"].as_str().ok_or("BOT_ARGUMENTS_INVALID")?;
    let optional_time = |ms_key: &str, iso_key: &str| -> Result<Option<i64>, &'static str> {
        match a.get(ms_key) {
            Some(Value::Null) | None => {}
            Some(v) => return v.as_i64().filter(|v| *v > 0).map(Some).ok_or("BOT_ARGUMENTS_INVALID"),
        }
        match a.get(iso_key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    Ok(None)
                } else {
                    bob_runtime::assistant::parse_flexible_datetime_utc8_ms(t, now)
                        .map(Some)
                        .ok_or("BOT_ARGUMENTS_INVALID")
                }
            }
            _ => Err("BOT_ARGUMENTS_INVALID"),
        }
    };
    let start = optional_time("start_at", "start_time")?;
    let mut due = optional_time("due_at", "due_time")?;
    let mut timing: bob_kernel::personal_ops::ScheduleTiming =
        serde_json::from_value(a.get("timing").cloned().unwrap_or(json!({})))
            .map_err(|_| "BOT_ARGUMENTS_INVALID")?;
    if timing.due_date.is_none() {
        if let Some(raw_due) = a.get("due_time").and_then(Value::as_str).map(str::trim).filter(|s| s.len() == 10) {
            timing.due_date = Some(raw_due.to_owned());
            due = None;
        }
    }
    let notes = match a.get("notes") {
        None => "",
        Some(v) => v.as_str().ok_or("BOT_ARGUMENTS_INVALID")?,
    };
    ctx.app
        .create_bot_todo_timed(actor, request, projects, project, title, start, due, notes, timing, now)
        .map_err(|_| "BOT_TODO_DENIED_OR_REQUEST_CONFLICT")
}
