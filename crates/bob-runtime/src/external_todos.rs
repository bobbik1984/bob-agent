use reqwest;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CACHE_TTL: Duration = Duration::from_secs(30);
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIG_FILENAME: &str = "external_todos.json";

#[derive(Debug, Clone, Deserialize)]
struct ExternalTodosConfig {
    #[serde(default)]
    sources: Vec<ExternalSourceConfig>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
struct ExternalSourceConfig {
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    project_id: Option<String>,
    list_url: String,
    #[serde(default)]
    upsert_url: Option<String>,
    #[serde(default)]
    web_url: Option<String>,
    #[serde(default)]
    auth_token: Option<String>,
    #[serde(default = "default_true")]
    exclude_agent_tasks: bool,
}

#[derive(Debug, Clone)]
struct CachedSource {
    fetched_at: Instant,
    items: Vec<Value>,
}

fn cache_store() -> &'static Mutex<HashMap<String, CachedSource>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedSource>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(data_dir: &Path, source_id: &str) -> String {
    format!("{}::{}", data_dir.display(), source_id)
}

fn invalidate_cache(data_dir: &Path, source_id: &str) {
    if let Ok(mut store) = cache_store().lock() {
        store.remove(&cache_key(data_dir, source_id));
    }
}

fn is_valid_source_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn load_sources(data_dir: &Path) -> Vec<ExternalSourceConfig> {
    let path: PathBuf = data_dir.join(CONFIG_FILENAME);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(cfg) = serde_json::from_str::<ExternalTodosConfig>(&raw) else {
        return Vec::new();
    };
    cfg.sources
        .into_iter()
        .filter(|s| is_valid_source_id(s.id.trim()) && !s.list_url.trim().is_empty())
        .map(|mut s| {
            s.id = s.id.trim().to_owned();
            s.label = if s.label.trim().is_empty() {
                s.id.clone()
            } else {
                s.label.trim().to_owned()
            };
            s.list_url = s.list_url.trim().to_owned();
            s.upsert_url = s
                .upsert_url
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            s.web_url = s
                .web_url
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            s.auth_token = s
                .auth_token
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            s.project_id = s
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);
            s
        })
        .collect()
}

pub fn parse_external_schedule_id(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("ext:")?;
    let (source_id, ext_id) = rest.split_once(':')?;
    if !is_valid_source_id(source_id) || ext_id.trim().is_empty() {
        return None;
    }
    Some((source_id, ext_id.trim()))
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Converts a civil YYYY-MM-DD [HH:MM] UTC+8 timestamp into Unix epoch millis without external crates.
fn parse_cst_datetime_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.len() < 10 {
        return None;
    }
    let (date_part, time_part) = if let Some((d, t)) = trimmed.split_once(' ') {
        (d, Some(t))
    } else if let Some((d, t)) = trimmed.split_once('T') {
        (d, Some(t))
    } else {
        (trimmed, None)
    };
    let mut dp = date_part.split('-');
    let year: i64 = dp.next()?.parse().ok()?;
    let month: u32 = dp.next()?.parse().ok()?;
    let day: u32 = dp.next()?.parse().ok()?;
    if dp.next().is_some() || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }

    let (hour, minute) = if let Some(t) = time_part {
        let hh_mm = t.split(['+', 'Z']).next().unwrap_or(t);
        let mut tp = hh_mm.split(':');
        let h: i64 = tp.next()?.parse().ok()?;
        let m: i64 = tp.next()?.parse().ok()?;
        if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
            return None;
        }
        (h, m)
    } else {
        (0, 0)
    };

    let mut days: i64 = 0;
    if year >= 1970 {
        for y in 1970..year {
            days += if is_leap_year(y) { 366 } else { 365 };
        }
    } else {
        for y in year..1970 {
            days -= if is_leap_year(y) { 366 } else { 365 };
        }
    }
    for m in 1..month {
        days += i64::from(days_in_month(year, m));
    }
    days += i64::from(day - 1);
    let secs = days * 86_400 + hour * 3_600 + minute * 60 - 8 * 3_600;
    Some(secs * 1000)
}

fn normalize_due_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() != 10 {
        return None;
    }
    let _ = parse_cst_datetime_ms(trimmed)?;
    Some(trimmed.to_owned())
}

fn map_external_status(raw: &str) -> &'static str {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "completed" | "done" => "completed",
        "cancelled" | "canceled" => "cancelled",
        "in_progress" => "in_progress",
        _ => match trimmed {
            "已完成" => "completed",
            "已取消" => "cancelled",
            "进行中" => "in_progress",
            _ => "scheduled",
        },
    }
}

fn to_external_status(status: &str) -> Option<&'static str> {
    match status.trim().to_ascii_lowercase().as_str() {
        "completed" | "done" => Some("已完成"),
        "cancelled" | "canceled" => Some("已取消"),
        "in_progress" => Some("进行中"),
        "scheduled" => Some("待处理"),
        _ => None,
    }
}

fn non_empty_field<'a>(item: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = item.get(*k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn classify_external_assignee_kind(raw: &Value) -> &'static str {
    if let Some(explicit) = non_empty_field(raw, &["assignee_kind", "assigneeKind", "执行主体"]) {
        let lower = explicit.to_ascii_lowercase();
        if matches!(lower.as_str(), "agent" | "ai" | "bob" | "bot" | "auto") {
            return "agent";
        }
        if matches!(lower.as_str(), "human" | "user" | "person") {
            return "human";
        }
    }
    let counterparty = non_empty_field(raw, &["对接方", "counterparty"]).unwrap_or("");
    let title = non_empty_field(raw, &["事项简称", "title"]).unwrap_or("");
    let notes = non_empty_field(raw, &["备注", "note", "具体内容", "description"]).unwrap_or("");
    let combined = format!("{counterparty} {title} {notes}");
    if combined.contains("仅模型几何清理")
        || counterparty.contains("BIM 模型整合方")
        || (title.contains("Place Holder") && title.contains("模型") && title.contains("修剪"))
    {
        return "agent";
    }
    "human"
}

fn map_external_item(source: &ExternalSourceConfig, raw: &Value) -> Option<Value> {
    let ext_id = non_empty_field(raw, &["待办编号", "todo_id", "id"])?;
    let title = non_empty_field(raw, &["事项简称", "title", "具体内容", "description"])?;
    let status = map_external_status(
        non_empty_field(raw, &["状态", "status"]).unwrap_or("待处理"),
    );
    let priority = non_empty_field(raw, &["优先级", "priority"]).map(|p| p.to_ascii_uppercase());
    let due_date = non_empty_field(raw, &["截止日期", "due_date"]).and_then(normalize_due_date);
    let location = non_empty_field(raw, &["涉及楼层/区域", "floor", "location"]);
    let counterparty = non_empty_field(raw, &["对接方", "counterparty"]);
    let next_action = non_empty_field(raw, &["下一步动作", "next_action"]);
    let description = non_empty_field(raw, &["具体内容", "description"]);
    let note_extra = non_empty_field(raw, &["备注", "note"]);

    let mut notes_parts = Vec::new();
    if let Some(next_act) = next_action {
        notes_parts.push(next_act.to_owned());
    }
    if let Some(desc) = description {
        if Some(desc) != next_action && desc != title {
            notes_parts.push(desc.to_owned());
        }
    }
    if let Some(extra) = note_extra {
        if !extra.is_empty() {
            notes_parts.push(extra.to_owned());
        }
    }
    let notes = notes_parts.join(" | ");

    let created_at = non_empty_field(raw, &["创建时间", "created_at"])
        .and_then(parse_cst_datetime_ms)
        .unwrap_or(0);
    let updated_at = non_empty_field(raw, &["更新时间", "updated_at"])
        .and_then(parse_cst_datetime_ms)
        .unwrap_or(created_at);

    let timing = match due_date {
        Some(ref d) => json!({ "due_date": d, "time_zone": "Asia/Shanghai" }),
        None => json!({}),
    };

    Some(json!({
        "id": format!("ext:{}:{}", source.id, ext_id),
        "project_id": source.project_id,
        "title": title,
        "kind": "todo",
        "assignee_kind": classify_external_assignee_kind(raw),
        "status": status,
        "priority": priority,
        "start_at": Value::Null,
        "end_at": Value::Null,
        "timing": timing,
        "notes": notes,
        "location": location,
        "counterparty": counterparty,
        "source_label": source.label,
        "external_id": ext_id,
        "external_url": source.web_url,
        "acceptance": "external",
        "version": 1,
        "created_at": created_at,
        "updated_at": updated_at,
    }))
}

fn build_http_client() -> Result<reqwest::blocking::Client, &'static str> {
    reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent("BobOnlineTodoBridge/1.0")
        .build()
        .map_err(|_| "EXTERNAL_TODO_CLIENT_ERROR")
}

fn fetch_source_items(data_dir: &Path, source: &ExternalSourceConfig) -> Vec<Value> {
    let key = cache_key(data_dir, &source.id);
    if let Ok(store) = cache_store().lock() {
        if let Some(cached) = store.get(&key) {
            if cached.fetched_at.elapsed() < CACHE_TTL {
                return cached.items.clone();
            }
        }
    }

    let client = match build_http_client() {
        Ok(c) => c,
        Err(_) => {
            return cache_store()
                .lock()
                .ok()
                .and_then(|s| s.get(&key).map(|c| c.items.clone()))
                .unwrap_or_default();
        }
    };

    let mut req = client.get(&source.list_url);
    if let Some(ref tok) = source.auth_token {
        req = req.bearer_auth(tok);
    }

    let fetched = req.send().ok().and_then(|resp| {
        if !resp.status().is_success() {
            return None;
        }
        let body: Value = resp.json().ok()?;
        let arr = body
            .get("items")
            .and_then(Value::as_array)
            .or_else(|| body.as_array())?;
        let mapped: Vec<Value> = arr
            .iter()
            .filter_map(|item| map_external_item(source, item))
            .collect();
        Some(mapped)
    });

    match fetched {
        Some(items) => {
            if let Ok(mut store) = cache_store().lock() {
                store.insert(
                    key,
                    CachedSource {
                        fetched_at: Instant::now(),
                        items: items.clone(),
                    },
                );
            }
            items
        }
        None => cache_store()
            .lock()
            .ok()
            .and_then(|s| s.get(&key).map(|c| c.items.clone()))
            .unwrap_or_default(),
    }
}

pub fn fetch_external_schedules(data_dir: &Path) -> Vec<Value> {
    let sources = load_sources(data_dir);
    if sources.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for source in &sources {
        for item in fetch_source_items(data_dir, source) {
            if source.exclude_agent_tasks
                && item.get("assignee_kind").and_then(Value::as_str) == Some("agent")
            {
                continue;
            }
            out.push(item);
        }
    }
    out
}

/// Exposes external agent/3D automation tickets separately from personal Human Todos (`BOB-D-024`).
#[allow(dead_code)]
pub fn fetch_external_agent_jobs(data_dir: &Path) -> Vec<Value> {
    let sources = load_sources(data_dir);
    if sources.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for source in &sources {
        for item in fetch_source_items(data_dir, source) {
            if item.get("assignee_kind").and_then(Value::as_str) == Some("agent") {
                out.push(item);
            }
        }
    }
    out
}

fn post_upsert(
    data_dir: &Path,
    source: &ExternalSourceConfig,
    payload: Value,
) -> Result<Value, &'static str> {
    let url = source
        .upsert_url
        .as_deref()
        .ok_or("EXTERNAL_TODO_READ_ONLY")?;
    let client = build_http_client()?;
    let mut req = client.post(url).json(&payload);
    if let Some(ref tok) = source.auth_token {
        req = req.bearer_auth(tok);
    }
    let resp = req.send().map_err(|_| "SCHEDULE_UPDATE_FAILED")?;
    if !resp.status().is_success() {
        return Err("SCHEDULE_UPDATE_FAILED");
    }
    let body: Value = resp.json().unwrap_or_else(|_| json!({}));
    invalidate_cache(data_dir, &source.id);
    Ok(body)
}

pub fn update_external_schedule_status(
    data_dir: &Path,
    id: &str,
    status: &str,
    now_ms: i64,
) -> Result<Option<Value>, &'static str> {
    let Some((source_id, ext_id)) = parse_external_schedule_id(id) else {
        return Ok(None);
    };
    let zh_status = to_external_status(status).ok_or("SCHEDULE_UPDATE_FAILED")?;
    let sources = load_sources(data_dir);
    let source = sources
        .into_iter()
        .find(|s| s.id == source_id)
        .ok_or("SCHEDULE_UPDATE_FAILED")?;

    let body = post_upsert(
        data_dir,
        &source,
        json!({
            "todo_id": ext_id,
            "status": zh_status,
            "agent_id": "bob-online",
            "reason": "Status updated from Bob Todo UI",
        }),
    )?;

    if let Some(raw_item) = body.get("item") {
        if let Some(mapped) = map_external_item(&source, raw_item) {
            return Ok(Some(mapped));
        }
    }
    Ok(Some(json!({
        "id": id,
        "status": map_external_status(zh_status),
        "updated_at": now_ms,
    })))
}

pub fn list_external_source_summaries(data_dir: &Path) -> Vec<Value> {
    load_sources(data_dir)
        .into_iter()
        .map(|s| {
            json!({
                "id": s.id,
                "label": s.label,
                "project_id": s.project_id,
                "writable": s.upsert_url.is_some(),
                "web_url": s.web_url,
            })
        })
        .collect()
}

fn find_source_by_selector(data_dir: &Path, selector: &str) -> Result<ExternalSourceConfig, &'static str> {
    let sources = load_sources(data_dir);
    let q = selector.trim().to_ascii_lowercase();
    if q.is_empty() || q == "external" {
        let writable: Vec<ExternalSourceConfig> = sources
            .into_iter()
            .filter(|s| s.upsert_url.is_some())
            .collect();
        if writable.len() == 1 {
            return Ok(writable.into_iter().next().unwrap());
        }
        return Err("EXTERNAL_TODO_SOURCE_AMBIGUOUS");
    }
    sources
        .into_iter()
        .find(|s| {
            s.id.to_ascii_lowercase() == q
                || s.label.to_ascii_lowercase() == q
                || s.label.to_ascii_lowercase().contains(&q)
                || s.project_id
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase() == q)
        })
        .ok_or("EXTERNAL_TODO_SOURCE_NOT_FOUND")
}

pub fn create_external_schedule_item(
    data_dir: &Path,
    source_selector: &str,
    args: &Value,
    now_ms: i64,
) -> Result<Value, &'static str> {
    let source = find_source_by_selector(data_dir, source_selector)?;
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("MISSING_TITLE")?;

    let mut payload = serde_json::Map::new();
    payload.insert("title".to_owned(), json!(title));
    let zh_status = args
        .get("status")
        .and_then(Value::as_str)
        .and_then(to_external_status)
        .unwrap_or("待处理");
    payload.insert("status".to_owned(), json!(zh_status));
    let priority = args
        .get("priority")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| "P2".to_owned());
    payload.insert("priority".to_owned(), json!(priority));
    if let Some(loc) = args
        .get("location")
        .or_else(|| args.get("floor"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        payload.insert("floor".to_owned(), json!(loc));
    }
    if let Some(cp) = args
        .get("counterparty")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        payload.insert("counterparty".to_owned(), json!(cp));
    }
    if let Some(notes) = args
        .get("notes")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        payload.insert("next_action".to_owned(), json!(notes));
    }
    if let Some(raw_due) = args
        .get("due_time")
        .or_else(|| args.get("due_date"))
        .or_else(|| args.get("end_time"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let date_part: String = raw_due.chars().take(10).collect();
        if let Some(clean) = normalize_due_date(&date_part) {
            payload.insert("due_date".to_owned(), json!(clean));
        }
    }
    payload.insert("agent_id".to_owned(), json!("bob-online"));
    payload.insert("reason".to_owned(), json!("Created from Bob Main Assistant"));

    let body = post_upsert(data_dir, &source, Value::Object(payload))?;
    if let Some(raw_item) = body.get("item") {
        if let Some(mut mapped) = map_external_item(&source, raw_item) {
            if let Some(obj) = mapped.as_object_mut() {
                obj.insert("source_type".to_owned(), json!("external"));
            }
            return Ok(mapped);
        }
    }
    let fallback_ext_id = body
        .get("todo_id")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("created");
    Ok(json!({
        "id": format!("ext:{}:{}", source.id, fallback_ext_id),
        "external_id": fallback_ext_id,
        "source_type": "external",
        "source_label": source.label,
        "project_id": source.project_id,
        "title": title,
        "status": map_external_status(zh_status),
        "priority": priority,
        "created_at": now_ms,
        "updated_at": now_ms,
    }))
}

pub fn update_external_schedule_edit(
    data_dir: &Path,
    id: &str,
    args: &Value,
    now_ms: i64,
) -> Result<Option<Value>, &'static str> {
    let Some((source_id, ext_id)) = parse_external_schedule_id(id) else {
        return Ok(None);
    };
    let sources = load_sources(data_dir);
    let source = sources
        .into_iter()
        .find(|s| s.id == source_id)
        .ok_or("SCHEDULE_UPDATE_FAILED")?;

    let mut patch = serde_json::Map::new();
    patch.insert("todo_id".to_owned(), json!(ext_id));
    patch.insert("agent_id".to_owned(), json!("bob-online"));
    patch.insert(
        "reason".to_owned(),
        json!("Edited from Bob Todo UI"),
    );

    if let Some(title) = args.get("title").and_then(Value::as_str) {
        let clean = title.trim();
        if clean.is_empty() {
            return Err("SCHEDULE_UPDATE_FAILED");
        }
        patch.insert("title".to_owned(), json!(clean));
    }
    if let Some(notes) = args.get("notes").and_then(Value::as_str) {
        patch.insert("next_action".to_owned(), json!(notes.trim()));
    }
    if let Some(priority) = args
        .get("priority")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        patch.insert("priority".to_owned(), json!(priority.to_ascii_uppercase()));
    }
    if let Some(loc) = args
        .get("location")
        .or_else(|| args.get("floor"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        patch.insert("floor".to_owned(), json!(loc));
    }
    if let Some(cp) = args
        .get("counterparty")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        patch.insert("counterparty".to_owned(), json!(cp));
    }
    if let Some(timing) = args.get("timing").and_then(Value::as_object) {
        if let Some(due_val) = timing.get("due_date") {
            match due_val.as_str() {
                Some(s) if !s.trim().is_empty() => {
                    let clean = normalize_due_date(s).ok_or("SCHEDULE_UPDATE_FAILED")?;
                    patch.insert("due_date".to_owned(), json!(clean));
                }
                _ => {
                    patch.insert("due_date".to_owned(), json!(""));
                }
            }
        }
    }

    let body = post_upsert(data_dir, &source, Value::Object(patch))?;
    if let Some(raw_item) = body.get("item") {
        if let Some(mapped) = map_external_item(&source, raw_item) {
            return Ok(Some(mapped));
        }
    }
    Ok(Some(json!({
        "id": id,
        "updated_at": now_ms,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex as StdMutex};
    use tempfile::TempDir;

    fn read_http_req(stream: &mut std::net::TcpStream) -> (String, String, String) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        reader.read_line(&mut req_line).unwrap();
        let parts: Vec<&str> = req_line.split_whitespace().collect();
        let method = parts.first().copied().unwrap_or("").to_owned();
        let path = parts.get(1).copied().unwrap_or("").to_owned();
        let mut content_len = 0usize;
        let mut auth = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some((k, v)) = trimmed.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_len = v.trim().parse().unwrap_or(0);
                } else if k.eq_ignore_ascii_case("authorization") {
                    auth = v.trim().to_owned();
                }
            }
        }
        let mut body = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut body).unwrap();
        }
        (method, format!("{path}|{auth}"), String::from_utf8_lossy(&body).into_owned())
    }

    #[test]
    fn external_todos_fetch_cache_and_in_place_writeback() {
        let tmp = TempDir::new().unwrap();
        assert!(fetch_external_schedules(tmp.path()).is_empty());

        let state = Arc::new(StdMutex::new(json!({
            "待办编号": "TODO-20261206-01",
            "事项简称": "L632 外摆空间布置方案",
            "优先级": "P1",
            "状态": "待处理",
            "截止日期": "2026-12-06",
            "对接方": "设计院",
            "涉及楼层/区域": "L6",
            "下一步动作": "深化布置图",
            "创建时间": "2026-12-06 10:00",
            "更新时间": "2026-12-06 10:30"
        })));
        let calls = Arc::new(StdMutex::new(Vec::<String>::new()));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st_srv = Arc::clone(&state);
        let calls_srv = Arc::clone(&calls);

        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let (method, path_auth, body_str) = read_http_req(&mut stream);
                calls_srv.lock().unwrap().push(format!("{method}:{path_auth}"));
                let resp_json = if method == "GET" {
                    let cur = st_srv.lock().unwrap().clone();
                    json!({ "items": [cur] })
                } else {
                    let patch: Value = serde_json::from_str(&body_str).unwrap();
                    if patch.get("todo_id").is_none() {
                        let new_item = json!({
                            "待办编号": "TODO-20261227-01",
                            "事项简称": patch.get("title").and_then(Value::as_str).unwrap_or(""),
                            "优先级": patch.get("priority").and_then(Value::as_str).unwrap_or("P2"),
                            "状态": patch.get("status").and_then(Value::as_str).unwrap_or("待处理"),
                            "截止日期": patch.get("due_date").and_then(Value::as_str).unwrap_or(""),
                            "涉及楼层/区域": patch.get("floor").and_then(Value::as_str).unwrap_or(""),
                            "对接方": patch.get("counterparty").and_then(Value::as_str).unwrap_or(""),
                            "下一步动作": patch.get("next_action").and_then(Value::as_str).unwrap_or(""),
                            "创建时间": "2026-12-27 18:00",
                            "更新时间": "2026-12-27 18:00"
                        });
                        json!({ "ok": true, "item": new_item })
                    } else {
                        let mut cur = st_srv.lock().unwrap();
                        if let Some(st) = patch.get("status").and_then(Value::as_str) {
                            cur["状态"] = json!(st);
                        }
                        if let Some(dd) = patch.get("due_date").and_then(Value::as_str) {
                            cur["截止日期"] = json!(dd);
                        }
                        if let Some(t) = patch.get("title").and_then(Value::as_str) {
                            cur["事项简称"] = json!(t);
                        }
                        if let Some(pr) = patch.get("priority").and_then(Value::as_str) {
                            cur["优先级"] = json!(pr);
                        }
                        json!({ "ok": true, "item": cur.clone() })
                    }
                };
                let body = resp_json.to_string();
                let raw = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(raw.as_bytes());
            }
        });

        let cfg = json!({
            "sources": [{
                "id": "longhua",
                "label": "万象龙华",
                "project_id": "crwork",
                "list_url": format!("http://{addr}/api/todo"),
                "upsert_url": format!("http://{addr}/api/v1/issues/upsert"),
                "web_url": "https://map.example.com/cadence/#todo",
                "auth_token": "test-only-token"
            }]
        });
        std::fs::write(tmp.path().join(CONFIG_FILENAME), cfg.to_string()).unwrap();

        let items = fetch_external_schedules(tmp.path());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], "ext:longhua:TODO-20261206-01");
        assert_eq!(items[0]["status"], "scheduled");
        assert_eq!(items[0]["priority"], "P1");
        assert_eq!(items[0]["location"], "L6");
        assert_eq!(items[0]["counterparty"], "设计院");
        assert_eq!(items[0]["timing"]["due_date"], "2026-12-06");
        assert!(items[0]["updated_at"].as_i64().unwrap() > 0);

        // Cached within TTL
        let _ = fetch_external_schedules(tmp.path());
        assert_eq!(
            calls.lock().unwrap().iter().filter(|c| c.starts_with("GET:")).count(),
            1
        );

        // Writeback status clears cache and updates upstream
        let updated = update_external_schedule_status(
            tmp.path(),
            "ext:longhua:TODO-20261206-01",
            "completed",
            1796540000000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(updated["status"], "completed");

        // Edit due date clears cache and updates upstream
        let edited = update_external_schedule_edit(
            tmp.path(),
            "ext:longhua:TODO-20261206-01",
            &json!({ "timing": { "due_date": "2026-12-08" } }),
            1796540001000,
        )
        .unwrap()
        .unwrap();
        assert_eq!(edited["timing"]["due_date"], "2026-12-08");

        let refreshed = fetch_external_schedules(tmp.path());
        assert_eq!(refreshed[0]["status"], "completed");
        assert_eq!(refreshed[0]["timing"]["due_date"], "2026-12-08");

        // Creating a brand-new external platform todo returns platform-assigned TODO ID
        let created = create_external_schedule_item(
            tmp.path(),
            "万象龙华",
            &json!({
                "title": "地库地坪深化图给出意见",
                "priority": "P2",
                "location": "地库",
                "notes": "审阅地库地坪深化图并反馈意见",
                "due_time": "2026-12-30"
            }),
            1796540002000,
        )
        .unwrap();
        assert_eq!(created["id"], "ext:longhua:TODO-20261227-01");
        assert_eq!(created["external_id"], "TODO-20261227-01");
        assert_eq!(created["source_type"], "external");
        assert_eq!(created["location"], "地库");

        let summaries = list_external_source_summaries(tmp.path());
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0]["id"], "longhua");
        assert_eq!(summaries[0]["writable"], true);
        assert!(summaries[0].get("auth_token").is_none());

        assert_eq!(
            calls.lock().unwrap()[0],
            "GET:/api/todo|Bearer test-only-token"
        );
    }

    #[test]
    fn automated_3d_agent_tasks_are_excluded_from_personal_schedules() {
        let tmp = tempfile::tempdir().unwrap();
        let src = ExternalSourceConfig {
            id: "longhua".into(),
            label: "Mall".into(),
            project_id: Some("crwork".into()),
            list_url: "https://map.example.com/api/todo".into(),
            upsert_url: None,
            web_url: None,
            auth_token: None,
            exclude_agent_tasks: true,
        };
        let human_raw = json!({
            "待办编号": "TODO-H-1",
            "事项简称": "周五与设计院现场核对",
            "对接方": "设计院",
            "状态": "待处理",
            "截止日期": "2026-12-19"
        });
        let explicit_agent_raw = json!({
            "待办编号": "TODO-A-1",
            "事项简称": "生成 B2 层对比图",
            "assignee_kind": "agent",
            "状态": "待处理",
            "截止日期": "2026-12-19"
        });
        let legacy_3d_raw = json!({
            "待办编号": "TODO-20261216-01",
            "事项简称": "L1 室内模型地面 Place Holder 超出边界与景观首层地面重叠，需修剪",
            "对接方": "BIM 模型整合方",
            "备注": "仅模型几何清理，不涉及任何铺位条件图版本",
            "状态": "待处理",
            "截止日期": "2026-12-19"
        });
        let key = cache_key(tmp.path(), &src.id);
        let mapped = vec![
            map_external_item(&src, &human_raw).unwrap(),
            map_external_item(&src, &explicit_agent_raw).unwrap(),
            map_external_item(&src, &legacy_3d_raw).unwrap(),
        ];
        cache_store().lock().unwrap().insert(
            key,
            CachedSource {
                fetched_at: Instant::now(),
                items: mapped,
            },
        );
        std::fs::write(
            tmp.path().join(CONFIG_FILENAME),
            json!({ "sources": [{ "id": "longhua", "label": "Mall", "list_url": "https://map.example.com/api/todo" }] }).to_string(),
        )
        .unwrap();

        let personal = fetch_external_schedules(tmp.path());
        assert_eq!(personal.len(), 1);
        assert_eq!(personal[0]["external_id"], "TODO-H-1");

        let agent_jobs = fetch_external_agent_jobs(tmp.path());
        assert_eq!(agent_jobs.len(), 2);
    }
}
