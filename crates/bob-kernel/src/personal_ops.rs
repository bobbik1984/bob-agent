//! F3 Personal Assistant domain: Captures, Memories (with provenance and
//! supersede/forget lifecycle), Markdown Notes, Schedule/Calendar items (with
//! `kind`: `'event' | 'todo'`), Decision records, and Replica → Home personal
//! data synchronization (`personal_ops_sync_outbox`).
use crate::{
    app::LocalApp,
    outbox::{digest, Error, Result, Store},
};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const MIGRATION_0007: &str = include_str!("../migrations/0007.sql");

pub(crate) fn migrate(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let hash = digest(MIGRATION_0007.replace("\r\n", "\n").as_bytes());
    let previous: Option<String> = tx
        .query_row(
            "SELECT checksum FROM schema_migrations WHERE version=7",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match previous {
        Some(v) if v != hash => return Err(Error::SchemaMismatch),
        Some(_) => {}
        None => {
            tx.execute_batch(MIGRATION_0007)?;
            tx.execute(
                "INSERT INTO schema_migrations VALUES(7,?1,?2)",
                params![hash, now],
            )?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureItem {
    pub id: String,
    pub origin_device_id: String,
    pub source_message_id: Option<String>,
    pub content_ref: String,
    pub content_sha256: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    pub source_capture_id: Option<String>,
    pub source_message_id: Option<String>,
    pub body: String,
    pub state: String,
    pub supersedes_id: Option<String>,
    pub version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteItem {
    pub id: String,
    pub project_id: Option<String>,
    pub conversation_id: Option<String>,
    pub origin_device_id: String,
    pub title: String,
    pub body_markdown: String,
    pub tags: Vec<String>,
    pub acceptance: String,
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Date-only values stay civil dates, never fabricated midnight timestamps.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTiming {
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub start_date: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub due_date: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub time_zone: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub source_text: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub reference_at: Option<i64>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub inference_note: Option<String>,
}
impl ScheduleTiming {
    pub fn is_empty(&self)->bool { self==&Self::default() }
    pub fn validate(&self,start:Option<i64>,due:Option<i64>)->Result<()> {
        fn date(v:&str)->bool {
            if v.len()!=10 || !v.is_ascii() || &v[4..5]!="-" || &v[7..8]!="-" {return false;}
            let (Ok(y),Ok(m),Ok(d))=(v[..4].parse::<u32>(),v[5..7].parse::<u32>(),v[8..].parse::<u32>()) else{return false;};
            let days=match m {1|3|5|7|8|10|12=>31,4|6|9|11=>30,2=>if y%4==0 && (y%100!=0 || y%400==0){29}else{28},_=>0};
            y>=1 && d>=1 && d<=days
        }
        if self.start_date.as_ref().is_some_and(|v|!date(v) || start.is_some())
            || self.due_date.as_ref().is_some_and(|v|!date(v) || due.is_some())
            || self.start_date.as_ref().zip(self.due_date.as_ref()).is_some_and(|(s,d)|d<s)
            || self.time_zone.as_ref().is_some_and(|v|v.is_empty() || v.len()>64)
            || self.source_text.as_ref().is_some_and(|v|v.len()>4096)
            || self.inference_note.as_ref().is_some_and(|v|v.len()>4096)
            || self.reference_at.is_some_and(|v|v<=0) {return Err(Error::InvalidTransition);}
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleItem {
    #[serde(default, skip_serializing_if="ScheduleTiming::is_empty")]
    pub timing: ScheduleTiming,
    pub id: String,
    pub project_id: Option<String>,
    pub task_id: Option<String>,
    pub origin_device_id: String,
    pub title: String,
    pub kind: String,
    pub start_at: i64,
    pub end_at: Option<i64>,
    pub reminder_at: Option<i64>,
    pub status: String,
    pub notes: String,
    pub acceptance: String,
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionItem {
    pub id: String,
    pub project_id: String,
    pub task_id: Option<String>,
    pub source_message_id: String,
    pub body: String,
    pub rationale_json: String,
    pub status: String,
    pub supersedes_id: Option<String>,
    pub version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalOpSyncEntry {
    pub sync_id: String,
    pub entity_kind: String,
    pub entity_id: String,
    pub op_kind: String,
    pub origin_device_id: String,
    pub home_device_id: String,
    pub home_epoch: i64,
    pub expected_version: i64,
    pub payload_json: String,
    pub payload_sha256: String,
    pub sync_state: String,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub synced_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSyncBundle {
    pub sync_request_id: String,
    pub origin_device_id: String,
    pub home_device_id: String,
    pub home_epoch: i64,
    pub schedules: Vec<ScheduleItem>,
    pub notes: Vec<NoteItem>,
    pub captures: Vec<CaptureItem>,
    pub memories: Vec<MemoryItem>,
    pub decisions: Vec<DecisionItem>,
    pub shared_config_json: String,
    pub payload_sha256: String,
    /// BOB-D-014 spark triage state. Omitted when empty so bundles without triage keep
    /// the exact pre-0011 shape and digest for older peers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture_triage: Vec<crate::spark_inbox::CaptureTriage>,
}

impl PeerSyncBundle {
    pub fn compute_sha256(&self) -> Result<String> {
        let mut canonical = serde_json::json!({
            "sync_request_id": self.sync_request_id,
            "origin_device_id": self.origin_device_id,
            "home_device_id": self.home_device_id,
            "home_epoch": self.home_epoch,
            "schedules": self.schedules,
            "notes": self.notes,
            "captures": self.captures,
            "memories": self.memories,
            "decisions": self.decisions,
            "shared_config_json": self.shared_config_json,
        });
        if !self.capture_triage.is_empty() {
            canonical["capture_triage"] = serde_json::to_value(&self.capture_triage)?;
        }
        Ok(digest(&serde_json::to_vec(&canonical)?))
    }
}

impl LocalApp {
    fn enqueue_personal_sync(
        &self,
        entity_kind: &str,
        entity_id: &str,
        op_kind: &str,
        expected_version: i64,
        payload_json: &str,
        now: i64,
    ) -> Result<()> {
        let Some((home_id, home_epoch, _)) = self.paired_home()? else {
            return Ok(());
        };
        insert_personal_sync(
            &self.store.db,
            &self.origin,
            (&home_id, home_epoch),
            (entity_kind, entity_id, op_kind),
            expected_version,
            payload_json,
            now,
        )
    }
}

/// Append one Replica → Home personal op. Takes a plain connection so callers can run it
/// inside the same transaction as the state change it replicates.
pub(crate) fn insert_personal_sync(
    db: &rusqlite::Connection,
    origin: &str,
    (home_id, home_epoch): (&str, i64),
    (entity_kind, entity_id, op_kind): (&str, &str, &str),
    expected_version: i64,
    payload_json: &str,
    now: i64,
) -> Result<()> {
    let sha = digest(payload_json.as_bytes());
    let sync_id = format!("psync-{entity_kind}-{entity_id}-{expected_version}-{}", &sha[..8]);
    db.execute(
        "INSERT OR REPLACE INTO personal_ops_sync_outbox(
           sync_id,entity_kind,entity_id,op_kind,origin_device_id,home_device_id,home_epoch,
           expected_version,payload_json,payload_sha256,sync_state,last_error,created_at,synced_at
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'pending',NULL,?11,NULL)",
        params![
            sync_id,
            entity_kind,
            entity_id,
            op_kind,
            origin,
            home_id,
            home_epoch,
            expected_version,
            payload_json,
            sha,
            now
        ],
    )?;
    Ok(())
}

impl LocalApp {
    pub fn pending_personal_op_syncs(&self) -> Result<Vec<PersonalOpSyncEntry>> {
        let mut stmt = self.store.db.prepare(
            "SELECT sync_id,entity_kind,entity_id,op_kind,origin_device_id,home_device_id,home_epoch,
                    expected_version,payload_json,payload_sha256,sync_state,last_error,created_at,synced_at
             FROM personal_ops_sync_outbox
             WHERE sync_state='pending'
             ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PersonalOpSyncEntry {
                sync_id: r.get(0)?,
                entity_kind: r.get(1)?,
                entity_id: r.get(2)?,
                op_kind: r.get(3)?,
                origin_device_id: r.get(4)?,
                home_device_id: r.get(5)?,
                home_epoch: r.get(6)?,
                expected_version: r.get(7)?,
                payload_json: r.get(8)?,
                payload_sha256: r.get(9)?,
                sync_state: r.get(10)?,
                last_error: r.get(11)?,
                created_at: r.get(12)?,
                synced_at: r.get(13)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn ack_replica_personal_op(&mut self, sync_id: &str, now: i64) -> Result<()> {
        let row: Option<(String, String)> = self
            .store
            .db
            .query_row(
                "SELECT entity_kind, entity_id FROM personal_ops_sync_outbox WHERE sync_id=?1",
                [sync_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((entity_kind, entity_id)) = row else {
            return Err(Error::InvalidTransition);
        };
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE personal_ops_sync_outbox SET sync_state='synced', synced_at=?2, last_error=NULL WHERE sync_id=?1",
            params![sync_id, now],
        )?;
        match entity_kind.as_str() {
            "note" => {
                tx.execute(
                    "UPDATE notes SET acceptance='home' WHERE id=?1",
                    [&entity_id],
                )?;
            }
            "schedule" => {
                tx.execute(
                    "UPDATE schedule_items SET acceptance='home' WHERE id=?1",
                    [&entity_id],
                )?;
            }
            _ => {}
        }
        tx.commit()?;
        Ok(())
    }

    pub fn host_receive_replica_personal_op(
        &mut self,
        ctx: & crate::home_auth::HomeMessageContext,
        entry: &PersonalOpSyncEntry,
        now: i64,
    ) -> Result<crate::outbox::HomeReceipt> {
        self.store.receive_replica_personal_op_with_receipt(ctx, entry, now)
    }

    pub fn create_capture(
        &mut self,
        id: &str,
        source_message_id: Option<&str>,
        content_ref: &str,
        now: i64,
    ) -> Result<CaptureItem> {
        let id = id.trim();
        let content = content_ref.trim();
        if id.is_empty() || id.len() > 128 || content.is_empty() || content.len() > 256 * 1024 {
            return Err(Error::InvalidTransition);
        }
        let hash = digest(content.as_bytes());
        self.store.db.execute(
            "INSERT INTO captures(id,origin_device_id,source_message_id,content_ref,content_sha256,created_at)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, self.origin, source_message_id, content, hash, now],
        )?;
        let item = CaptureItem {
            id: id.to_owned(),
            origin_device_id: self.origin.clone(),
            source_message_id: source_message_id.map(str::to_owned),
            content_ref: content.to_owned(),
            content_sha256: hash,
            created_at: now,
        };
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync("capture", &item.id, "upsert", 0, &payload, now)?;
        Ok(item)
    }

    /// Ensures the durable `capture_project_links` table exists so project ownership of
    /// project-scoped captures survives deletion of companion notes.
    pub fn ensure_capture_project_links(&self) -> Result<()> {
        crate::kb_search::ensure_capture_project_links_in_conn(&self.store.db)
    }

    /// One durable capture plus its optional project note. Retrying an identical
    /// request after a lost receipt returns the same capture, not a duplicate.
    pub fn capture_with_project(
        &mut self, id: &str, source: Option<&str>, content: &str,
        project: Option<&str>, new_title: Option<&str>, now: i64,
    ) -> Result<CaptureItem> {
        self.ensure_capture_project_links()?;
        self.store.db.execute_batch("SAVEPOINT quick_capture")?;
        let result = (|| {
            let note_id = format!("note-{id}");
            if let Some(existing) = self.list_captures()?.into_iter().find(|c| c.id == id) {
                let note = self.list_notes(None)?.into_iter().find(|n| n.id == note_id);
                let linked_project: Option<String> = self
                    .store
                    .db
                    .query_row(
                        "SELECT project_id FROM capture_project_links WHERE capture_id=?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let recorded_project = linked_project
                    .as_deref()
                    .or_else(|| note.as_ref().and_then(|n| n.project_id.as_deref()));
                if existing.content_ref != content.trim() || existing.source_message_id.as_deref() != source
                    || recorded_project != project {
                    return Err(Error::IdentityConflict);
                }
                return Ok(existing);
            }
            if let Some(pid) = project {
                if pid.is_empty() || pid.len() > 128 || pid.starts_with("local-project:") || pid.contains('\0') {
                    return Err(Error::InvalidTransition);
                }
                let existing: Option<String> = self.store.db.query_row(
                    "SELECT title FROM projects WHERE id=?1 AND status='active'", [pid], |r| r.get(0)
                ).optional()?;
                if let Some(title) = new_title {
                    let title = title.trim();
                    if title.is_empty() || title.len() > 256 { return Err(Error::InvalidTransition); }
                    if let Some(old) = existing {
                        if old != title { return Err(Error::IdentityConflict); }
                    } else {
                        self.store.db.execute(
                            "INSERT INTO projects(id,title,acceptance,status,version,created_at,updated_at) VALUES(?1,?2,'local','active',1,?3,?3)",
                            params![pid,title,now])?;
                    }
                } else if existing.is_none() { return Err(Error::InvalidTransition); }
            } else if new_title.is_some() { return Err(Error::InvalidTransition); }
            let capture = self.create_capture(id, source, content, now)?;
            if let Some(pid) = project {
                self.store.db.execute(
                    "INSERT OR REPLACE INTO capture_project_links(capture_id,project_id,created_at) VALUES(?1,?2,?3)",
                    params![id, pid, now],
                )?;
                let title: String = content.trim().chars().take(60).collect();
                self.upsert_note(&note_id, Some(pid), None, &title, content.trim(),
                    &[format!("capture:{id}")], now)?;
            }
            Ok(capture)
        })();
        match result {
            Ok(item) => { self.store.db.execute_batch("RELEASE quick_capture")?; Ok(item) }
            Err(error) => {
                self.store.db.execute_batch("ROLLBACK TO quick_capture; RELEASE quick_capture")?;
                Err(error)
            }
        }
    }

    pub fn list_captures(&self) -> Result<Vec<CaptureItem>> {
        let mut stmt = self.store.db.prepare(
            "SELECT id,origin_device_id,source_message_id,content_ref,content_sha256,created_at
             FROM captures ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(CaptureItem {
                id: r.get(0)?,
                origin_device_id: r.get(1)?,
                source_message_id: r.get(2)?,
                content_ref: r.get(3)?,
                content_sha256: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn propose_memory(
        &mut self,
        id: &str,
        source_capture_id: Option<&str>,
        source_message_id: Option<&str>,
        body: &str,
        supersedes_id: Option<&str>,
    ) -> Result<MemoryItem> {
        let id = id.trim();
        let body = body.trim();
        if id.is_empty()
            || id.len() > 128
            || body.is_empty()
            || body.len() > 64 * 1024
            || (source_capture_id.is_none() && source_message_id.is_none())
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(prev_id) = supersedes_id {
            let changed = tx.execute(
                "UPDATE memories SET state='superseded', version=version+1 WHERE id=?1 AND state IN ('proposed','active')",
                [prev_id],
            )?;
            if changed != 1 {
                return Err(Error::InvalidTransition);
            }
        }
        tx.execute(
            "INSERT INTO memories(id,source_capture_id,source_message_id,body,state,supersedes_id,version)
             VALUES(?1,?2,?3,?4,'proposed',?5,1)",
            params![id, source_capture_id, source_message_id, body, supersedes_id],
        )?;
        tx.commit()?;
        let item = MemoryItem {
            id: id.to_owned(),
            source_capture_id: source_capture_id.map(str::to_owned),
            source_message_id: source_message_id.map(str::to_owned),
            body: body.to_owned(),
            state: "proposed".to_owned(),
            supersedes_id: supersedes_id.map(str::to_owned),
            version: 1,
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync("memory", &item.id, "upsert", 0, &payload, now)?;
        Ok(item)
    }

    pub fn update_memory_state(&mut self, id: &str, new_state: &str) -> Result<MemoryItem> {
        if !matches!(new_state, "active" | "superseded" | "forgotten") {
            return Err(Error::InvalidTransition);
        }
        self.ensure_assistant_context()?;
        let home=self.paired_home()?;
        let origin=self.origin.clone();
        let now=SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_millis() as i64).unwrap_or(0);
        let tx=self.store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expected_version:i64=tx.query_row("SELECT version FROM memories WHERE id=?1",[id],|r|r.get(0))?;
        if tx.execute("UPDATE memories SET state=?2,version=version+1 WHERE id=?1 AND version=?3",params![id,new_state,expected_version])?!=1 {
            return Err(Error::InvalidTransition);
        }
        let item=tx.query_row("SELECT id,source_capture_id,source_message_id,body,state,supersedes_id,version FROM memories WHERE id=?1",[id],|r|Ok(MemoryItem {
            id:r.get(0)?,source_capture_id:r.get(1)?,source_message_id:r.get(2)?,
            body:r.get(3)?,state:r.get(4)?,supersedes_id:r.get(5)?,version:r.get(6)?,
        }))?;
        if let Some((home_id,home_epoch,_))=home {
            insert_personal_sync(&tx,&origin,(&home_id,home_epoch),("memory",&item.id,"status_change"),expected_version,&serde_json::to_string(&item)?,now)?;
        }
        if new_state=="forgotten" {
            crate::assistant_context::invalidate_memory_readers(&tx,id,None)?;
        }
        tx.commit()?;
        Ok(item)
    }

    pub fn list_memories(&self, active_only: bool) -> Result<Vec<MemoryItem>> {
        let sql = if active_only {
            "SELECT id,source_capture_id,source_message_id,body,state,supersedes_id,version FROM memories WHERE state='active' ORDER BY rowid DESC"
        } else {
            "SELECT id,source_capture_id,source_message_id,body,state,supersedes_id,version FROM memories ORDER BY rowid DESC"
        };
        let mut stmt = self.store.db.prepare(sql)?;
        let rows = stmt.query_map([], |r| {
            Ok(MemoryItem {
                id: r.get(0)?,
                source_capture_id: r.get(1)?,
                source_message_id: r.get(2)?,
                body: r.get(3)?,
                state: r.get(4)?,
                supersedes_id: r.get(5)?,
                version: r.get(6)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_note(
        &mut self,
        id: &str,
        project_id: Option<&str>,
        conversation_id: Option<&str>,
        title: &str,
        body_markdown: &str,
        tags: &[String],
        now: i64,
    ) -> Result<NoteItem> {
        let id = id.trim();
        let title = title.trim();
        if id.is_empty()
            || id.len() > 128
            || title.is_empty()
            || title.len() > 256
            || body_markdown.len() > 512 * 1024
        {
            return Err(Error::InvalidTransition);
        }
        let existing_version: i64 = self
            .store
            .db
            .query_row("SELECT version FROM notes WHERE id=?1", [id], |r| r.get(0))
            .optional()?
            .unwrap_or(0);
        let acceptance = if self.paired_home()?.is_some() {
            "local"
        } else {
            "home"
        };
        let tags_json = serde_json::to_string(tags)?;
        self.store.db.execute(
            "INSERT INTO notes(id,project_id,conversation_id,origin_device_id,title,body_markdown,tags_json,acceptance,version,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?9)
             ON CONFLICT(id) DO UPDATE SET
               project_id=excluded.project_id,
               conversation_id=excluded.conversation_id,
               title=excluded.title,
               body_markdown=excluded.body_markdown,
               tags_json=excluded.tags_json,
               acceptance=excluded.acceptance,
               version=notes.version+1,
               updated_at=excluded.updated_at",
            params![
                id,
                project_id,
                conversation_id,
                self.origin,
                title,
                body_markdown,
                tags_json,
                acceptance,
                now
            ],
        )?;
        let item = self.store.db.query_row(
            "SELECT id,project_id,conversation_id,origin_device_id,title,body_markdown,tags_json,acceptance,version,created_at,updated_at
             FROM notes WHERE id=?1",
            [id],
            |r| {
                let raw_tags: String = r.get(6)?;
                let parsed_tags: Vec<String> =
                    serde_json::from_str(&raw_tags).unwrap_or_default();
                Ok(NoteItem {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    conversation_id: r.get(2)?,
                    origin_device_id: r.get(3)?,
                    title: r.get(4)?,
                    body_markdown: r.get(5)?,
                    tags: parsed_tags,
                    acceptance: r.get(7)?,
                    version: r.get(8)?,
                    created_at: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            },
        )?;
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync("note", &item.id, "upsert", existing_version, &payload, now)?;
        Ok(item)
    }

    pub fn list_notes(&self, project_id: Option<&str>) -> Result<Vec<NoteItem>> {
        let mut stmt = self.store.db.prepare(
            "SELECT id,project_id,conversation_id,origin_device_id,title,body_markdown,tags_json,acceptance,version,created_at,updated_at
             FROM notes
             WHERE (?1 IS NULL OR project_id = ?1)
             ORDER BY updated_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([project_id], |r| {
            let raw_tags: String = r.get(6)?;
            let parsed_tags: Vec<String> = serde_json::from_str(&raw_tags).unwrap_or_default();
            Ok(NoteItem {
                id: r.get(0)?,
                project_id: r.get(1)?,
                conversation_id: r.get(2)?,
                origin_device_id: r.get(3)?,
                title: r.get(4)?,
                body_markdown: r.get(5)?,
                tags: parsed_tags,
                acceptance: r.get(7)?,
                version: r.get(8)?,
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_schedule_item(
        &mut self,
        id: &str,
        project_id: Option<&str>,
        task_id: Option<&str>,
        title: &str,
        start_at: i64,
        end_at: Option<i64>,
        reminder_at: Option<i64>,
        notes: &str,
        now: i64,
    ) -> Result<ScheduleItem> {
        self.create_schedule_item_with_kind(
            id,
            project_id,
            task_id,
            title,
            "event",
            start_at,
            end_at,
            reminder_at,
            notes,
            now,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_schedule_item_with_kind(
        &mut self,
        id: &str,
        project_id: Option<&str>,
        task_id: Option<&str>,
        title: &str,
        kind: &str,
        start_at: i64,
        end_at: Option<i64>,
        reminder_at: Option<i64>,
        notes: &str,
        now: i64,
    ) -> Result<ScheduleItem> {
        self.create_schedule_item_with_timing(id,project_id,task_id,title,kind,start_at,end_at,reminder_at,notes,ScheduleTiming::default(),now)
    }

    pub fn create_schedule_item_with_timing(&mut self,id:&str,project_id:Option<&str>,task_id:Option<&str>,title:&str,kind:&str,
        start_at:i64,end_at:Option<i64>,reminder_at:Option<i64>,notes:&str,timing:ScheduleTiming,now:i64)->Result<ScheduleItem> {
        timing.validate(if start_at==0{None}else{Some(start_at)},end_at)?;
        if kind!="todo" && !timing.is_empty(){return Err(Error::InvalidTransition);}
        let id = id.trim();
        let title = title.trim();
        let kind = kind.trim();
        if id.is_empty()
            || id.len() > 128
            || title.is_empty()
            || title.len() > 256
            || !matches!(kind, "event" | "todo")
            || start_at < 0
            || (kind == "event" && start_at == 0)
            || end_at.is_some_and(|e| e < 0 || (start_at != 0 && e < start_at))
        {
            return Err(Error::InvalidTransition);
        }
        let acceptance = if self.paired_home()?.is_some() {
            "local"
        } else {
            "home"
        };
        self.store.db.execute(
            "INSERT INTO schedule_items(id,project_id,task_id,origin_device_id,title,kind,start_at,end_at,reminder_at,status,notes,acceptance,version,created_at,updated_at,timing_json)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'scheduled',?10,?11,1,?12,?12,?13)",
            params![
                id,
                project_id,
                task_id,
                self.origin,
                title,
                kind,
                start_at,
                end_at,
                reminder_at,
                notes.trim(),
                acceptance,
                now,
                serde_json::to_string(&timing)?
            ],
        )?;
        let item = ScheduleItem {
            timing,
            id: id.to_owned(),
            project_id: project_id.map(str::to_owned),
            task_id: task_id.map(str::to_owned),
            origin_device_id: self.origin.clone(),
            title: title.to_owned(),
            kind: kind.to_owned(),
            start_at,
            end_at,
            reminder_at,
            status: "scheduled".to_owned(),
            notes: notes.trim().to_owned(),
            acceptance: acceptance.to_owned(),
            version: 1,
            created_at: now,
            updated_at: now,
        };
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync("schedule", &item.id, "upsert", 0, &payload, now)?;
        Ok(item)
    }

    /// Compare-and-swap edit; preserve identity, status, duration, reminder and provenance.
    pub fn edit_schedule_item(&mut self, id: &str, expected_version: i64, title: &str,
        start_at: i64, notes: &str, now: i64) -> Result<ScheduleItem> {
        self.edit_schedule_interval(id,expected_version,title,start_at,None,notes,now)
    }

    /// Explicit end override permits resizing; omitted override retains legacy move duration.
    pub fn edit_schedule_interval(&mut self,id:&str,expected_version:i64,title:&str,
        start_at:i64,end_override:Option<Option<i64>>,notes:&str,now:i64)->Result<ScheduleItem> {
        if title.trim().is_empty() || title.len() > 256 || start_at<=0 { return Err(Error::InvalidTransition); }
        self.store.db.execute_batch("SAVEPOINT schedule_edit")?;
        let result = (|| {
            let old = self.list_schedule_items()?.into_iter().find(|s| s.id == id)
                .ok_or(Error::InvalidTransition)?;
            if old.version != expected_version { return Err(Error::InvalidTransition); }
            let shift = start_at.checked_sub(old.start_at).ok_or(Error::InvalidTransition)?;
            let end = match end_override {Some(value)=>value,None=>old.end_at.map(|v| v.checked_add(shift).ok_or(Error::InvalidTransition)).transpose()?};
            if end.is_some_and(|v|v<start_at) {return Err(Error::InvalidTransition);}
            let reminder = old.reminder_at.map(|v| v.checked_add(shift).ok_or(Error::InvalidTransition)).transpose()?;
            let acceptance = if self.paired_home()?.is_some() { "local" } else { "home" };
            let changed = self.store.db.execute(
                "UPDATE schedule_items SET title=?2,start_at=?3,end_at=?4,reminder_at=?5,notes=?6,version=version+1,updated_at=?7,acceptance=?9 WHERE id=?1 AND version=?8",
                params![id,title.trim(),start_at,end,reminder,notes.trim(),now,expected_version,acceptance])?;
            if changed != 1 { return Err(Error::InvalidTransition); }
            let item = self.list_schedule_items()?.into_iter().find(|s| s.id == id).ok_or(Error::InvalidTransition)?;
            self.enqueue_personal_sync("schedule",id,"upsert",expected_version,&serde_json::to_string(&item)?,now)?;
            Ok(item)
        })();
        match result {
            Ok(item) => { self.store.db.execute_batch("RELEASE schedule_edit")?; Ok(item) }
            Err(e) => { self.store.db.execute_batch("ROLLBACK TO schedule_edit; RELEASE schedule_edit")?; Err(e) }
        }
    }

    /// Todo dates are independent; 0 is the legacy storage sentinel for no start.
    /// Unlike calendar moves, editing a todo start must never shift its deadline.
    pub fn edit_todo_item(&mut self,id:&str,expected_version:i64,title:&str,
        project:Option<&str>,start:Option<i64>,due:Option<i64>,notes:&str,now:i64)->Result<ScheduleItem> {
        self.edit_todo_item_with_timing(id,expected_version,title,project,start,due,notes,None,now)
    }
    pub fn edit_todo_item_with_timing(&mut self,id:&str,expected_version:i64,title:&str,
        project:Option<&str>,start:Option<i64>,due:Option<i64>,notes:&str,timing:Option<ScheduleTiming>,now:i64)->Result<ScheduleItem> {
        if title.trim().is_empty() || title.len()>256 || start.is_some_and(|v|v<=0)
            || due.is_some_and(|v|v<=0) || start.zip(due).is_some_and(|(s,d)|d<s) {
            return Err(Error::InvalidTransition);
        }
        self.store.db.execute_batch("SAVEPOINT todo_edit")?;
        let result=(|| {
            let old=self.list_schedule_items()?.into_iter().find(|s|s.id==id && s.kind=="todo")
                .ok_or(Error::InvalidTransition)?;
            if old.version!=expected_version || expected_version==i64::MAX {return Err(Error::InvalidTransition);}
            let explicit=timing.is_some();
            let mut timing=timing.unwrap_or_else(||old.timing.clone());
            if !explicit {if start.is_some(){timing.start_date=None;} if due.is_some(){timing.due_date=None;}}
            timing.validate(start,due)?;
            let acceptance=if self.paired_home()?.is_some(){"local"}else{"home"};
            let changed=self.store.db.execute(
                "UPDATE schedule_items SET title=?2,project_id=?3,start_at=?4,end_at=?5,notes=?6,timing_json=?10,version=version+1,updated_at=?7,acceptance=?8 WHERE id=?1 AND version=?9",
                params![id,title.trim(),project,start.unwrap_or(0),due,notes.trim(),now,acceptance,expected_version,serde_json::to_string(&timing)?])?;
            if changed!=1{return Err(Error::InvalidTransition);}
            let item=self.list_schedule_items()?.into_iter().find(|s|s.id==id).ok_or(Error::InvalidTransition)?;
            self.enqueue_personal_sync("schedule",id,"upsert",expected_version,&serde_json::to_string(&item)?,now)?;
            Ok(item)
        })();
        match result {
            Ok(item)=>{self.store.db.execute_batch("RELEASE todo_edit")?;Ok(item)}
            Err(e)=>{self.store.db.execute_batch("ROLLBACK TO todo_edit; RELEASE todo_edit")?;Err(e)}
        }
    }

    pub fn update_schedule_status(
        &mut self,
        id: &str,
        status: &str,
        now: i64,
    ) -> Result<ScheduleItem> {
        if !matches!(status, "scheduled" | "completed" | "cancelled") {
            return Err(Error::InvalidTransition);
        }
        let prev_ver: Option<i64> = self
            .store
            .db
            .query_row(
                "SELECT version FROM schedule_items WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(expected_version) = prev_ver else {
            return Err(Error::InvalidTransition);
        };
        let acceptance = if self.paired_home()?.is_some() {
            "local"
        } else {
            "home"
        };
        let changed = self.store.db.execute(
            "UPDATE schedule_items SET status=?2, acceptance=?3, version=version+1, updated_at=?4 WHERE id=?1",
            params![id, status, acceptance, now],
        )?;
        if changed != 1 {
            return Err(Error::InvalidTransition);
        }
        let item = self.store.db.query_row(
            "SELECT id,project_id,task_id,origin_device_id,title,kind,start_at,end_at,reminder_at,status,notes,acceptance,version,created_at,updated_at,timing_json
             FROM schedule_items WHERE id=?1",
            [id],
            |r| {
                Ok(ScheduleItem {
                timing: serde_json::from_str(&r.get::<_,String>(15)?).unwrap_or_default(),
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    task_id: r.get(2)?,
                    origin_device_id: r.get(3)?,
                    title: r.get(4)?,
                    kind: r.get(5)?,
                    start_at: r.get(6)?,
                    end_at: r.get(7)?,
                    reminder_at: r.get(8)?,
                    status: r.get(9)?,
                    notes: r.get(10)?,
                    acceptance: r.get(11)?,
                    version: r.get(12)?,
                    created_at: r.get(13)?,
                    updated_at: r.get(14)?,
                })
            },
        )?;
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync(
            "schedule",
            &item.id,
            "status_change",
            expected_version,
            &payload,
            now,
        )?;
        Ok(item)
    }

    pub fn delete_schedule_item(&mut self, id: &str, now: i64) -> Result<ScheduleItem> {
        let id = id.trim();
        if id.is_empty() {
            return Err(Error::InvalidTransition);
        }
        let item = self
            .list_schedule_items()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(Error::InvalidTransition)?;
        let expected_version = item.version;
        let changed = self
            .store
            .db
            .execute("DELETE FROM schedule_items WHERE id=?1", [id])?;
        if changed != 1 {
            return Err(Error::InvalidTransition);
        }
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync("schedule", id, "delete", expected_version, &payload, now)?;
        Ok(item)
    }

    pub fn delete_note(&mut self, id: &str, now: i64) -> Result<NoteItem> {
        let id = id.trim();
        if id.is_empty() {
            return Err(Error::InvalidTransition);
        }
        self.ensure_capture_project_links()?;
        let item = self
            .list_notes(None)?
            .into_iter()
            .find(|n| n.id == id)
            .ok_or(Error::InvalidTransition)?;

        // Preserve durable project ownership for any linked capture before deleting the note.
        let effective_project: Option<String> = if let Some(ref pid) = item.project_id {
            Some(pid.clone())
        } else if let Some(ref cid) = item.conversation_id {
            self.conversation_project_id(cid)?
        } else {
            None
        };
        if let Some(ref pid) = effective_project {
            let mut linked_capture_ids: Vec<String> = Vec::new();
            if let Some(cid) = item.id.strip_prefix("note-") {
                if !cid.is_empty() {
                    linked_capture_ids.push(cid.to_owned());
                }
            }
            for tag in &item.tags {
                if let Some(cid) = tag.strip_prefix("capture:") {
                    if !cid.is_empty() && !linked_capture_ids.iter().any(|x| x == cid) {
                        linked_capture_ids.push(cid.to_owned());
                    }
                }
            }
            for cap_id in linked_capture_ids {
                let cap_exists: bool = self
                    .store
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM captures WHERE id=?1)",
                        [&cap_id],
                        |r| r.get(0),
                    )?;
                if cap_exists {
                    self.store.db.execute(
                        "INSERT OR IGNORE INTO capture_project_links(capture_id,project_id,created_at) VALUES(?1,?2,?3)",
                        params![cap_id, pid, now],
                    )?;
                }
            }
        }

        let expected_version = item.version;
        let changed = self
            .store
            .db
            .execute("DELETE FROM notes WHERE id=?1", [id])?;
        if changed != 1 {
            return Err(Error::InvalidTransition);
        }
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync("note", id, "delete", expected_version, &payload, now)?;
        Ok(item)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_ticket(
        &mut self,
        id: &str,
        title: &str,
        category: &str,
        ticket_meta: &serde_json::Value,
        start_at_ms: Option<i64>,
        end_at_ms: Option<i64>,
        notes_summary: &str,
        now: i64,
    ) -> Result<(NoteItem, Option<ScheduleItem>)> {
        let id = id.trim();
        let title = title.trim();
        let cat = if category.trim().is_empty() { "general" } else { category.trim() };
        if id.is_empty() || title.is_empty() {
            return Err(Error::InvalidTransition);
        }
        let body = serde_json::to_string_pretty(ticket_meta)?;
        let tags = vec!["ticket".to_owned(), format!("ticket:{cat}")];
        let note = self.upsert_note(id, None, None, title, &body, &tags, now)?;
        let mut sched_out = None;
        if let Some(start_at) = start_at_ms {
            let sched_id = format!("sched-{id}");
            let end_at = end_at_ms.filter(|&e| e >= start_at);
            if let Some(existing) = self.list_schedule_items()?.into_iter().find(|s| s.id == sched_id) {
                let updated = self.edit_schedule_interval(
                    &sched_id,
                    existing.version,
                    title,
                    start_at,
                    Some(end_at),
                    notes_summary,
                    now,
                )?;
                sched_out = Some(updated);
            } else {
                let created = self.create_schedule_item_with_kind(
                    &sched_id,
                    None,
                    None,
                    title,
                    "event",
                    start_at,
                    end_at,
                    None,
                    notes_summary,
                    now,
                )?;
                sched_out = Some(created);
            }
        }
        Ok((note, sched_out))
    }

    pub fn list_schedule_items(&self) -> Result<Vec<ScheduleItem>> {
        let mut stmt = self.store.db.prepare(
            "SELECT id,project_id,task_id,origin_device_id,title,kind,start_at,end_at,reminder_at,status,notes,acceptance,version,created_at,updated_at,timing_json
             FROM schedule_items ORDER BY start_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ScheduleItem {
                timing: serde_json::from_str(&r.get::<_,String>(15)?).unwrap_or_default(),
                id: r.get(0)?,
                project_id: r.get(1)?,
                task_id: r.get(2)?,
                origin_device_id: r.get(3)?,
                title: r.get(4)?,
                kind: r.get(5)?,
                start_at: r.get(6)?,
                end_at: r.get(7)?,
                reminder_at: r.get(8)?,
                status: r.get(9)?,
                notes: r.get(10)?,
                acceptance: r.get(11)?,
                version: r.get(12)?,
                created_at: r.get(13)?,
                updated_at: r.get(14)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_decision(
        &mut self,
        id: &str,
        project_id: &str,
        task_id: Option<&str>,
        source_message_id: &str,
        body: &str,
        rationale_json: &str,
        status: &str,
        supersedes_id: Option<&str>,
    ) -> Result<DecisionItem> {
        let id = id.trim();
        let body = body.trim();
        if id.is_empty()
            || body.is_empty()
            || !matches!(status, "proposed" | "accepted" | "superseded" | "rejected")
        {
            return Err(Error::InvalidTransition);
        }
        let _: serde_json::Value = serde_json::from_str(rationale_json)?;
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(prev_id) = supersedes_id {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT version FROM decisions WHERE id=?1 AND project_id=?2",
                    params![prev_id, project_id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(Error::InvalidTransition);
            }
            tx.execute(
                "UPDATE decisions SET status='superseded', version=version+1 WHERE id=?1",
                [prev_id],
            )?;
        }
        tx.execute(
            "INSERT INTO decisions(id,project_id,task_id,source_message_id,body,rationale_json,status,supersedes_id,version)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1)",
            params![
                id,
                project_id,
                task_id,
                source_message_id,
                body,
                rationale_json,
                status,
                supersedes_id
            ],
        )?;
        tx.commit()?;
        let item = DecisionItem {
            id: id.to_owned(),
            project_id: project_id.to_owned(),
            task_id: task_id.map(str::to_owned),
            source_message_id: source_message_id.to_owned(),
            body: body.to_owned(),
            rationale_json: rationale_json.to_owned(),
            status: status.to_owned(),
            supersedes_id: supersedes_id.map(str::to_owned),
            version: 1,
        };
        let payload = serde_json::to_string(&item)?;
        self.enqueue_personal_sync("decision", &item.id, "upsert", 0, &payload, 0)?;
        Ok(item)
    }

    pub fn update_decision_status(&mut self, id: &str, status: &str) -> Result<DecisionItem> {
        if !matches!(status, "proposed" | "accepted" | "superseded" | "rejected") {
            return Err(Error::InvalidTransition);
        }
        let changed = self.store.db.execute(
            "UPDATE decisions SET status=?2, version=version+1 WHERE id=?1",
            params![id, status],
        )?;
        if changed != 1 {
            return Err(Error::InvalidTransition);
        }
        self.store
            .db
            .query_row(
                "SELECT id,project_id,task_id,source_message_id,body,rationale_json,status,supersedes_id,version
                 FROM decisions WHERE id=?1",
                [id],
                |r| {
                    Ok(DecisionItem {
                        id: r.get(0)?,
                        project_id: r.get(1)?,
                        task_id: r.get(2)?,
                        source_message_id: r.get(3)?,
                        body: r.get(4)?,
                        rationale_json: r.get(5)?,
                        status: r.get(6)?,
                        supersedes_id: r.get(7)?,
                        version: r.get(8)?,
                    })
                },
            )
            .map_err(Into::into)
    }

    pub fn list_decisions(&self, project_id: &str) -> Result<Vec<DecisionItem>> {
        let mut stmt = self.store.db.prepare(
            "SELECT id,project_id,task_id,source_message_id,body,rationale_json,status,supersedes_id,version
             FROM decisions WHERE project_id=?1 ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map([project_id], |r| {
            Ok(DecisionItem {
                id: r.get(0)?,
                project_id: r.get(1)?,
                task_id: r.get(2)?,
                source_message_id: r.get(3)?,
                body: r.get(4)?,
                rationale_json: r.get(5)?,
                status: r.get(6)?,
                supersedes_id: r.get(7)?,
                version: r.get(8)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn list_all_decisions(&self) -> Result<Vec<DecisionItem>> {
        let mut stmt = self.store.db.prepare(
            "SELECT id,project_id,task_id,source_message_id,body,rationale_json,status,supersedes_id,version
             FROM decisions ORDER BY rowid DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(DecisionItem {
                id: r.get(0)?,
                project_id: r.get(1)?,
                task_id: r.get(2)?,
                source_message_id: r.get(3)?,
                body: r.get(4)?,
                rationale_json: r.get(5)?,
                status: r.get(6)?,
                supersedes_id: r.get(7)?,
                version: r.get(8)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn export_peer_sync_bundle(
        &self,
        sync_request_id: &str,
        shared_config_json: String,
    ) -> Result<PeerSyncBundle> {
        let (home_device_id, home_epoch): (String, i64) = self
            .store
            .db
            .query_row(
                "SELECT device_id, epoch FROM home_authority WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_else(|| (self.origin.clone(), 1));
        let mut bundle = PeerSyncBundle {
            sync_request_id: sync_request_id.to_owned(),
            origin_device_id: self.origin.clone(),
            home_device_id,
            home_epoch,
            schedules: self.list_schedule_items()?,
            notes: self.list_notes(None)?,
            captures: self.list_captures()?,
            memories: self.list_memories(false)?,
            decisions: self.list_all_decisions()?,
            shared_config_json,
            payload_sha256: String::new(),
            capture_triage: crate::spark_inbox::list_all_triage(&self.store.db)?,
        };
        bundle.payload_sha256 = bundle.compute_sha256()?;
        Ok(bundle)
    }

    pub fn apply_peer_sync_bundle(&mut self, bundle: &PeerSyncBundle, now: i64) -> Result<()> {
        self.store.merge_peer_sync_bundle(bundle, now)
    }

    pub fn host_receive_peer_sync(
        &mut self,
        ctx: &crate::home_auth::HomeMessageContext,
        bundle: &PeerSyncBundle,
        home_shared_config_json: String,
        now: i64,
    ) -> Result<crate::home_result::HomeResult> {
        if ctx.origin_device_id() != bundle.origin_device_id {
            return Err(Error::InvalidTransition);
        }
        self.store.merge_peer_sync_bundle(bundle, now)?;
        let home_bundle = self.export_peer_sync_bundle(
            &format!("{}:home-reply", bundle.sync_request_id),
            home_shared_config_json,
        )?;
        Ok(crate::home_result::HomeResult {
            receipt: Some(crate::outbox::HomeReceipt {
                request_id: bundle.sync_request_id.clone(),
                home_device_id: bundle.home_device_id.clone(),
                home_epoch: bundle.home_epoch,
                payload_sha256: bundle.payload_sha256.clone(),
                accepted: true,
            }),
            execution: None,
            sync_bundle: Some(home_bundle),
        })
    }
}

impl Store {
    /// Home-side idempotent convergence for Replica personal operations (`RV-13`).
    /// - New append items (`expected_version == 0`): idempotent if same ID + same content digest,
    ///   rejected on content conflict.
    /// - Updates (`expected_version > 0`): applied only when Home's current `version == expected_version`,
    ///   otherwise rejected as stale version conflict.
    pub fn receive_replica_personal_op(
        &mut self,
        entry: &PersonalOpSyncEntry,
        now: i64,
    ) -> Result<()> {
        let computed_sha = digest(entry.payload_json.as_bytes());
        if computed_sha != entry.payload_sha256 {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::kb_search::ensure_capture_project_links_in_conn(&tx)?;
        tx.execute(
            "INSERT OR IGNORE INTO devices(id,label,trust_state,created_at) VALUES(?1,?1,'paired',?2)",
            params![entry.origin_device_id, now],
        )?;
        match entry.entity_kind.as_str() {
            "capture" => {
                let cap: CaptureItem = serde_json::from_str(&entry.payload_json)?;
                let existing: Option<String> = tx
                    .query_row(
                        "SELECT content_sha256 FROM captures WHERE id=?1",
                        [&cap.id],
                        |r| r.get(0),
                    )
                    .optional()?;
                match existing {
                    Some(existing_sha) if existing_sha == cap.content_sha256 => {}
                    Some(_) => return Err(Error::InvalidTransition),
                    None => {
                        tx.execute(
                            "INSERT INTO captures(id,origin_device_id,source_message_id,content_ref,content_sha256,created_at)
                             VALUES(?1,?2,?3,?4,?5,?6)",
                            params![
                                cap.id,
                                cap.origin_device_id,
                                cap.source_message_id,
                                cap.content_ref,
                                cap.content_sha256,
                                cap.created_at
                            ],
                        )?;
                    }
                }
                // Backfill durable project link if a companion note already arrived before this capture.
                let note_id = format!("note-{}", cap.id);
                let tag_needle = format!("\"capture:{}\"", cap.id);
                let linked_proj: Option<String> = tx
                    .query_row(
                        "SELECT coalesce(n.project_id, c.project_id)
                         FROM notes n
                         LEFT JOIN conversations c ON c.id = n.conversation_id
                         WHERE n.id = ?1 OR instr(n.tags_json, ?2) > 0
                         LIMIT 1",
                        params![note_id, tag_needle],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                if let Some(pid) = linked_proj {
                    if !pid.trim().is_empty() {
                        tx.execute(
                            "INSERT OR IGNORE INTO capture_project_links(capture_id,project_id,created_at) VALUES(?1,?2,?3)",
                            params![cap.id, pid, now],
                        )?;
                    }
                }
            }
            "note" => {
                let note: NoteItem = serde_json::from_str(&entry.payload_json)?;
                // Preserve durable project ownership for any linked capture on both replicated upsert and delete.
                let existing_meta: Option<(Option<String>, Option<String>, String)> = tx
                    .query_row(
                        "SELECT project_id, conversation_id, tags_json FROM notes WHERE id=?1",
                        [&note.id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let mut effective_project = note.project_id.clone();
                if effective_project.is_none() {
                    if let Some(ref cid) = note.conversation_id {
                        effective_project = tx
                            .query_row(
                                "SELECT project_id FROM conversations WHERE id=?1",
                                [cid],
                                |r| r.get(0),
                            )
                            .optional()?
                            .flatten();
                    }
                }
                if effective_project.is_none() {
                    if let Some((ref ex_pid, ref ex_cid, _)) = existing_meta {
                        if ex_pid.is_some() {
                            effective_project = ex_pid.clone();
                        } else if let Some(ref cid) = ex_cid {
                            effective_project = tx
                                .query_row(
                                    "SELECT project_id FROM conversations WHERE id=?1",
                                    [cid],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .flatten();
                        }
                    }
                }
                if let Some(ref pid) = effective_project {
                    let mut linked_capture_ids: Vec<String> = Vec::new();
                    if let Some(cid) = note.id.strip_prefix("note-") {
                        if !cid.is_empty() {
                            linked_capture_ids.push(cid.to_owned());
                        }
                    }
                    for tag in &note.tags {
                        if let Some(cid) = tag.strip_prefix("capture:") {
                            if !cid.is_empty() && !linked_capture_ids.iter().any(|x| x == cid) {
                                linked_capture_ids.push(cid.to_owned());
                            }
                        }
                    }
                    if let Some((_, _, ref ex_tags_json)) = existing_meta {
                        if let Ok(ex_tags) = serde_json::from_str::<Vec<String>>(ex_tags_json) {
                            for tag in ex_tags {
                                if let Some(cid) = tag.strip_prefix("capture:") {
                                    if !cid.is_empty() && !linked_capture_ids.iter().any(|x| x == cid)
                                    {
                                        linked_capture_ids.push(cid.to_owned());
                                    }
                                }
                            }
                        }
                    }
                    for cap_id in linked_capture_ids {
                        let cap_exists: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM captures WHERE id=?1)",
                            [&cap_id],
                            |r| r.get(0),
                        )?;
                        if cap_exists {
                            tx.execute(
                                "INSERT OR IGNORE INTO capture_project_links(capture_id,project_id,created_at) VALUES(?1,?2,?3)",
                                params![cap_id, pid, now],
                            )?;
                        }
                    }
                }
                if entry.op_kind == "delete" {
                    tx.execute("DELETE FROM notes WHERE id=?1", [&note.id])?;
                    tx.commit()?;
                    return Ok(());
                }
                let existing: Option<(i64, String, String)> = tx
                    .query_row(
                        "SELECT version, title, body_markdown FROM notes WHERE id=?1",
                        [&note.id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let tags_json = serde_json::to_string(&note.tags)?;
                match existing {
                    None => {
                        if entry.expected_version != 0 {
                            return Err(Error::InvalidTransition);
                        }
                        tx.execute(
                            "INSERT INTO notes(id,project_id,conversation_id,origin_device_id,title,body_markdown,tags_json,acceptance,version,created_at,updated_at)
                             VALUES(?1,?2,?3,?4,?5,?6,?7,'home',?8,?9,?10)",
                            params![
                                note.id,
                                note.project_id,
                                note.conversation_id,
                                note.origin_device_id,
                                note.title,
                                note.body_markdown,
                                tags_json,
                                note.version,
                                note.created_at,
                                note.updated_at
                            ],
                        )?;
                    }
                    Some((cur_ver, cur_title, cur_body)) => {
                        if entry.expected_version == 0
                            && cur_ver == note.version
                            && cur_title == note.title
                            && cur_body == note.body_markdown
                        {
                            // Idempotent retry of initial creation
                        } else if cur_ver != entry.expected_version {
                            return Err(Error::InvalidTransition);
                        } else {
                            tx.execute(
                                "UPDATE notes SET title=?2, body_markdown=?3, tags_json=?4, acceptance='home', version=version+1, updated_at=?5 WHERE id=?1",
                                params![note.id, note.title, note.body_markdown, tags_json, now],
                            )?;
                        }
                    }
                }
            }
            "schedule" => {
                let sched: ScheduleItem = serde_json::from_str(&entry.payload_json)?;
                if entry.op_kind == "delete" {
                    tx.execute("DELETE FROM schedule_items WHERE id=?1", [&sched.id])?;
                    tx.commit()?;
                    return Ok(());
                }
                let existing: Option<(i64, String, String)> = tx
                    .query_row(
                        "SELECT version, title, status FROM schedule_items WHERE id=?1",
                        [&sched.id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                match existing {
                    None => {
                        if entry.expected_version != 0 {
                            return Err(Error::InvalidTransition);
                        }
                        tx.execute(
                            "INSERT INTO schedule_items(id,project_id,task_id,origin_device_id,title,kind,start_at,end_at,reminder_at,status,notes,acceptance,version,created_at,updated_at,timing_json)
                             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'home',?12,?13,?14,?15)",
                            params![
                                sched.id,
                                sched.project_id,
                                sched.task_id,
                                sched.origin_device_id,
                                sched.title,
                                sched.kind,
                                sched.start_at,
                                sched.end_at,
                                sched.reminder_at,
                                sched.status,
                                sched.notes,
                                sched.version,
                                sched.created_at,
                                sched.updated_at,serde_json::to_string(&sched.timing)?
                            ],
                        )?;
                    }
                    Some((cur_ver, cur_title, cur_status)) => {
                        if cur_ver == sched.version
                            && cur_title == sched.title
                            && cur_status == sched.status
                            && tx.query_row(
                                "SELECT COUNT(*) FROM schedule_items WHERE id=?1 AND project_id IS ?2 AND task_id IS ?3 AND kind=?4 AND start_at=?5 AND end_at IS ?6 AND reminder_at IS ?7 AND notes=?8 AND timing_json=?9",
                                params![sched.id,sched.project_id,sched.task_id,sched.kind,sched.start_at,sched.end_at,sched.reminder_at,sched.notes,serde_json::to_string(&sched.timing)?],
                                |row| row.get::<_, i64>(0),
                            )? == 1
                        {
                            // Idempotent retry
                        } else if cur_ver != entry.expected_version {
                            return Err(Error::InvalidTransition);
                        } else {
                            tx.execute(
                                "UPDATE schedule_items SET status=?2, notes=?3, acceptance='home', version=version+1, updated_at=?4,title=?5,project_id=?6,start_at=?7,end_at=?8,timing_json=?9,reminder_at=?10 WHERE id=?1",
                                params![sched.id, sched.status, sched.notes, now,sched.title,sched.project_id,sched.start_at,sched.end_at,serde_json::to_string(&sched.timing)?,sched.reminder_at],
                            )?;
                        }
                    }
                }
            }
            "memory" => {
                let mem: MemoryItem = serde_json::from_str(&entry.payload_json)?;
                let existing: Option<(i64, String, String)> = tx
                    .query_row(
                        "SELECT version, body, state FROM memories WHERE id=?1",
                        [&mem.id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                match existing {
                    None => {
                        if entry.expected_version != 0 {
                            return Err(Error::InvalidTransition);
                        }
                        tx.execute(
                            "INSERT INTO memories(id,source_capture_id,source_message_id,body,state,supersedes_id,version)
                             VALUES(?1,?2,?3,?4,?5,?6,?7)",
                            params![
                                mem.id,
                                mem.source_capture_id,
                                mem.source_message_id,
                                mem.body,
                                mem.state,
                                mem.supersedes_id,
                                mem.version
                            ],
                        )?;
                    }
                    Some((cur_ver, cur_body, cur_state)) => {
                        if cur_ver == mem.version && cur_body == mem.body && cur_state == mem.state
                        {
                            // Idempotent retry
                        } else if cur_ver != entry.expected_version || cur_body != mem.body {
                            return Err(Error::InvalidTransition);
                        } else {
                            tx.execute(
                                "UPDATE memories SET state=?2, version=version+1 WHERE id=?1",
                                params![mem.id, mem.state],
                            )?;
                        }
                    }
                }
            }
            "decision" => {
                let dec: DecisionItem = serde_json::from_str(&entry.payload_json)?;
                tx.execute(
                    "INSERT OR IGNORE INTO projects(id,title,acceptance,status,version,created_at,updated_at)
                     VALUES(?1,'Synced Workspace','home','active',1,?2,?2)",
                    params![dec.project_id, now],
                )?;
                let conv_id = format!("sync-conv:{}", dec.project_id);
                tx.execute(
                    "INSERT OR IGNORE INTO conversations(id,project_id,title,acceptance,version,created_at)
                     VALUES(?1,?2,'Synced Conversation','home',1,?3)",
                    params![conv_id, dec.project_id, now],
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO messages(id,conversation_id,origin_device_id,role,content_json,acceptance,created_at)
                     VALUES(?1,?2,?3,'user',?4,'home',?5)",
                    params![
                        dec.source_message_id,
                        conv_id,
                        entry.origin_device_id,
                        serde_json::json!({"text": dec.body}).to_string(),
                        now
                    ],
                )?;
                if let Some(ref tid) = dec.task_id {
                    tx.execute(
                        "INSERT OR IGNORE INTO tasks(id,project_id,source_message_id,title,status,constraints_json,version,created_at,updated_at)
                         VALUES(?1,?2,?3,?4,'completed','{}',1,?5,?5)",
                        params![tid, dec.project_id, dec.source_message_id, dec.body, now],
                    )?;
                }
                let existing: Option<(i64, String)> = tx
                    .query_row(
                        "SELECT version, status FROM decisions WHERE id=?1",
                        [&dec.id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match existing {
                    None => {
                        tx.execute(
                            "INSERT INTO decisions(id,project_id,task_id,source_message_id,body,rationale_json,status,supersedes_id,version)
                             VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,?8)",
                            params![
                                dec.id,
                                dec.project_id,
                                dec.task_id,
                                dec.source_message_id,
                                dec.body,
                                dec.rationale_json,
                                dec.status,
                                dec.version
                            ],
                        )?;
                    }
                    Some((cur_ver, _)) => {
                        if dec.version >= cur_ver {
                            tx.execute(
                                "UPDATE decisions SET status=?2, version=?3 WHERE id=?1",
                                params![dec.id, dec.status, dec.version.max(cur_ver + 1)],
                            )?;
                        }
                    }
                }
            }
            "capture_triage" => {
                let triage: crate::spark_inbox::CaptureTriage =
                    serde_json::from_str(&entry.payload_json)?;
                if triage.capture_id != entry.entity_id {
                    return Err(Error::InvalidTransition);
                }
                crate::spark_inbox::receive_replica_triage(&tx, &triage, entry.expected_version, now)?;
            }
            _ => return Err(Error::InvalidTransition),
        }
        tx.commit()?;
        Ok(())
    }

    pub fn receive_replica_personal_op_with_receipt(
        &mut self,
        ctx: &crate::home_auth::HomeMessageContext,
        entry: &PersonalOpSyncEntry,
        now: i64,
    ) -> Result<crate::outbox::HomeReceipt> {
        if ctx.origin_device_id() != entry.origin_device_id {
            return Err(Error::InvalidTransition);
        }
        self.receive_replica_personal_op(entry, now)?;
        Ok(crate::outbox::HomeReceipt {
            request_id: entry.sync_id.clone(),
            home_device_id: entry.home_device_id.clone(),
            home_epoch: entry.home_epoch,
            payload_sha256: entry.payload_sha256.clone(),
            accepted: true,
        })
    }

    pub fn merge_peer_sync_bundle(&mut self, bundle: &PeerSyncBundle, now: i64) -> Result<()> {
        let computed = bundle.compute_sha256()?;
        if computed != bundle.payload_sha256 {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO devices(id,label,trust_state,created_at) VALUES(?1,?1,'paired',?2)",
            params![bundle.origin_device_id, now],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO devices(id,label,trust_state,created_at) VALUES(?1,?1,'paired',?2)",
            params![bundle.home_device_id, now],
        )?;

        for cap in &bundle.captures {
            tx.execute(
                "INSERT OR IGNORE INTO devices(id,label,trust_state,created_at) VALUES(?1,?1,'paired',?2)",
                params![cap.origin_device_id, now],
            )?;
            if let Some(ref mid) = cap.source_message_id {
                let msg_exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1)",
                    [mid],
                    |r| r.get(0),
                )?;
                if !msg_exists {
                    let conv_id = "sync-conv-default";
                    tx.execute(
                        "INSERT OR IGNORE INTO conversations(id,project_id,title,acceptance,version,created_at)
                         VALUES(?1,NULL,'Synced Conversation','home',1,?2)",
                        params![conv_id, cap.created_at],
                    )?;
                    tx.execute(
                        "INSERT OR IGNORE INTO messages(id,conversation_id,origin_device_id,role,content_json,acceptance,created_at)
                         VALUES(?1,?2,?3,'user',?4,'home',?5)",
                        params![
                            mid,
                            conv_id,
                            cap.origin_device_id,
                            serde_json::json!({"text": cap.content_ref}).to_string(),
                            cap.created_at
                        ],
                    )?;
                }
            }
            tx.execute(
                "INSERT OR IGNORE INTO captures(id,origin_device_id,source_message_id,content_ref,content_sha256,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    cap.id,
                    cap.origin_device_id,
                    cap.source_message_id,
                    cap.content_ref,
                    cap.content_sha256,
                    cap.created_at
                ],
            )?;
        }

        crate::spark_inbox::merge_triage(&tx, &bundle.capture_triage)?;

        for note in &bundle.notes {
            tx.execute(
                "INSERT OR IGNORE INTO devices(id,label,trust_state,created_at) VALUES(?1,?1,'paired',?2)",
                params![note.origin_device_id, now],
            )?;
            if let Some(ref pid) = note.project_id {
                tx.execute(
                    "INSERT OR IGNORE INTO projects(id,title,acceptance,status,version,created_at,updated_at)
                     VALUES(?1,'Synced Project','home','active',1,?2,?2)",
                    params![pid, note.created_at],
                )?;
            }
            if let Some(ref cid) = note.conversation_id {
                tx.execute(
                    "INSERT OR IGNORE INTO conversations(id,project_id,title,acceptance,version,created_at)
                     VALUES(?1,?2,'Synced Conversation','home',1,?3)",
                    params![cid, note.project_id, note.created_at],
                )?;
            }
            let tags_json = serde_json::to_string(&note.tags)?;
            let existing: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT version, updated_at FROM notes WHERE id=?1",
                    [&note.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match existing {
                None => {
                    tx.execute(
                        "INSERT INTO notes(id,project_id,conversation_id,origin_device_id,title,body_markdown,tags_json,acceptance,version,created_at,updated_at)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,'home',?8,?9,?10)",
                        params![
                            note.id,
                            note.project_id,
                            note.conversation_id,
                            note.origin_device_id,
                            note.title,
                            note.body_markdown,
                            tags_json,
                            note.version.max(1),
                            note.created_at,
                            note.updated_at
                        ],
                    )?;
                }
                Some((cur_ver, cur_updated)) => {
                    if note.version > cur_ver
                        || (note.version == cur_ver && note.updated_at >= cur_updated)
                    {
                        if let Some(ref pid) = note.project_id {
                            tx.execute(
                                "INSERT OR IGNORE INTO projects(id,title,acceptance,status,version,created_at,updated_at)
                                 VALUES(?1,'Synced Project','home','active',1,?2,?2)",
                                params![pid, note.created_at],
                            )?;
                        }
                        tx.execute(
                            "UPDATE notes SET project_id=?2, title=?3, body_markdown=?4, tags_json=?5, acceptance='home', version=?6, updated_at=?7 WHERE id=?1",
                            params![
                                note.id,
                                note.project_id,
                                note.title,
                                note.body_markdown,
                                tags_json,
                                note.version.max(cur_ver),
                                note.updated_at.max(cur_updated)
                            ],
                        )?;
                    }
                }
            }
        }

        for sched in &bundle.schedules {
            tx.execute(
                "INSERT OR IGNORE INTO devices(id,label,trust_state,created_at) VALUES(?1,?1,'paired',?2)",
                params![sched.origin_device_id, now],
            )?;
            if let Some(ref pid) = sched.project_id {
                tx.execute(
                    "INSERT OR IGNORE INTO projects(id,title,acceptance,status,version,created_at,updated_at)
                     VALUES(?1,'Synced Project','home','active',1,?2,?2)",
                    params![pid, sched.created_at],
                )?;
            }
            let existing: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT version, updated_at FROM schedule_items WHERE id=?1",
                    [&sched.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let kind = if matches!(sched.kind.as_str(), "event" | "todo") {
                sched.kind.as_str()
            } else {
                "event"
            };
            match existing {
                None => {
                    tx.execute(
                        "INSERT INTO schedule_items(id,project_id,task_id,origin_device_id,title,kind,start_at,end_at,reminder_at,status,notes,acceptance,version,created_at,updated_at,timing_json)
                         VALUES(?1,?2,NULL,?3,?4,?5,?6,?7,?8,?9,?10,'home',?11,?12,?13,?14)",
                        params![
                            sched.id,
                            sched.project_id,
                            sched.origin_device_id,
                            sched.title,
                            kind,
                            sched.start_at,
                            sched.end_at,
                            sched.reminder_at,
                            sched.status,
                            sched.notes,
                            sched.version.max(1),
                            sched.created_at,
                            sched.updated_at,serde_json::to_string(&sched.timing)?
                        ],
                    )?;
                }
                Some((cur_ver, cur_updated)) => {
                    if sched.version > cur_ver
                        || (sched.version == cur_ver && sched.updated_at >= cur_updated)
                    {
                        tx.execute(
                            "UPDATE schedule_items SET title=?2, kind=?3, start_at=?4, end_at=?5, reminder_at=?6, status=?7, notes=?8, acceptance='home', version=?9, updated_at=?10,timing_json=?11,project_id=?12 WHERE id=?1",
                            params![
                                sched.id,
                                sched.title,
                                kind,
                                sched.start_at,
                                sched.end_at,
                                sched.reminder_at,
                                sched.status,
                                sched.notes,
                                sched.version.max(cur_ver),
                                sched.updated_at.max(cur_updated),serde_json::to_string(&sched.timing)?,sched.project_id
                            ],
                        )?;
                    }
                }
            }
        }

        for mem in &bundle.memories {
            let mut src_cap = mem.source_capture_id.clone();
            let src_msg = mem.source_message_id.clone();
            if let Some(ref cid) = src_cap {
                let cap_exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM captures WHERE id=?1)",
                    [cid],
                    |r| r.get(0),
                )?;
                if !cap_exists {
                    tx.execute(
                        "INSERT OR IGNORE INTO captures(id,origin_device_id,source_message_id,content_ref,content_sha256,created_at)
                         VALUES(?1,?2,NULL,?3,?4,?5)",
                        params![
                            cid,
                            bundle.origin_device_id,
                            mem.body,
                            digest(mem.body.as_bytes()),
                            now
                        ],
                    )?;
                }
            }
            if let Some(ref mid) = src_msg {
                let msg_exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1)",
                    [mid],
                    |r| r.get(0),
                )?;
                if !msg_exists {
                    let conv_id = "sync-conv-default";
                    tx.execute(
                        "INSERT OR IGNORE INTO conversations(id,project_id,title,acceptance,version,created_at)
                         VALUES(?1,NULL,'Synced Conversation','home',1,?2)",
                        params![conv_id, now],
                    )?;
                    tx.execute(
                        "INSERT OR IGNORE INTO messages(id,conversation_id,origin_device_id,role,content_json,acceptance,created_at)
                         VALUES(?1,?2,?3,'user',?4,'home',?5)",
                        params![
                            mid,
                            conv_id,
                            bundle.origin_device_id,
                            serde_json::json!({"text": mem.body}).to_string(),
                            now
                        ],
                    )?;
                }
            }
            if src_cap.is_none() && src_msg.is_none() {
                let fallback_cap = format!("sync-cap:{}", mem.id);
                tx.execute(
                    "INSERT OR IGNORE INTO captures(id,origin_device_id,source_message_id,content_ref,content_sha256,created_at)
                     VALUES(?1,?2,NULL,?3,?4,?5)",
                    params![
                        fallback_cap,
                        bundle.origin_device_id,
                        mem.body,
                        digest(mem.body.as_bytes()),
                        now
                    ],
                )?;
                src_cap = Some(fallback_cap);
            }
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT version FROM memories WHERE id=?1",
                    [&mem.id],
                    |r| r.get(0),
                )
                .optional()?;
            match existing {
                None => {
                    tx.execute(
                        "INSERT INTO memories(id,source_capture_id,source_message_id,body,state,supersedes_id,version)
                         VALUES(?1,?2,?3,?4,?5,NULL,?6)",
                        params![
                            mem.id,
                            src_cap,
                            src_msg,
                            mem.body,
                            mem.state,
                            mem.version.max(1)
                        ],
                    )?;
                }
                Some(cur_ver) => {
                    if mem.version >= cur_ver {
                        tx.execute(
                            "UPDATE memories SET body=?2, state=?3, version=?4 WHERE id=?1",
                            params![mem.id, mem.body, mem.state, mem.version.max(cur_ver)],
                        )?;
                    }
                }
            }
        }

        for dec in &bundle.decisions {
            tx.execute(
                "INSERT OR IGNORE INTO projects(id,title,acceptance,status,version,created_at,updated_at)
                 VALUES(?1,'Synced Workspace','home','active',1,?2,?2)",
                params![dec.project_id, now],
            )?;
            let conv_id = format!("sync-conv:{}", dec.project_id);
            tx.execute(
                "INSERT OR IGNORE INTO conversations(id,project_id,title,acceptance,version,created_at)
                 VALUES(?1,?2,'Synced Conversation','home',1,?3)",
                params![conv_id, dec.project_id, now],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO messages(id,conversation_id,origin_device_id,role,content_json,acceptance,created_at)
                 VALUES(?1,?2,?3,'user',?4,'home',?5)",
                params![
                    dec.source_message_id,
                    conv_id,
                    bundle.origin_device_id,
                    serde_json::json!({"text": dec.body}).to_string(),
                    now
                ],
            )?;
            if let Some(ref tid) = dec.task_id {
                tx.execute(
                    "INSERT OR IGNORE INTO tasks(id,project_id,source_message_id,title,status,constraints_json,version,created_at,updated_at)
                     VALUES(?1,?2,?3,?4,'completed','{}',1,?5,?5)",
                    params![tid, dec.project_id, dec.source_message_id, dec.body, now],
                )?;
            }
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT version FROM decisions WHERE id=?1",
                    [&dec.id],
                    |r| r.get(0),
                )
                .optional()?;
            let rationale = if serde_json::from_str::<serde_json::Value>(&dec.rationale_json).is_ok() {
                dec.rationale_json.as_str()
            } else {
                "{}"
            };
            match existing {
                None => {
                    tx.execute(
                        "INSERT INTO decisions(id,project_id,task_id,source_message_id,body,rationale_json,status,supersedes_id,version)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,?8)",
                        params![
                            dec.id,
                            dec.project_id,
                            dec.task_id,
                            dec.source_message_id,
                            dec.body,
                            rationale,
                            dec.status,
                            dec.version.max(1)
                        ],
                    )?;
                }
                Some(cur_ver) => {
                    if dec.version >= cur_ver {
                        tx.execute(
                            "UPDATE decisions SET body=?2, rationale_json=?3, status=?4, version=?5 WHERE id=?1",
                            params![
                                dec.id,
                                dec.body,
                                rationale,
                                dec.status,
                                dec.version.max(cur_ver)
                            ],
                        )?;
                    }
                }
            }
        }

        tx.execute(
            "UPDATE personal_ops_sync_outbox SET sync_state='synced', synced_at=?1, last_error=NULL WHERE sync_state='pending'",
            [now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn export_peer_sync_bundle(
        &self,
        sync_request_id: &str,
        origin_device_id: &str,
        shared_config_json: String,
    ) -> Result<PeerSyncBundle> {
        let (home_device_id, home_epoch): (String, i64) = self
            .db
            .query_row(
                "SELECT device_id, epoch FROM home_authority WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or_else(|| (origin_device_id.to_owned(), 1));
        let mut sched_stmt = self.db.prepare(
            "SELECT id,project_id,task_id,origin_device_id,title,kind,start_at,end_at,reminder_at,status,notes,acceptance,version,created_at,updated_at,timing_json
             FROM schedule_items ORDER BY start_at ASC, rowid ASC",
        )?;
        let schedules = sched_stmt
            .query_map([], |r| {
                Ok(ScheduleItem {
                timing: serde_json::from_str(&r.get::<_,String>(15)?).unwrap_or_default(),
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    task_id: r.get(2)?,
                    origin_device_id: r.get(3)?,
                    title: r.get(4)?,
                    kind: r.get(5)?,
                    start_at: r.get(6)?,
                    end_at: r.get(7)?,
                    reminder_at: r.get(8)?,
                    status: r.get(9)?,
                    notes: r.get(10)?,
                    acceptance: r.get(11)?,
                    version: r.get(12)?,
                    created_at: r.get(13)?,
                    updated_at: r.get(14)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut note_stmt = self.db.prepare(
            "SELECT id,project_id,conversation_id,origin_device_id,title,body_markdown,tags_json,acceptance,version,created_at,updated_at
             FROM notes ORDER BY updated_at DESC, rowid DESC",
        )?;
        let notes = note_stmt
            .query_map([], |r| {
                let raw_tags: String = r.get(6)?;
                let parsed_tags: Vec<String> = serde_json::from_str(&raw_tags).unwrap_or_default();
                Ok(NoteItem {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    conversation_id: r.get(2)?,
                    origin_device_id: r.get(3)?,
                    title: r.get(4)?,
                    body_markdown: r.get(5)?,
                    tags: parsed_tags,
                    acceptance: r.get(7)?,
                    version: r.get(8)?,
                    created_at: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut cap_stmt = self.db.prepare(
            "SELECT id,origin_device_id,source_message_id,content_ref,content_sha256,created_at
             FROM captures ORDER BY created_at DESC, rowid DESC",
        )?;
        let captures = cap_stmt
            .query_map([], |r| {
                Ok(CaptureItem {
                    id: r.get(0)?,
                    origin_device_id: r.get(1)?,
                    source_message_id: r.get(2)?,
                    content_ref: r.get(3)?,
                    content_sha256: r.get(4)?,
                    created_at: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut mem_stmt = self.db.prepare(
            "SELECT id,source_capture_id,source_message_id,body,state,supersedes_id,version
             FROM memories ORDER BY rowid DESC",
        )?;
        let memories = mem_stmt
            .query_map([], |r| {
                Ok(MemoryItem {
                    id: r.get(0)?,
                    source_capture_id: r.get(1)?,
                    source_message_id: r.get(2)?,
                    body: r.get(3)?,
                    state: r.get(4)?,
                    supersedes_id: r.get(5)?,
                    version: r.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut dec_stmt = self.db.prepare(
            "SELECT id,project_id,task_id,source_message_id,body,rationale_json,status,supersedes_id,version
             FROM decisions ORDER BY rowid DESC",
        )?;
        let decisions = dec_stmt
            .query_map([], |r| {
                Ok(DecisionItem {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    task_id: r.get(2)?,
                    source_message_id: r.get(3)?,
                    body: r.get(4)?,
                    rationale_json: r.get(5)?,
                    status: r.get(6)?,
                    supersedes_id: r.get(7)?,
                    version: r.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut bundle = PeerSyncBundle {
            sync_request_id: sync_request_id.to_owned(),
            origin_device_id: origin_device_id.to_owned(),
            home_device_id,
            home_epoch,
            schedules,
            notes,
            captures,
            memories,
            decisions,
            shared_config_json,
            payload_sha256: String::new(),
            capture_triage: crate::spark_inbox::list_all_triage(&self.db)?,
        };
        bundle.payload_sha256 = bundle.compute_sha256()?;
        Ok(bundle)
    }

    pub fn receive_peer_sync(
        &mut self,
        ctx: &crate::home_auth::HomeMessageContext,
        bundle: &PeerSyncBundle,
        home_shared_config_json: String,
        now: i64,
    ) -> Result<crate::home_result::HomeResult> {
        if ctx.origin_device_id() != bundle.origin_device_id {
            return Err(Error::InvalidTransition);
        }
        self.merge_peer_sync_bundle(bundle, now)?;
        let home_bundle = self.export_peer_sync_bundle(
            &format!("{}:home-reply", bundle.sync_request_id),
            &bundle.home_device_id,
            home_shared_config_json,
        )?;
        Ok(crate::home_result::HomeResult {
            receipt: Some(crate::outbox::HomeReceipt {
                request_id: bundle.sync_request_id.clone(),
                home_device_id: bundle.home_device_id.clone(),
                home_epoch: bundle.home_epoch,
                payload_sha256: bundle.payload_sha256.clone(),
                accepted: true,
            }),
            execution: None,
            sync_bundle: Some(home_bundle),
        })
    }
}
