//! SQLite FTS5 Knowledge Base Search & Provenance Entity Graph.
//!
//! Provides:
//! - Virtual table `kb_fts` indexed with unicode61 tokenizer.
//! - Entity edges table `kb_entity_edges` connecting docs with `#tags` and `@mentions`.
//! - Safe query sanitization preventing SQLite FTS5 syntax errors.
//! - CJK substring fallback for non-tokenized Chinese text.
//! - Rebuilding and syncing indices from active notes, memories, decisions, captures and schedules.

use crate::app::LocalApp;
use crate::outbox::{Error, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KbSearchScope {
    pub conversation_id: Option<String>,
    pub project_id: Option<String>,
    pub authorized_projects: Vec<String>,
    pub allowed_kinds: Vec<String>,
    /// Whether truly unassigned personal/global records (valid row, no owning project)
    /// are visible. Records with dangling/unresolved ownership are ALWAYS denied.
    #[serde(default = "default_true")]
    pub allow_global_unassigned: bool,
}

impl Default for KbSearchScope {
    fn default() -> Self {
        Self {
            conversation_id: None,
            project_id: None,
            authorized_projects: Vec::new(),
            allowed_kinds: Vec::new(),
            allow_global_unassigned: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DocOwnership {
    Project(String),
    Unassigned,
    Unresolved,
}

#[derive(Debug, Clone)]
pub(crate) struct ScopedKbHit {
    pub hit: KbSearchHit,
    pub full_body: String,
    pub project_id: Option<String>,
    pub version: Option<i64>,
    pub status: Option<String>,
}

struct ResolvedDocScope {
    ownership: DocOwnership,
    version: Option<i64>,
    status: Option<String>,
    full_body: Option<String>,
    extra_tags: Vec<String>,
    memory_visible: bool,
}

pub(crate) fn escape_sql_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn combine_project_ownership(projects: &[String], has_unresolved: bool) -> DocOwnership {
    if has_unresolved {
        return DocOwnership::Unresolved;
    }
    let mut unique: Option<&str> = None;
    for p in projects {
        let trimmed = p.trim();
        if trimmed.is_empty() {
            return DocOwnership::Unresolved;
        }
        match unique {
            None => unique = Some(trimmed),
            Some(prev) if prev == trimmed => {}
            Some(_) => return DocOwnership::Unresolved,
        }
    }
    match unique {
        Some(p) => DocOwnership::Project(p.to_owned()),
        None => DocOwnership::Unassigned,
    }
}

pub(crate) fn resolve_effective_project_id_in_conn(
    conn: &Connection,
    conversation_id: Option<&str>,
    requested_project_id: Option<&str>,
) -> Result<Option<String>> {
    let req_pid = requested_project_id
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(cid) = conversation_id {
        let row: Option<Option<String>> = conn
            .query_row(
                "SELECT project_id FROM conversations WHERE id = ?1",
                [cid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(db_project) = row else {
            // Fail closed if the referenced conversation does not exist.
            return Err(Error::InvalidTransition);
        };
        if let Some(req) = req_pid {
            if db_project.as_deref() != Some(req) {
                // Caller-supplied project_id MUST NOT override the conversation's authoritative DB project.
                return Err(Error::InvalidTransition);
            }
        }
        Ok(db_project)
    } else {
        Ok(req_pid.map(str::to_owned))
    }
}

pub(crate) fn resolve_note_ownership_in_conn(
    conn: &Connection,
    note_id: &str,
) -> Result<Option<(DocOwnership, i64, String, String, String)>> {
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        String,
        String,
        String,
    )> = conn
        .query_row(
            "SELECT n.project_id, n.conversation_id, c.id, c.project_id,
                    n.version, n.title, n.body_markdown, n.tags_json
             FROM notes n
             LEFT JOIN conversations c ON c.id = n.conversation_id
             WHERE n.id = ?1",
            [note_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(
        |(note_proj, conv_id, conv_exists, conv_proj, version, title, body, tags_json)| {
            let mut projects = Vec::new();
            let mut unresolved = false;
            if let Some(p) = note_proj {
                projects.push(p);
            }
            if conv_id.is_some() {
                if conv_exists.is_none() {
                    unresolved = true;
                } else if let Some(cp) = conv_proj {
                    projects.push(cp);
                }
            }
            let ownership = combine_project_ownership(&projects, unresolved);
            (ownership, version, title, body, tags_json)
        },
    ))
}

pub(crate) fn resolve_schedule_ownership_in_conn(
    conn: &Connection,
    schedule_id: &str,
) -> Result<Option<(DocOwnership, i64, String, String, String)>> {
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        String,
        String,
        String,
    )> = conn
        .query_row(
            "SELECT s.project_id, s.task_id, t.id, t.project_id,
                    s.version, s.status, s.title, s.notes
             FROM schedule_items s
             LEFT JOIN tasks t ON t.id = s.task_id
             WHERE s.id = ?1",
            [schedule_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(
        |(sched_proj, task_id, task_exists, task_proj, version, status, title, notes)| {
            let mut projects = Vec::new();
            let mut unresolved = false;
            if let Some(p) = sched_proj {
                projects.push(p);
            }
            if task_id.is_some() {
                if task_exists.is_none() {
                    unresolved = true;
                } else if let Some(tp) = task_proj {
                    projects.push(tp);
                }
            }
            let ownership = combine_project_ownership(&projects, unresolved);
            (ownership, version, status, title, notes)
        },
    ))
}

pub(crate) fn ensure_capture_project_links_in_conn(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS capture_project_links (
            capture_id TEXT PRIMARY KEY REFERENCES captures(id),
            project_id TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

pub(crate) fn resolve_capture_ownership_in_conn(
    conn: &Connection,
    capture_id: &str,
    visited: &mut HashSet<String>,
) -> Result<Option<(DocOwnership, Option<String>, String, Vec<String>)>> {
    if !visited.insert(capture_id.to_owned()) {
        return Ok(Some((
            DocOwnership::Unresolved,
            None,
            String::new(),
            Vec::new(),
        )));
    }
    let row: Option<(
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
    )> = conn
        .query_row(
            "SELECT c.source_message_id, m.id, conv.id, conv.project_id,
                    ct.triage_status, ct.destination_kind, ct.destination_ref_id,
                    c.content_ref
             FROM captures c
             LEFT JOIN messages m ON m.id = c.source_message_id
             LEFT JOIN conversations conv ON conv.id = m.conversation_id
             LEFT JOIN capture_triage ct ON ct.capture_id = c.id
             WHERE c.id = ?1",
            [capture_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((
        source_msg,
        msg_exists,
        conv_exists,
        msg_project,
        triage_status,
        dest_kind,
        dest_ref,
        content_ref,
    )) = row
    else {
        return Ok(None);
    };

    let mut projects = Vec::new();
    let mut unresolved = false;
    let mut sensitivity_texts: Vec<String> = vec![content_ref];
    let mut companion_tags: Vec<String> = Vec::new();

    // 0. Durable `capture_project_links` table (survives companion note deletion)
    let has_links_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='capture_project_links')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if has_links_table {
        let linked_proj: Option<String> = conn
            .query_row(
                "SELECT project_id FROM capture_project_links WHERE capture_id = ?1",
                [capture_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(p) = linked_proj {
            projects.push(p);
        }
    }

    // 1. Authoritative source message -> conversation -> project_id link
    if source_msg.is_some() {
        if msg_exists.is_none() || conv_exists.is_none() {
            unresolved = true;
        } else if let Some(p) = msg_project {
            projects.push(p);
        }
    }

    // 2. Authoritative capture_triage destination link
    let status_out = if triage_status.as_deref() == Some("sorted") {
        let trimmed_ref = dest_ref.as_deref().map(str::trim).filter(|s| !s.is_empty());
        match (dest_kind.as_deref(), trimmed_ref) {
            (Some("project_todo"), Some(ref_id)) => {
                let existing_project: Option<String> = conn
                    .query_row("SELECT id FROM projects WHERE id = ?1", [ref_id], |r| {
                        r.get(0)
                    })
                    .optional()?;
                if let Some(p) = existing_project {
                    projects.push(p);
                } else {
                    let task_project: Option<String> = conn
                        .query_row(
                            "SELECT project_id FROM tasks WHERE id = ?1",
                            [ref_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(p) = task_project {
                        projects.push(p);
                    } else if let Some((sched_own, _, _, _, _)) =
                        resolve_schedule_ownership_in_conn(conn, ref_id)?
                    {
                        match sched_own {
                            DocOwnership::Project(p) => projects.push(p),
                            DocOwnership::Unresolved => unresolved = true,
                            DocOwnership::Unassigned => {}
                        }
                    } else {
                        // Treat unknown non-empty ref_id as an isolated external project id
                        projects.push(ref_id.to_owned());
                    }
                }
            }
            (Some("note"), Some(ref_id)) => {
                match resolve_note_ownership_in_conn(conn, ref_id)? {
                    Some((ownership, _, title, body, tags_json)) => {
                        match ownership {
                            DocOwnership::Project(p) => projects.push(p),
                            DocOwnership::Unassigned => {}
                            DocOwnership::Unresolved => unresolved = true,
                        }
                        sensitivity_texts.push(title);
                        sensitivity_texts.push(body);
                        let tags: Vec<String> =
                            serde_json::from_str(&tags_json).unwrap_or_default();
                        for t in tags {
                            if !companion_tags.contains(&t) {
                                companion_tags.push(t);
                            }
                        }
                    }
                    None => unresolved = true,
                }
            }
            (Some("calendar"), Some(ref_id)) => {
                match resolve_schedule_ownership_in_conn(conn, ref_id)? {
                    Some((DocOwnership::Project(p), _, _, _, _)) => projects.push(p),
                    Some((DocOwnership::Unassigned, _, _, _, _)) => {}
                    Some((DocOwnership::Unresolved, _, _, _, _)) | None => unresolved = true,
                }
            }
            (Some("merged"), Some(ref_id)) if ref_id != capture_id => {
                match resolve_capture_ownership_in_conn(conn, ref_id, visited)? {
                    Some((DocOwnership::Project(p), _, target_text, target_tags)) => {
                        projects.push(p);
                        if !target_text.is_empty() {
                            sensitivity_texts.push(target_text);
                        }
                        for t in target_tags {
                            if !companion_tags.contains(&t) {
                                companion_tags.push(t);
                            }
                        }
                    }
                    Some((DocOwnership::Unassigned, _, target_text, target_tags)) => {
                        if !target_text.is_empty() {
                            sensitivity_texts.push(target_text);
                        }
                        for t in target_tags {
                            if !companion_tags.contains(&t) {
                                companion_tags.push(t);
                            }
                        }
                    }
                    Some((DocOwnership::Unresolved, _, _, _)) | None => unresolved = true,
                }
            }
            _ => {
                unresolved = true;
            }
        }
        dest_kind
    } else {
        None
    };

    // 3. Companion notes created by `capture_with_project` (`id = "note-<id>"` and/or tag `"capture:<id>"`)
    // Include their title, body_markdown, and tags_json in sensitivity classification so marking
    // a companion note `#private`/`#bottomline` also strips its duplicate capture in ExternalDraft.
    let companion_id = format!("note-{capture_id}");
    let capture_tag = format!("capture:{capture_id}");
    let tag_pattern = format!("%\"{}\"%", escape_sql_like(&capture_tag));
    {
        let mut stmt = conn.prepare(
            "SELECT n.id, n.project_id, n.conversation_id, c.id, c.project_id,
                    n.title, n.body_markdown, n.tags_json
             FROM notes n
             LEFT JOIN conversations c ON c.id = n.conversation_id
             WHERE n.id = ?1 OR n.tags_json LIKE ?2 ESCAPE '\\'",
        )?;
        let rows = stmt.query_map(params![companion_id, tag_pattern], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
            ))
        })?;
        for row in rows {
            let (nid, note_proj, conv_id, conv_exists, conv_proj, title, body, tags_json) = row?;
            let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            let is_companion = nid == companion_id || tags.iter().any(|t| t == &capture_tag);
            if !is_companion {
                continue;
            }
            if let Some(p) = note_proj {
                projects.push(p);
            }
            if conv_id.is_some() {
                if conv_exists.is_none() {
                    unresolved = true;
                } else if let Some(cp) = conv_proj {
                    projects.push(cp);
                }
            }
            sensitivity_texts.push(title);
            sensitivity_texts.push(body);
            for t in tags {
                if !companion_tags.contains(&t) {
                    companion_tags.push(t);
                }
            }
        }
    }

    // 4. Legacy fallback: if a deleted companion note (`note-<capture_id>`) was recorded in
    // `personal_ops_sync_outbox` before `capture_project_links` existed, recover its project
    // or fail-closed (`Unresolved`) if its payload cannot prove unassigned ownership.
    let has_outbox_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='personal_ops_sync_outbox')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if has_outbox_table {
        let deleted_payload: Option<String> = conn
            .query_row(
                "SELECT payload_json FROM personal_ops_sync_outbox
                 WHERE entity_kind = 'note' AND op_kind = 'delete' AND entity_id = ?1
                 ORDER BY rowid DESC LIMIT 1",
                [&companion_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = deleted_payload {
            match serde_json::from_str::<serde_json::Value>(&raw) {
                Ok(val) => {
                    if let Some(p) = val
                        .get("project_id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        projects.push(p.to_owned());
                    } else if let Some(cid) = val
                        .get("conversation_id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let conv_row: Option<Option<String>> = conn
                            .query_row(
                                "SELECT project_id FROM conversations WHERE id = ?1",
                                [cid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        match conv_row {
                            Some(Some(p)) => projects.push(p),
                            Some(None) => {}
                            None => unresolved = true,
                        }
                    } else if projects.is_empty() {
                        // Deleted companion note had no recoverable project -> fail closed
                        unresolved = true;
                    }
                    if let Some(title) = val.get("title").and_then(|v| v.as_str()) {
                        sensitivity_texts.push(title.to_owned());
                    }
                    if let Some(body) = val.get("body_markdown").and_then(|v| v.as_str()) {
                        sensitivity_texts.push(body.to_owned());
                    }
                    if let Some(tags_arr) = val.get("tags").and_then(|v| v.as_array()) {
                        for t in tags_arr.iter().filter_map(|v| v.as_str()) {
                            let s = t.to_owned();
                            if !companion_tags.contains(&s) {
                                companion_tags.push(s);
                            }
                        }
                    }
                }
                Err(_) => {
                    unresolved = true;
                }
            }
        }
    }

    let ownership = combine_project_ownership(&projects, unresolved);
    let combined_sensitivity_text = sensitivity_texts.join(" ");
    Ok(Some((
        ownership,
        status_out,
        combined_sensitivity_text,
        companion_tags,
    )))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KbSearchHit {
    pub doc_id: String,
    pub doc_kind: String,
    pub title: String,
    pub snippet: String,
    pub tags: Vec<String>,
    pub provenance_id: Option<String>,
    pub related_entities: Vec<String>,
    pub updated_at: i64,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EntityEdge {
    pub id: String,
    pub source_doc_id: String,
    pub entity_tag: String,
    pub relation: String,
    pub created_at: i64,
}

pub fn extract_entity_tags(text: &str) -> (Vec<String>, Vec<String>) {
    let mut tags = Vec::new();
    let mut entities = Vec::new();

    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        if chars[i] == '#' || chars[i] == '@' {
            let is_tag = chars[i] == '#';
            let start = i + 1;
            let mut end = start;
            while end < len
                && (chars[end].is_alphanumeric() || chars[end] == '_' || chars[end] == '-')
            {
                end += 1;
            }
            if end > start {
                let token: String = chars[start..end].iter().collect();
                let clean_token = token.trim_matches('-');
                if !clean_token.is_empty() {
                    if is_tag {
                        let formatted = format!("#{clean_token}");
                        if !tags.contains(&formatted) {
                            tags.push(formatted);
                        }
                    } else {
                        let formatted = format!("@{clean_token}");
                        if !entities.contains(&formatted) {
                            entities.push(formatted);
                        }
                    }
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }

    (tags, entities)
}

pub fn sanitize_fts5_query(raw: &str) -> String {
    let mut tokens = Vec::new();
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        while i < len
            && (chars[i].is_whitespace()
                || matches!(
                    chars[i],
                    '"' | '*'
                        | ':'
                        | '('
                        | ')'
                        | '-'
                        | '+'
                        | '^'
                        | '{'
                        | '}'
                        | '['
                        | ']'
                        | '~'
                        | '&'
                        | '|'
                        | '!'
                        | '?'
                        | ','
                        | '.'
                        | ';'
                        | '/'
                        | '\\'
                        | '%'
                        | '\''
                ))
        {
            i += 1;
        }
        if i >= len {
            break;
        }
        let start = i;
        while i < len
            && !chars[i].is_whitespace()
            && !matches!(
                chars[i],
                '"' | '*'
                    | ':'
                    | '('
                    | ')'
                    | '-'
                    | '+'
                    | '^'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '~'
                    | '&'
                    | '|'
                    | '!'
                    | '?'
                    | ','
                    | '.'
                    | ';'
                    | '/'
                    | '\\'
                    | '%'
                    | '\''
            )
        {
            i += 1;
        }
        let token: String = chars[start..i].iter().collect();
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            tokens.push(format!("\"{trimmed}\""));
        }
    }

    tokens.join(" ")
}

fn make_snippet(body: &str, query: &str) -> String {
    let clean_body = body.trim();
    if clean_body.is_empty() {
        return String::new();
    }
    let body_chars: Vec<char> = clean_body.chars().collect();
    let query_trimmed = query.trim();

    if !query_trimmed.is_empty() {
        let lower_body = clean_body.to_lowercase();
        let lower_q = query_trimmed.to_lowercase();
        if let Some(byte_pos) = lower_body.find(&lower_q) {
            let match_char_start = lower_body[..byte_pos].chars().count().min(body_chars.len());
            let match_char_len = query_trimmed.chars().count().max(1);
            let start = match_char_start.saturating_sub(24);
            let end = (match_char_start + match_char_len + 64).min(body_chars.len());
            let snippet: String = body_chars[start..end].iter().collect();
            let mut res = String::new();
            if start > 0 {
                res.push_str("...");
            }
            res.push_str(&snippet);
            if end < body_chars.len() {
                res.push_str("...");
            }
            return res;
        }
    }

    if body_chars.len() > 150 {
        let limit: String = body_chars[..150].iter().collect();
        format!("{limit}...")
    } else {
        clean_body.to_string()
    }
}

impl LocalApp {
    pub fn ensure_kb_search_schema(&self) -> Result<()> {
        let sql = r#"
            CREATE VIRTUAL TABLE IF NOT EXISTS kb_fts USING fts5(
                doc_id UNINDEXED,
                doc_kind UNINDEXED,
                title,
                body,
                tags,
                provenance_id UNINDEXED,
                updated_at UNINDEXED,
                tokenize='unicode61'
            );
            CREATE TABLE IF NOT EXISTS kb_entity_edges (
                id TEXT PRIMARY KEY,
                source_doc_id TEXT NOT NULL,
                entity_tag TEXT NOT NULL,
                relation TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_kb_entity_edges_doc ON kb_entity_edges(source_doc_id);
            CREATE INDEX IF NOT EXISTS idx_kb_entity_edges_tag ON kb_entity_edges(entity_tag);
        "#;
        self.store.db.execute_batch(sql)?;
        ensure_capture_project_links_in_conn(&self.store.db)?;
        self.store.db.execute_batch("CREATE TABLE IF NOT EXISTS kb_index_revision(singleton INTEGER PRIMARY KEY,revision INTEGER NOT NULL,built_revision INTEGER NOT NULL); INSERT OR IGNORE INTO kb_index_revision VALUES(1,0,-1);")?;
        for table in ["notes","memories","decisions","captures","schedule_items"] {
            for event in ["INSERT","UPDATE","DELETE"] {
                self.store.db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS kb_revision_{table}_{event} AFTER {event} ON {table} BEGIN UPDATE kb_index_revision SET revision=revision+1 WHERE singleton=1; END;"))?;
            }
        }
        Ok(())
    }

    pub fn rebuild_or_sync_kb_index(&self) -> Result<usize> {
        self.ensure_kb_search_schema()?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let tx = self
            .store
            .db
            .unchecked_transaction()
            .map_err(|e| Error::Database(e))?;

        let (revision,built):(i64,i64)=tx.query_row("SELECT revision,built_revision FROM kb_index_revision WHERE singleton=1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if revision==built {
            let count:i64=tx.query_row("SELECT count(*) FROM kb_fts",[],|r|r.get(0))?;
            tx.commit()?;return Ok(count as usize);
        }
        tx.execute("DELETE FROM kb_fts", [])?;
        tx.execute("DELETE FROM kb_entity_edges", [])?;

        let mut total_indexed = 0usize;

        // 1. Notes
        {
            let mut stmt = tx.prepare(
                "SELECT id, title, body_markdown, tags_json, conversation_id, updated_at FROM notes ORDER BY rowid ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?;

            let mut notes = Vec::new();
            for r in rows {
                notes.push(r?);
            }
            drop(stmt);

            for (id, title, body, tags_json, conv_id, updated_at) in notes {
                let tags_vec: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
                let tags_str = tags_vec.join(" ");

                tx.execute(
                    "INSERT INTO kb_fts(doc_id, doc_kind, title, body, tags, provenance_id, updated_at)
                     VALUES(?1, 'note', ?2, ?3, ?4, ?5, ?6)",
                    params![id, title, body, tags_str, conv_id, updated_at],
                )?;

                let combined_text = format!("{title} {body} {tags_str}");
                let (mut tags, entities) = extract_entity_tags(&combined_text);
                for t in tags_vec {
                    let formatted = if t.starts_with('#') { t } else { format!("#{t}") };
                    if !tags.contains(&formatted) {
                        tags.push(formatted);
                    }
                }

                for t in tags {
                    let edge_id = format!("edge:{id}:{t}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'tag', ?4)",
                        params![edge_id, id, t, now],
                    );
                }
                for e in entities {
                    let edge_id = format!("edge:{id}:{e}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'mention', ?4)",
                        params![edge_id, id, e, now],
                    );
                }
                total_indexed += 1;
            }
        }

        // 2. Active Memories
        {
            let mut stmt = tx.prepare(
                "SELECT id, body, source_message_id, source_capture_id, version FROM memories WHERE state='active' ORDER BY rowid ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;

            let mut mems = Vec::new();
            for r in rows {
                mems.push(r?);
            }
            drop(stmt);

            for (id, body, src_msg, src_cap, version) in mems {
                let prov = src_msg.or(src_cap);
                tx.execute(
                    "INSERT INTO kb_fts(doc_id, doc_kind, title, body, tags, provenance_id, updated_at)
                     VALUES(?1, 'memory', 'Memory', ?2, '', ?3, ?4)",
                    params![id, body, prov, version],
                )?;

                let (tags, entities) = extract_entity_tags(&body);
                for t in tags {
                    let edge_id = format!("edge:{id}:{t}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'tag', ?4)",
                        params![edge_id, id, t, now],
                    );
                }
                for e in entities {
                    let edge_id = format!("edge:{id}:{e}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'mention', ?4)",
                        params![edge_id, id, e, now],
                    );
                }
                total_indexed += 1;
            }
        }

        // 3. Decisions
        {
            let mut stmt = tx.prepare(
                "SELECT id, body, rationale_json, source_message_id, status FROM decisions ORDER BY rowid ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;

            let mut decs = Vec::new();
            for r in rows {
                decs.push(r?);
            }
            drop(stmt);

            for (id, body, rationale_json, src_msg, status) in decs {
                let title = format!("Decision: {status}");
                let full_body = format!("{body} {rationale_json}");
                tx.execute(
                    "INSERT INTO kb_fts(doc_id, doc_kind, title, body, tags, provenance_id, updated_at)
                     VALUES(?1, 'decision', ?2, ?3, ?4, ?5, ?6)",
                    params![id, title, full_body, status, src_msg, now],
                )?;

                let (tags, entities) = extract_entity_tags(&full_body);
                for t in tags {
                    let edge_id = format!("edge:{id}:{t}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'tag', ?4)",
                        params![edge_id, id, t, now],
                    );
                }
                for e in entities {
                    let edge_id = format!("edge:{id}:{e}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'mention', ?4)",
                        params![edge_id, id, e, now],
                    );
                }
                total_indexed += 1;
            }
        }

        // 4. Captures
        {
            let mut stmt = tx.prepare(
                "SELECT id, content_ref, source_message_id, created_at FROM captures ORDER BY rowid ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?;

            let mut caps = Vec::new();
            for r in rows {
                caps.push(r?);
            }
            drop(stmt);

            for (id, content_ref, src_msg, created_at) in caps {
                tx.execute(
                    "INSERT INTO kb_fts(doc_id, doc_kind, title, body, tags, provenance_id, updated_at)
                     VALUES(?1, 'capture', 'Capture', ?2, '', ?3, ?4)",
                    params![id, content_ref, src_msg, created_at],
                )?;

                let (tags, entities) = extract_entity_tags(&content_ref);
                for t in tags {
                    let edge_id = format!("edge:{id}:{t}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'tag', ?4)",
                        params![edge_id, id, t, now],
                    );
                }
                for e in entities {
                    let edge_id = format!("edge:{id}:{e}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'mention', ?4)",
                        params![edge_id, id, e, now],
                    );
                }
                total_indexed += 1;
            }
        }

        // 5. Schedules
        {
            let mut stmt = tx.prepare(
                "SELECT id, title, notes, task_id, kind, status, updated_at FROM schedule_items ORDER BY rowid ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })?;

            let mut scheds = Vec::new();
            for r in rows {
                scheds.push(r?);
            }
            drop(stmt);

            for (id, title, notes, task_id, kind, status, updated_at) in scheds {
                let tags = format!("{kind} {status}");
                tx.execute(
                    "INSERT INTO kb_fts(doc_id, doc_kind, title, body, tags, provenance_id, updated_at)
                     VALUES(?1, 'schedule', ?2, ?3, ?4, ?5, ?6)",
                    params![id, title, notes, tags, task_id, updated_at],
                )?;

                let combined_text = format!("{title} {notes}");
                let (mut tags_vec, entities) = extract_entity_tags(&combined_text);
                if !tags_vec.contains(&format!("#{kind}")) {
                    tags_vec.push(format!("#{kind}"));
                }
                for t in tags_vec {
                    let edge_id = format!("edge:{id}:{t}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'tag', ?4)",
                        params![edge_id, id, t, now],
                    );
                }
                for e in entities {
                    let edge_id = format!("edge:{id}:{e}");
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO kb_entity_edges(id, source_doc_id, entity_tag, relation, created_at)
                         VALUES(?1, ?2, ?3, 'mention', ?4)",
                        params![edge_id, id, e, now],
                    );
                }
                total_indexed += 1;
            }
        }

        tx.execute("UPDATE kb_index_revision SET built_revision=?1 WHERE singleton=1",[revision])?;
        tx.commit()?;
        Ok(total_indexed)
    }

    fn kb_search_candidates(
        &self,
        query: &str,
        max_limit: Option<usize>,
        populate_edges: bool,
    ) -> Result<Vec<(KbSearchHit, String)>> {
        self.ensure_kb_search_schema()?;
        let _ = self.rebuild_or_sync_kb_index();
        let trimmed_query = query.trim();
        if trimmed_query.is_empty() {
            return Ok(Vec::new());
        }

        let sanitized = sanitize_fts5_query(trimmed_query);

        let mut hits: Vec<(KbSearchHit, String)> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();

        // 1. FTS5 MATCH query if sanitized string is not empty
        if !sanitized.is_empty() {
            let fts_sql = if max_limit.is_some() {
                "SELECT doc_id, doc_kind, title, body, tags, provenance_id, updated_at, bm25(kb_fts)
                 FROM kb_fts WHERE kb_fts MATCH ?1 ORDER BY bm25(kb_fts) ASC LIMIT ?2"
            } else {
                "SELECT doc_id, doc_kind, title, body, tags, provenance_id, updated_at, bm25(kb_fts)
                 FROM kb_fts WHERE kb_fts MATCH ?1 ORDER BY bm25(kb_fts) ASC"
            };
            if let Ok(mut stmt) = self.store.db.prepare(fts_sql) {
                let mapper = |r: &rusqlite::Row<'_>| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                        r.get::<_, f64>(7)?,
                    ))
                };
                let rows = if let Some(lim) = max_limit {
                    stmt.query_map(params![sanitized, lim as i64], mapper).ok()
                } else {
                    stmt.query_map(params![sanitized], mapper).ok()
                };

                if let Some(iter) = rows {
                    for row in iter.flatten() {
                        let (id, kind, title, body, tags_str, prov, updated_at, bm25) = row;
                        if !seen_ids.insert(id.clone()) {
                            continue;
                        }
                        let snippet = make_snippet(&body, trimmed_query);
                        let tags: Vec<String> = tags_str
                            .split_whitespace()
                            .map(str::to_owned)
                            .collect();
                        // BM25 is negative in SQLite; invert so higher is better
                        let score = -bm25;

                        hits.push((
                            KbSearchHit {
                                doc_id: id,
                                doc_kind: kind,
                                title,
                                snippet,
                                tags,
                                provenance_id: prov,
                                related_entities: Vec::new(),
                                updated_at: updated_at.unwrap_or(0),
                                score,
                            },
                            body,
                        ));
                    }
                }
            }
        }

        // 2. CJK / Substring LIKE Fallback (wildcards escaped; unbounded when scoped so
        // unauthorized projects cannot crowd out matching authorized documents)
        let contains_cjk = trimmed_query.chars().any(|c| c as u32 > 0x2e80);
        if hits.is_empty() || contains_cjk {
            let pattern = format!("%{}%", escape_sql_like(trimmed_query));
            let like_sql = if max_limit.is_some() {
                "SELECT doc_id, doc_kind, title, body, tags, provenance_id, updated_at
                 FROM kb_fts
                 WHERE title LIKE ?1 ESCAPE '\\' OR body LIKE ?1 ESCAPE '\\' OR tags LIKE ?1 ESCAPE '\\'
                 ORDER BY updated_at DESC, doc_id ASC
                 LIMIT ?2"
            } else {
                "SELECT doc_id, doc_kind, title, body, tags, provenance_id, updated_at
                 FROM kb_fts
                 WHERE title LIKE ?1 ESCAPE '\\' OR body LIKE ?1 ESCAPE '\\' OR tags LIKE ?1 ESCAPE '\\'
                 ORDER BY updated_at DESC, doc_id ASC"
            };
            if let Ok(mut stmt) = self.store.db.prepare(like_sql) {
                let mapper = |r: &rusqlite::Row<'_>| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                    ))
                };
                let rows = if let Some(lim) = max_limit {
                    stmt.query_map(params![pattern, lim as i64], mapper).ok()
                } else {
                    stmt.query_map(params![pattern], mapper).ok()
                };

                if let Some(iter) = rows {
                    for row in iter.flatten() {
                        let (id, kind, title, body, tags_str, prov, updated_at) = row;
                        if seen_ids.insert(id.clone()) {
                            let snippet = make_snippet(&body, trimmed_query);
                            let tags: Vec<String> = tags_str
                                .split_whitespace()
                                .map(str::to_owned)
                                .collect();
                            hits.push((
                                KbSearchHit {
                                    doc_id: id,
                                    doc_kind: kind,
                                    title,
                                    snippet,
                                    tags,
                                    provenance_id: prov,
                                    related_entities: Vec::new(),
                                    updated_at: updated_at.unwrap_or(0),
                                    score: 1.0,
                                },
                                body,
                            ));
                        }
                    }
                }
            }
        }

        // Sort descending by score (deterministic tie-breaker)
        hits.sort_by(|a, b| {
            b.0.score
                .partial_cmp(&a.0.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.0.updated_at.cmp(&a.0.updated_at))
                .then_with(|| a.0.doc_id.cmp(&b.0.doc_id))
        });
        if let Some(lim) = max_limit {
            if hits.len() > lim {
                hits.truncate(lim);
            }
        }

        if populate_edges {
            for (hit, _) in &mut hits {
                self.populate_related_entities_in_conn(&self.store.db, hit);
            }
        }

        Ok(hits)
    }

    fn populate_related_entities_in_conn(&self, conn: &Connection, hit: &mut KbSearchHit) {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT entity_tag FROM kb_entity_edges WHERE source_doc_id = ?1 ORDER BY created_at ASC",
        ) {
            let edges = stmt
                .query_map([&hit.doc_id], |r| r.get::<_, String>(0))
                .ok();
            if let Some(iter) = edges {
                for tag in iter.flatten() {
                    if !hit.related_entities.contains(&tag) {
                        hit.related_entities.push(tag);
                    }
                }
            }
        }
    }

    pub fn kb_search(&self, query: &str, limit: usize) -> Result<Vec<KbSearchHit>> {
        let max_limit = limit.max(1).min(100);
        let hits = self.kb_search_candidates(query, Some(max_limit), true)?;
        Ok(hits.into_iter().map(|(h, _)| h).collect())
    }

    fn resolve_kb_doc_scope_in_conn(
        conn: &Connection,
        doc_id: &str,
        doc_kind: &str,
        scope: &KbSearchScope,
        effective_project_id: Option<&str>,
    ) -> Result<Option<ResolvedDocScope>> {
        match doc_kind {
            "note" => {
                let row = resolve_note_ownership_in_conn(conn, doc_id)?;
                Ok(row.map(|(ownership, version, title, body, tags_json)| {
                    let extra_tags: Vec<String> =
                        serde_json::from_str(&tags_json).unwrap_or_default();
                    ResolvedDocScope {
                        ownership,
                        version: Some(version),
                        status: None,
                        full_body: Some(format!("{title} {body}")),
                        extra_tags,
                        memory_visible: true,
                    }
                }))
            }
            "decision" => {
                let row: Option<(
                    String,
                    String,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    i64,
                    String,
                    String,
                    String,
                )> = conn
                    .query_row(
                        "SELECT d.project_id, d.source_message_id, m.id, c.id, c.project_id,
                                d.version, d.status, d.body, d.rationale_json
                         FROM decisions d
                         LEFT JOIN messages m ON m.id = d.source_message_id
                         LEFT JOIN conversations c ON c.id = m.conversation_id
                         WHERE d.id = ?1",
                        [doc_id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                                r.get(8)?,
                            ))
                        },
                    )
                    .optional()?;
                Ok(row.map(
                    |(
                        dec_proj,
                        src_msg,
                        msg_exists,
                        conv_exists,
                        _conv_proj,
                        version,
                        status,
                        body,
                        rationale_json,
                    )| {
                        let ownership = if dec_proj.trim().is_empty()
                            || (!src_msg.trim().is_empty()
                                && (msg_exists.is_none() || conv_exists.is_none()))
                        {
                            DocOwnership::Unresolved
                        } else {
                            DocOwnership::Project(dec_proj)
                        };
                        ResolvedDocScope {
                            ownership,
                            version: Some(version),
                            status: Some(status),
                            // Include rationale_json so ExternalDraft sensitivity classification
                            // inspects EVERY field that can appear in returned snippets.
                            full_body: Some(format!("{body} {rationale_json}")),
                            extra_tags: Vec::new(),
                            memory_visible: true,
                        }
                    },
                ))
            }
            "capture" => {
                let mut visited = HashSet::new();
                let resolved = resolve_capture_ownership_in_conn(conn, doc_id, &mut visited)?;
                Ok(resolved.map(
                    |(ownership, status, combined_sensitivity_text, companion_tags)| {
                        ResolvedDocScope {
                            ownership,
                            version: None,
                            status,
                            full_body: Some(combined_sensitivity_text),
                            extra_tags: companion_tags,
                            memory_visible: true,
                        }
                    },
                ))
            }
            "schedule" => {
                let row = resolve_schedule_ownership_in_conn(conn, doc_id)?;
                Ok(row.map(|(ownership, version, status, title, notes)| {
                    ResolvedDocScope {
                        ownership,
                        version: Some(version),
                        status: Some(status),
                        full_body: Some(format!("{title} {notes}")),
                        extra_tags: Vec::new(),
                        memory_visible: true,
                    }
                }))
            }
            "memory" => {
                let row: Option<(
                    String,
                    i64,
                    String,
                    String,
                    String,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                    Option<String>,
                )> = conn
                    .query_row(
                        "SELECT m.body, m.version, coalesce(a.scope,'legacy'), coalesce(a.scope_id,''),
                                coalesce(a.topic,''), m.source_message_id, s.id, c.id, c.project_id,
                                m.source_capture_id
                         FROM memories m
                         LEFT JOIN assistant_memory_meta a ON a.memory_id = m.id
                         LEFT JOIN messages s ON s.id = m.source_message_id
                         LEFT JOIN conversations c ON c.id = s.conversation_id
                         WHERE m.id = ?1 AND m.state = 'active'",
                        [doc_id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                                r.get(8)?,
                                r.get(9)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    body,
                    version,
                    mem_scope,
                    scope_id,
                    topic,
                    source_message_id,
                    msg_exists,
                    conv_exists,
                    source_project,
                    source_capture_id,
                )) = row
                else {
                    return Ok(None);
                };

                let project_allowed = |p: &str| -> bool {
                    effective_project_id == Some(p)
                        || scope.authorized_projects.iter().any(|ap| ap == p)
                };

                let (visible, ownership) = match mem_scope.as_str() {
                    "global" => (true, DocOwnership::Unassigned),
                    "conversation" => {
                        let ok = !scope_id.is_empty()
                            && scope.conversation_id.as_deref() == Some(scope_id.as_str());
                        (ok, DocOwnership::Unassigned)
                    }
                    "project" => {
                        if scope_id.is_empty() {
                            (false, DocOwnership::Unresolved)
                        } else {
                            let ok = project_allowed(&scope_id);
                            (ok, DocOwnership::Project(scope_id))
                        }
                    }
                    _ => {
                        if doc_id.starts_with("amem-") {
                            (false, DocOwnership::Unresolved)
                        } else {
                            let mut projects = Vec::new();
                            let mut unresolved = false;
                            if source_message_id.is_some() {
                                if msg_exists.is_none() || conv_exists.is_none() {
                                    unresolved = true;
                                } else if let Some(p) = source_project {
                                    projects.push(p);
                                }
                            }
                            if let Some(cap_id) = source_capture_id.as_deref() {
                                let mut visited = HashSet::new();
                                match resolve_capture_ownership_in_conn(conn, cap_id, &mut visited)?
                                {
                                    Some((DocOwnership::Project(p), _, _, _)) => projects.push(p),
                                    Some((DocOwnership::Unassigned, _, _, _)) => {}
                                    Some((DocOwnership::Unresolved, _, _, _)) | None => {
                                        unresolved = true
                                    }
                                }
                            }
                            let own = combine_project_ownership(&projects, unresolved);
                            let ok = match &own {
                                DocOwnership::Project(p) => project_allowed(p),
                                DocOwnership::Unassigned => scope.allow_global_unassigned,
                                DocOwnership::Unresolved => false,
                            };
                            (ok, own)
                        }
                    }
                };

                Ok(Some(ResolvedDocScope {
                    ownership,
                    version: Some(version),
                    status: Some(mem_scope),
                    full_body: Some(format!("{topic} {body}")),
                    extra_tags: Vec::new(),
                    memory_visible: visible,
                }))
            }
            _ => Ok(None),
        }
    }

    fn filter_candidates_in_conn(
        &self,
        conn: &Connection,
        candidates: Vec<(KbSearchHit, String)>,
        scope: &KbSearchScope,
        max_limit: Option<usize>,
    ) -> Result<Vec<ScopedKbHit>> {
        let effective_project_id = resolve_effective_project_id_in_conn(
            conn,
            scope.conversation_id.as_deref(),
            scope.project_id.as_deref(),
        )?;

        let mut scoped_hits = Vec::new();
        for (mut hit, fts_body) in candidates {
            if !scope.allowed_kinds.is_empty()
                && !scope.allowed_kinds.iter().any(|k| k == &hit.doc_kind)
            {
                continue;
            }
            let Some(resolved) = Self::resolve_kb_doc_scope_in_conn(
                conn,
                &hit.doc_id,
                &hit.doc_kind,
                scope,
                effective_project_id.as_deref(),
            )?
            else {
                // Fail closed if authoritative source row is missing.
                continue;
            };

            let allowed = if hit.doc_kind == "memory" {
                resolved.memory_visible
            } else {
                match &resolved.ownership {
                    DocOwnership::Project(doc_proj) => {
                        effective_project_id.as_deref() == Some(doc_proj.as_str())
                            || scope.authorized_projects.iter().any(|p| p == doc_proj)
                    }
                    DocOwnership::Unassigned => scope.allow_global_unassigned,
                    DocOwnership::Unresolved => false,
                }
            };
            if !allowed {
                continue;
            }
            for t in resolved.extra_tags {
                if !hit.tags.contains(&t) {
                    hit.tags.push(t);
                }
            }
            self.populate_related_entities_in_conn(conn, &mut hit);
            let full_body = resolved.full_body.unwrap_or(fts_body);
            let project_id = match resolved.ownership {
                DocOwnership::Project(p) => Some(p),
                DocOwnership::Unassigned | DocOwnership::Unresolved => None,
            };
            scoped_hits.push(ScopedKbHit {
                hit,
                full_body,
                project_id,
                version: resolved.version,
                status: resolved.status,
            });
            if let Some(lim) = max_limit {
                if scoped_hits.len() >= lim {
                    break;
                }
            }
        }
        Ok(scoped_hits)
    }

    pub(crate) fn kb_search_scoped_detailed(
        &self,
        query: &str,
        scope: &KbSearchScope,
        limit: Option<usize>,
    ) -> Result<Vec<ScopedKbHit>> {
        let max_limit = limit.map(|l| l.max(1).min(100));
        // Validate conversation/project consistency before doing work.
        let _ = resolve_effective_project_id_in_conn(
            &self.store.db,
            scope.conversation_id.as_deref(),
            scope.project_id.as_deref(),
        )?;
        let can_return_memories =
            scope.allowed_kinds.is_empty() || scope.allowed_kinds.iter().any(|k| k == "memory");
        if can_return_memories {
            self.ensure_assistant_context()?;
        }
        let candidates = self.kb_search_candidates(query, None, false)?;
        self.filter_candidates_in_conn(&self.store.db, candidates, scope, max_limit)
    }

    /// Pre-LLM scope-aware knowledge base search.
    /// Resolves authoritative owning `project_id` for `note`, `decision`, `capture`,
    /// `schedule`, and `memory` rows before returning hits. When memories can be returned
    /// for a conversation, resolution and `assistant_memory_readers` registration commit
    /// atomically inside a `BEGIN IMMEDIATE` transaction so concurrent forget/supersede
    /// cannot interleave.
    pub fn kb_search_scoped(
        &self,
        query: &str,
        scope: &KbSearchScope,
        limit: usize,
    ) -> Result<Vec<KbSearchHit>> {
        let max_limit = limit.max(1).min(100);
        // Validate conversation/project consistency up front.
        let _ = resolve_effective_project_id_in_conn(
            &self.store.db,
            scope.conversation_id.as_deref(),
            scope.project_id.as_deref(),
        )?;
        let can_return_memories =
            scope.allowed_kinds.is_empty() || scope.allowed_kinds.iter().any(|k| k == "memory");
        if can_return_memories {
            self.ensure_assistant_context()?;
        }
        let candidates = self.kb_search_candidates(query, None, false)?;

        let detailed = if can_return_memories && scope.conversation_id.is_some() {
            let cid = scope.conversation_id.as_deref().unwrap();
            let tx = rusqlite::Transaction::new_unchecked(
                &self.store.db,
                TransactionBehavior::Immediate,
            )?;
            let hits = self.filter_candidates_in_conn(&tx, candidates, scope, Some(max_limit))?;
            let mem_ids: Vec<String> = hits
                .iter()
                .filter(|d| d.hit.doc_kind == "memory")
                .map(|d| d.hit.doc_id.clone())
                .collect();
            crate::assistant_context::record_memory_readers_in_conn(&tx, cid, &mem_ids)?;
            tx.commit()?;
            hits
        } else {
            self.filter_candidates_in_conn(&self.store.db, candidates, scope, Some(max_limit))?
        };

        Ok(detailed.into_iter().map(|d| d.hit).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_sanitize_fts5_query_punctuation() {
        let raw = r#"note: "search" -foo +bar *punctuation* (group) [bracket] {brace} & | ! ? , . ; / \ % ' "#;
        let sanitized = sanitize_fts5_query(raw);
        assert!(!sanitized.contains(':'));
        assert!(!sanitized.contains('*'));
        assert!(!sanitized.contains('('));
        assert!(!sanitized.contains(')'));
        assert!(!sanitized.contains('-'));
        assert!(!sanitized.contains('+'));
        assert!(sanitized.contains("\"note\""));
        assert!(sanitized.contains("\"search\""));
        assert!(sanitized.contains("\"foo\""));
        assert!(sanitized.contains("\"bar\""));
        assert!(sanitized.contains("\"punctuation\""));
    }

    #[test]
    fn test_extract_entity_tags_bilingual() {
        let text = "Meeting with @alice and @张三 regarding #roadmap-v2 and #项目规划 for 2026";
        let (tags, entities) = extract_entity_tags(text);
        assert_eq!(tags, vec!["#roadmap-v2", "#项目规划"]);
        assert_eq!(entities, vec!["@alice", "@张三"]);
    }

    #[test]
    fn test_kb_search_across_kinds_and_languages() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("kernel.sqlite");
        let mut app = LocalApp::open(&db_path).unwrap();

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        let session = app.default_session().unwrap();
        app.accept("req-1", "msg-1", &session, "用户指示".into(), now).unwrap();
        let proj = app.create_project("proj-main", "Main Project", now).unwrap();

        // 1. Note with English and tags
        app.upsert_note(
            "note-1",
            None,
            Some(&session),
            "Project Roadmap",
            "Sprint 1 deliverables and #feature-x with @alice",
            &["planning".to_string()],
            now,
        )
        .unwrap();

        // 2. Note with Chinese
        app.upsert_note(
            "note-2",
            None,
            Some(&session),
            "北京出差会议纪要",
            "与@张三 讨论#预算2026 方案和架构落地",
            &["会议".to_string(), "北京".to_string()],
            now + 1,
        )
        .unwrap();

        // 3. Active Memory
        let mem = app
            .propose_memory(
                "mem-1",
                None,
                Some("msg-1"),
                "用户偏好使用简洁的中文回答，关注#效率",
                None,
            )
            .unwrap();
        app.update_memory_state(&mem.id, "active").unwrap();

        // 4. Decision
        app.record_decision(
            "dec-1",
            &proj.id,
            None,
            "msg-1",
            "采纳 QuickJS 作为沙箱执行引擎",
            "{\"reason\":\"lightweight\"}",
            "accepted",
            None,
        )
        .unwrap();

        // 5. Capture
        app.create_capture(
            "cap-1",
            Some("msg-1"),
            "需要调研 #WebPush 在 iOS 16.4 上的表现 @team",
            now + 2,
        )
        .unwrap();

        // 6. Schedule item
        app.create_schedule_item_with_kind(
            "sched-1",
            None,
            None,
            "团队周会",
            "event",
            now + 1000,
            Some(now + 2000),
            None,
            "讨论季度规划与复盘",
            now + 3,
        )
        .unwrap();

        // Sync index
        let count = app.rebuild_or_sync_kb_index().unwrap();
        assert_eq!(count, 6);

        // Search English
        let hits = app.kb_search("Roadmap", 5).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].doc_id, "note-1");
        assert_eq!(hits[0].doc_kind, "note");
        assert!(hits[0].related_entities.contains(&"#feature-x".to_string()));
        assert!(hits[0].related_entities.contains(&"@alice".to_string()));

        // Search with punctuation and colons
        let hits_punct = app.kb_search("planning: #feature-x* (roadmap)", 5).unwrap();
        assert!(!hits_punct.is_empty());
        assert_eq!(hits_punct[0].doc_id, "note-1");

        // Search Chinese note
        let hits_cn = app.kb_search("北京", 5).unwrap();
        assert!(!hits_cn.is_empty());
        assert_eq!(hits_cn[0].doc_id, "note-2");
        assert!(hits_cn[0].related_entities.contains(&"@张三".to_string()));
        assert!(hits_cn[0].related_entities.contains(&"#预算2026".to_string()));

        // Search decision
        let hits_dec = app.kb_search("QuickJS", 5).unwrap();
        assert!(!hits_dec.is_empty());
        assert_eq!(hits_dec[0].doc_id, "dec-1");
        assert_eq!(hits_dec[0].doc_kind, "decision");

        // Search active memory
        let hits_mem = app.kb_search("简洁", 5).unwrap();
        assert!(!hits_mem.is_empty());
        assert_eq!(hits_mem[0].doc_id, "mem-1");
        assert_eq!(hits_mem[0].doc_kind, "memory");

        // Search capture
        let hits_cap = app.kb_search("WebPush", 5).unwrap();
        assert!(!hits_cap.is_empty());
        assert_eq!(hits_cap[0].doc_id, "cap-1");
        assert_eq!(hits_cap[0].doc_kind, "capture");

        // Search schedule
        let hits_sched = app.kb_search("周会", 5).unwrap();
        assert!(!hits_sched.is_empty());
        assert_eq!(hits_sched[0].doc_id, "sched-1");
        assert_eq!(hits_sched[0].doc_kind, "schedule");
    }

    #[test]
    fn make_snippet_handles_multibyte_cjk_without_panicking() {
        // Reproduces byte-index 599 slicing inside 3-byte UTF-8 char '小' (bytes 597..600).
        let prefix = "中文项目笔记内容测试".repeat(18);
        let body = format!("{prefix}关键词命中位置后面跟着很多小微项目想法与详细说明内容持续延伸直到超过六百字节边界小微验证");
        let snippet = make_snippet(&body, "关键词");
        assert!(snippet.contains("关键词"));
        assert!(snippet.starts_with("..."));
        // Also test unmatched long CJK body
        let fallback = make_snippet(&body, "不存在的词");
        assert!(fallback.ends_with("..."));
    }
}

