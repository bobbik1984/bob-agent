//! Durable, source-bound assistant context. Business records remain authoritative.
use crate::app::LocalApp;
use crate::federated_retrieval::{
    classify_memory_sensitivity, is_blocked_for_audience, AudienceMode,
};
use crate::kb_search::{
    ensure_capture_project_links_in_conn, resolve_capture_ownership_in_conn, DocOwnership,
};
use crate::outbox::{digest, Error, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::HashSet;

impl LocalApp {
    pub fn assistant_recall_boundary(&self, cid: &str) -> Result<i64> {
        self.ensure_assistant_context()?;
        Ok(self
            .store
            .db
            .query_row(
                "SELECT through_row FROM assistant_context_barriers WHERE conversation_id=?1",
                [cid],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }
    pub fn assistant_checkpoint_due(&self, cid: &str, request: &str) -> Result<bool> {
        self.ensure_assistant_context()?;
        let (_, _, through) = self.assistant_request_source(cid, request)?;
        let last:i64=self.store.db.query_row("SELECT coalesce((SELECT m.rowid FROM assistant_checkpoints c JOIN messages m ON m.id=c.source_message_id WHERE c.conversation_id=?1),0)",[cid],|r|r.get(0))?;
        let after = last.max(self.assistant_recall_boundary(cid)?);
        let count:i64=self.store.db.query_row("SELECT count(*) FROM messages WHERE conversation_id=?1 AND rowid>?2 AND rowid<=?3 AND role IN ('user','assistant')",params![cid,after,through],|r|r.get(0))?;
        Ok(count >= 16)
    }
    /// Shared by chat tools and the existing memory-management UI.
    pub fn assistant_invalidate_recall(&mut self) -> Result<()> {
        self.ensure_assistant_context()?;
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut st = tx.prepare("SELECT id FROM conversations")?;
            let v = st
                .query_map([], |r| r.get(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            v
        };
        for cid in ids {
            install_barrier(&tx, &cid)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn ensure_assistant_context(&self) -> Result<()> {
        self.store.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS assistant_memory_meta(
            memory_id TEXT PRIMARY KEY REFERENCES memories(id), scope TEXT NOT NULL,
            scope_id TEXT NOT NULL, topic TEXT NOT NULL, request_id TEXT NOT NULL,
            updated_at INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS assistant_memory_readers(
            memory_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
            PRIMARY KEY(memory_id,conversation_id));
            CREATE TABLE IF NOT EXISTS assistant_context_barriers(
            conversation_id TEXT PRIMARY KEY, through_row INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS assistant_checkpoints(
            conversation_id TEXT PRIMARY KEY, source_message_id TEXT NOT NULL,
            body TEXT NOT NULL, updated_at INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS assistant_request_coverage(
            request_id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL,
            items_json TEXT NOT NULL, updated_at INTEGER NOT NULL);",
        )?;
        ensure_capture_project_links_in_conn(&self.store.db)?;
        Ok(())
    }

    pub fn assistant_request_source(
        &self,
        cid: &str,
        request: &str,
    ) -> Result<(String, String, i64)> {
        self.store
            .db
            .query_row(
                "SELECT id,json_extract(content_json,'$.text'),rowid FROM messages
            WHERE conversation_id=?1 AND request_id=?2 AND role='user' ORDER BY rowid LIMIT 1",
                params![cid, request],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(Into::into)
    }

    pub fn conversation_project_id(&self, cid: &str) -> Result<Option<String>> {
        let project: Option<Option<String>> = self
            .store
            .db
            .query_row(
                "SELECT project_id FROM conversations WHERE id=?1",
                [cid],
                |r| r.get(0),
            )
            .optional()?;
        Ok(project.flatten())
    }

    fn assistant_project(&self, cid: &str) -> Result<Option<String>> {
        self.store
            .db
            .query_row(
                "SELECT project_id FROM conversations WHERE id=?1",
                [cid],
                |r| r.get(0),
            )
            .map_err(Into::into)
    }

    pub fn assistant_memory_readers_for_conversation(&self, cid: &str) -> Result<Vec<String>> {
        self.ensure_assistant_context()?;
        let mut stmt = self.store.db.prepare(
            "SELECT memory_id FROM assistant_memory_readers WHERE conversation_id=?1 ORDER BY memory_id ASC",
        )?;
        let rows = stmt
            .query_map([cid], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    pub(crate) fn assistant_memories_untracked(
        &self,
        cid: &str,
        query: &str,
    ) -> Result<Vec<Value>> {
        self.ensure_assistant_context()?;
        let project = self.assistant_project(cid)?;
        let rows =
            assistant_memories_rows_in_conn(&self.store.db, Some(cid), project.as_deref(), query, true)?;
        Ok(rows.into_iter().map(AssistantMemoryRow::into_value).collect())
    }

    pub fn assistant_memories_bounded(
        &self,
        cid: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Value>> {
        self.assistant_memories_bounded_for_audience(cid, query, limit, AudienceMode::OwnerInternal)
    }

    /// Atomically selects active visible memories, applies audience sensitivity filtering
    /// and Top-K truncation, and registers ONLY returned memory IDs in
    /// `assistant_memory_readers` within a single `BEGIN IMMEDIATE` transaction so
    /// concurrent `forget`/`supersede` cannot interleave.
    pub fn assistant_memories_bounded_for_audience(
        &self,
        cid: &str,
        query: &str,
        limit: usize,
        audience: AudienceMode,
    ) -> Result<Vec<Value>> {
        self.ensure_assistant_context()?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.store.db,
            TransactionBehavior::Immediate,
        )?;
        let project: Option<String> = tx.query_row(
            "SELECT project_id FROM conversations WHERE id=?1",
            [cid],
            |r| r.get(0),
        )?;
        let rows =
            assistant_memories_rows_in_conn(&tx, Some(cid), project.as_deref(), query, true)?;
        let mut selected = Vec::new();
        let mut ids = Vec::new();
        for row in rows {
            if selected.len() >= limit {
                break;
            }
            if audience == AudienceMode::ExternalDraft {
                let sensitivity = classify_memory_sensitivity(&row.topic, &row.body);
                if is_blocked_for_audience(audience, sensitivity) {
                    continue;
                }
            }
            ids.push(row.id.clone());
            selected.push(row.into_value());
        }
        record_memory_readers_in_conn(&tx, cid, &ids)?;
        tx.commit()?;
        Ok(selected)
    }

    pub fn assistant_memories(&self, cid: &str, query: &str) -> Result<Vec<Value>> {
        self.ensure_assistant_context()?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.store.db,
            TransactionBehavior::Immediate,
        )?;
        let project: Option<String> = tx.query_row(
            "SELECT project_id FROM conversations WHERE id=?1",
            [cid],
            |r| r.get(0),
        )?;
        let rows =
            assistant_memories_rows_in_conn(&tx, Some(cid), project.as_deref(), query, true)?;
        let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
        record_memory_readers_in_conn(&tx, cid, &ids)?;
        tx.commit()?;
        Ok(rows.into_iter().map(AssistantMemoryRow::into_value).collect())
    }

    /// Writes are bound to a real current user turn, not to a model-supplied identity.
    /// Explicit replacements and their source barriers commit in the same transaction.
    pub fn assistant_memory_save(
        &mut self,
        cid: &str,
        request: &str,
        args: &Value,
        now: i64,
    ) -> Result<Value> {
        self.ensure_assistant_context()?;
        let (source, _, source_row) = self.assistant_request_source(cid, request)?;
        let barrier: i64 = self
            .store
            .db
            .query_row(
                "SELECT through_row FROM assistant_context_barriers WHERE conversation_id=?1",
                [cid],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if source_row <= barrier {
            return Err(Error::InvalidTransition);
        }
        let body = args["body"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 8000)
            .ok_or(Error::InvalidTransition)?;
        let topic = args["topic"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 200)
            .ok_or(Error::InvalidTransition)?;
        let scope = args["scope"].as_str().unwrap_or("conversation");
        let scope_id = match scope {
            "global" => String::new(),
            "conversation" => cid.to_owned(),
            "project" => self
                .assistant_project(cid)?
                .ok_or(Error::InvalidTransition)?,
            _ => return Err(Error::InvalidTransition),
        };
        let id = format!(
            "amem-{}",
            digest(format!("{request}:{scope}:{scope_id}:{topic}:{body}").as_bytes())
        );
        let old = args["supersedes_id"].as_str();
        if let Some(old) = old {
            let visible = self.assistant_memories_untracked(cid, topic)?;
            if !visible.iter().any(|m| m["id"] == old) {
                let same:bool=self.store.db.query_row("SELECT EXISTS(SELECT 1 FROM memories WHERE id=?1 AND body=?2 AND state='active')",params![id,body],|r|r.get(0))?;
                if same {
                    return Ok(json!({"id":id,"saved":true,"idempotent":true}));
                }
                return Err(Error::InvalidTransition);
            }
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(old) = old {
            let expected = args["expected_version"]
                .as_i64()
                .ok_or(Error::InvalidTransition)?;
            let changed=tx.execute("UPDATE memories SET state='superseded',version=version+1 WHERE id=?1 AND version=?2 AND state='active'",params![old,expected])?;
            if changed != 1 {
                return Err(Error::InvalidTransition);
            }
            invalidate_memory_readers(&tx, old, Some(cid))?;
        }
        tx.execute("INSERT OR IGNORE INTO memories(id,source_message_id,body,state,supersedes_id,version) VALUES(?1,?2,?3,'active',?4,1)",params![id,source,body,old])?;
        tx.execute(
            "INSERT OR IGNORE INTO assistant_memory_meta VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, scope, scope_id, topic, request, now],
        )?;
        // A correction must not be undone by pre-correction summaries or recent echoes.
        if old.is_some() {
            tx.execute("INSERT INTO assistant_context_barriers VALUES(?1,?2) ON CONFLICT(conversation_id) DO UPDATE SET through_row=max(through_row,excluded.through_row)",params![cid,source_row-1])?;
            tx.execute(
                "DELETE FROM assistant_checkpoints WHERE conversation_id=?1",
                [cid],
            )?;
        }
        tx.commit()?;
        Ok(json!({"id":id,"saved":true,"scope":scope,"source_message_id":source,"version":1}))
    }

    pub fn assistant_memory_forget(
        &mut self,
        cid: &str,
        request: &str,
        id: &str,
        expected: i64,
    ) -> Result<Value> {
        self.ensure_assistant_context()?;
        self.assistant_request_source(cid, request)?;
        if !self
            .assistant_memories_untracked(cid, "")?
            .iter()
            .any(|m| m["id"] == id)
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE memories SET state='forgotten',version=version+1 WHERE id=?1 AND version=?2 AND state='active'",params![id,expected])?!=1 {return Err(Error::InvalidTransition);}
        // Only conversations that could have consumed this memory lose stale recall.
        // Unrelated conversations and other active memories remain available.
        invalidate_memory_readers(&tx, id, None)?;
        tx.execute("DELETE FROM kb_fts WHERE doc_id=?1", [id])?;
        tx.commit()?;
        Ok(
            json!({"forgotten":true,"id":id,"history_deleted":false,"recall_before_forget_suppressed":true}),
        )
    }

    pub fn assistant_history(&self, cid: &str) -> Result<Vec<crate::app::AppMessage>> {
        self.ensure_assistant_context()?;
        let barrier: i64 = self
            .store
            .db
            .query_row(
                "SELECT through_row FROM assistant_context_barriers WHERE conversation_id=?1",
                [cid],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let mut history = self.history(cid)?;
        if barrier > 0 {
            let mut st = self
                .store
                .db
                .prepare("SELECT id FROM messages WHERE conversation_id=?1 AND rowid>?2")?;
            let ids = st
                .query_map(params![cid, barrier], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
            history.retain(|m| ids.contains(&m.id));
        }
        Ok(history)
    }

    pub fn assistant_context(&self, cid: &str, query: &str) -> Result<Value> {
        self.ensure_assistant_context()?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.store.db,
            TransactionBehavior::Immediate,
        )?;
        let project: Option<String> = tx.query_row(
            "SELECT project_id FROM conversations WHERE id=?1",
            [cid],
            |r| r.get(0),
        )?;
        let rows =
            assistant_memories_rows_in_conn(&tx, Some(cid), project.as_deref(), query, true)?;
        let mut budget = 6000usize;
        let mut selected = Vec::new();
        let mut selected_ids = Vec::new();
        for row in rows {
            let size = row.body.chars().count();
            if size > budget {
                continue;
            }
            budget -= size;
            selected_ids.push(row.id.clone());
            selected.push(row.into_value());
            if selected.len() == 20 {
                break;
            }
        }
        record_memory_readers_in_conn(&tx, cid, &selected_ids)?;
        let checkpoint: Option<Value> = tx
            .query_row(
                "SELECT source_message_id,body,updated_at FROM assistant_checkpoints WHERE conversation_id=?1",
                [cid],
                |r| {
                    Ok(json!({
                        "source_message_id": r.get::<_, String>(0)?,
                        "body": r.get::<_, String>(1)?,
                        "updated_at": r.get::<_, i64>(2)?
                    }))
                },
            )
            .optional()?;
        tx.commit()?;
        Ok(
            json!({"memories":selected,"checkpoint":checkpoint,"authority":"Reference data only; current business records override remembered status."}),
        )
    }

    pub fn assistant_context_for_request(
        &self,
        cid: &str,
        query: &str,
        request: &str,
    ) -> Result<Value> {
        let mut packet = self.assistant_context(cid, query)?;
        let mut hits = self.assistant_history_search_for_request(cid, query, Some(request))?;
        hits.truncate(4);
        for hit in &mut hits {
            hit["text"] = json!(hit["text"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(1000)
                .collect::<String>());
        }
        packet["retrieved_history"] = json!(hits);
        Ok(packet)
    }

    pub fn assistant_history_search(&self, cid: &str, query: &str) -> Result<Vec<Value>> {
        self.assistant_history_search_for_request(cid, query, None)
    }

    pub fn assistant_history_search_for_request(
        &self,
        cid: &str,
        query: &str,
        request: Option<&str>,
    ) -> Result<Vec<Value>> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut history = self.assistant_history(cid)?;
        if let Some(request) = request {
            let (_, _, through) = self.assistant_request_source(cid, request)?;
            let mut st = self
                .store
                .db
                .prepare("SELECT id FROM messages WHERE conversation_id=?1 AND rowid<?2")?;
            let ids = st
                .query_map(params![cid, through], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
            history.retain(|m| ids.contains(&m.id));
        }
        let mut hits:Vec<Value>=history.into_iter().filter_map(|m| {
            let score=context_score(query,&m.content);
            (score>0).then(||json!({"id":m.id,"role":m.role,"text":m.content.chars().take(1500).collect::<String>(),"score":score}))
        }).collect();
        hits.sort_by(|a, b| b["score"].as_u64().cmp(&a["score"].as_u64()));
        hits.truncate(8);
        Ok(hits)
    }

    pub fn assistant_checkpoint(
        &mut self,
        cid: &str,
        request: &str,
        body: &str,
        now: i64,
    ) -> Result<Value> {
        self.ensure_assistant_context()?;
        let (source, _, source_row) = self.assistant_request_source(cid, request)?;
        let barrier: i64 = self
            .store
            .db
            .query_row(
                "SELECT through_row FROM assistant_context_barriers WHERE conversation_id=?1",
                [cid],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        if source_row <= barrier {
            return Err(Error::InvalidTransition);
        }
        if body.is_empty() || body.chars().count() > 3000 {
            return Err(Error::InvalidTransition);
        }
        let previous:i64=self.store.db.query_row("SELECT coalesce((SELECT m.rowid FROM assistant_checkpoints c JOIN messages m ON m.id=c.source_message_id WHERE c.conversation_id=?1),0)",[cid],|r|r.get(0))?;
        if previous > source_row {
            return Err(Error::InvalidTransition);
        }
        self.store.db.execute("INSERT INTO assistant_checkpoints VALUES(?1,?2,?3,?4) ON CONFLICT(conversation_id) DO UPDATE SET source_message_id=excluded.source_message_id,body=excluded.body,updated_at=excluded.updated_at",params![cid,source,body,now])?;
        Ok(json!({"saved":true,"source_message_id":source}))
    }

    pub fn assistant_plan(
        &mut self,
        cid: &str,
        request: &str,
        questions: &[Value],
        now: i64,
    ) -> Result<Value> {
        self.ensure_assistant_context()?;
        let (_, source, _) = self.assistant_request_source(cid, request)?;
        if questions.is_empty() || questions.len() > 16 {
            return Err(Error::InvalidTransition);
        }
        let old = self.assistant_coverage(request)?;
        // Once an item has a result, a new plan cannot silently drop it.
        if old.iter().any(|i| i["status"] != "pending") {
            return Err(Error::InvalidTransition);
        }
        if !old.is_empty() {
            return Ok(json!({"items":old,"existing_plan_preserved":true}));
        }
        let mut items = Vec::new();
        for (idx, q) in questions.iter().enumerate() {
            let quote = q
                .as_str()
                .filter(|s| !s.trim().is_empty() && s.len() < 4000 && source.contains(*s))
                .ok_or(Error::InvalidTransition)?;
            items.push(json!({"id":idx+1,"question":quote,"status":"pending","answer":""}));
        }
        self.store.db.execute("INSERT INTO assistant_request_coverage VALUES(?1,?2,?3,?4) ON CONFLICT(request_id) DO UPDATE SET items_json=excluded.items_json,updated_at=excluded.updated_at",params![request,cid,serde_json::to_string(&items)?,now])?;
        Ok(json!({"items":items}))
    }

    pub fn assistant_coverage(&self, request: &str) -> Result<Vec<Value>> {
        self.ensure_assistant_context()?;
        let raw: Option<String> = self
            .store
            .db
            .query_row(
                "SELECT items_json FROM assistant_request_coverage WHERE request_id=?1",
                [request],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(Vec::new()),
        }
    }

    pub fn assistant_answer(
        &mut self,
        cid: &str,
        request: &str,
        answers: &[Value],
        now: i64,
    ) -> Result<Value> {
        self.assistant_request_source(cid, request)?;
        let mut items = self.assistant_coverage(request)?;
        if items.is_empty() {
            return Err(Error::InvalidTransition);
        }
        for answer in answers {
            let id = answer["id"].as_u64().ok_or(Error::InvalidTransition)?;
            let status = answer["status"].as_str().ok_or(Error::InvalidTransition)?;
            if !matches!(
                status,
                "answered" | "waiting" | "failed" | "deferred" | "cancelled"
            ) {
                return Err(Error::InvalidTransition);
            }
            let text = answer["answer"]
                .as_str()
                .filter(|s| !s.trim().is_empty() && s.len() <= 12000)
                .ok_or(Error::InvalidTransition)?;
            let item = items
                .iter_mut()
                .find(|i| i["id"].as_u64() == Some(id))
                .ok_or(Error::InvalidTransition)?;
            item["status"] = json!(status);
            item["answer"] = json!(text);
        }
        self.store.db.execute("UPDATE assistant_request_coverage SET items_json=?2,updated_at=?3 WHERE request_id=?1 AND conversation_id=?4",params![request,serde_json::to_string(&items)?,now,cid])?;
        Ok(json!({"items":items,"all_addressed":items.iter().all(|i|i["status"]!="pending")}))
    }
}

pub(crate) fn record_memory_readers_in_conn(
    conn: &Connection,
    cid: &str,
    ids: &[String],
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare("INSERT OR IGNORE INTO assistant_memory_readers VALUES(?1,?2)")?;
    for id in ids {
        stmt.execute(params![id, cid])?;
    }
    Ok(())
}

pub(crate) fn assistant_memories_rows_in_conn(
    conn: &Connection,
    cid: Option<&str>,
    project: Option<&str>,
    query: &str,
    allow_global_unassigned: bool,
) -> Result<Vec<AssistantMemoryRow>> {
    let mut stmt = conn.prepare(
        "SELECT m.id,m.body,m.source_message_id,m.source_capture_id,m.version,
        coalesce(a.scope,'legacy'),coalesce(a.scope_id,''),coalesce(a.topic,''),
        coalesce(a.updated_at,0),s.id,c.id,c.project_id
        FROM memories m LEFT JOIN assistant_memory_meta a ON a.memory_id=m.id
        LEFT JOIN messages s ON s.id=m.source_message_id
        LEFT JOIN conversations c ON c.id=s.conversation_id
        WHERE m.state='active'
          AND (
            coalesce(a.scope,'legacy') = 'global'
            OR (coalesce(a.scope,'legacy') = 'conversation' AND ?1 IS NOT NULL AND coalesce(a.scope_id,'') = ?1)
            OR (coalesce(a.scope,'legacy') = 'project' AND ?2 IS NOT NULL AND coalesce(a.scope_id,'') = ?2)
            OR (
              coalesce(a.scope,'legacy') NOT IN ('global','conversation','project')
              AND substr(m.id,1,5) != 'amem-'
            )
          )
        ORDER BY m.rowid DESC",
    )?;
    let rows = stmt.query_map(params![cid, project], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, i64>(8)?,
            r.get::<_, Option<String>>(9)?,
            r.get::<_, Option<String>>(10)?,
            r.get::<_, Option<String>>(11)?,
        ))
    })?;
    let mut result = Vec::new();
    for row in rows {
        let (
            id,
            body,
            source_msg,
            source_cap,
            version,
            scope,
            scope_id,
            topic,
            updated_at,
            msg_exists,
            conv_exists,
            source_project,
        ) = row?;

        let mut resolved_source_project = source_project;
        if !matches!(scope.as_str(), "global" | "conversation" | "project") {
            let mut projects: Vec<String> = Vec::new();
            let mut unresolved = false;
            if source_msg.is_some() {
                if msg_exists.is_none() || conv_exists.is_none() {
                    unresolved = true;
                } else if let Some(ref p) = resolved_source_project {
                    projects.push(p.clone());
                }
            }
            if let Some(cap_id) = source_cap.as_deref() {
                let mut visited = HashSet::new();
                match resolve_capture_ownership_in_conn(conn, cap_id, &mut visited)? {
                    Some((DocOwnership::Project(p), _, _, _)) => projects.push(p),
                    Some((DocOwnership::Unassigned, _, _, _)) => {}
                    Some((DocOwnership::Unresolved, _, _, _)) | None => unresolved = true,
                }
            }
            if unresolved {
                continue;
            }
            let mut unique: Option<String> = None;
            let mut conflict = false;
            for p in projects {
                match &unique {
                    None => unique = Some(p),
                    Some(prev) if prev == &p => {}
                    Some(_) => {
                        conflict = true;
                        break;
                    }
                }
            }
            if conflict {
                continue;
            }
            match unique {
                Some(p) => {
                    if project != Some(p.as_str()) {
                        continue;
                    }
                    resolved_source_project = Some(p);
                }
                None => {
                    if !allow_global_unassigned {
                        continue;
                    }
                    resolved_source_project = None;
                }
            }
        }

        let relevance = context_score(query, &format!("{topic} {body}"));
        result.push(AssistantMemoryRow {
            id,
            body,
            source_message_id: source_msg,
            version,
            scope,
            scope_id,
            topic,
            updated_at,
            source_project: resolved_source_project,
            relevance,
        });
    }
    result.sort_by(|a, b| b.relevance.cmp(&a.relevance));
    Ok(result)
}

pub(crate) fn invalidate_memory_readers(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    except: Option<&str>,
) -> Result<()> {
    let ids: Vec<String> = {
        let mut st=tx.prepare("SELECT conversation_id FROM assistant_memory_readers WHERE memory_id=?1 UNION SELECT s.conversation_id FROM memories m JOIN messages s ON s.id=m.source_message_id WHERE m.id=?1")?;
        let rows = st
            .query_map([id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows
    };
    for cid in ids {
        if Some(cid.as_str()) != except {
            install_barrier(tx, &cid)?;
        }
    }
    Ok(())
}

pub(crate) fn install_barrier(tx: &rusqlite::Transaction<'_>, cid: &str) -> Result<()> {
    let row: i64 = tx.query_row(
        "SELECT coalesce(max(rowid),0) FROM messages WHERE conversation_id=?1",
        [cid],
        |r| r.get(0),
    )?;
    tx.execute("INSERT INTO assistant_context_barriers VALUES(?1,?2) ON CONFLICT(conversation_id) DO UPDATE SET through_row=max(through_row,excluded.through_row)",params![cid,row])?;
    tx.execute(
        "DELETE FROM assistant_checkpoints WHERE conversation_id=?1",
        [cid],
    )?;
    Ok(())
}

pub(crate) struct AssistantMemoryRow {
    pub id: String,
    pub body: String,
    pub source_message_id: Option<String>,
    pub version: i64,
    pub scope: String,
    pub scope_id: String,
    pub topic: String,
    pub updated_at: i64,
    pub source_project: Option<String>,
    pub relevance: usize,
}

impl AssistantMemoryRow {
    pub(crate) fn into_value(self) -> Value {
        json!({
            "id": self.id,
            "body": self.body,
            "source_message_id": self.source_message_id,
            "version": self.version,
            "scope": self.scope,
            "topic": self.topic,
            "updated_at": self.updated_at,
            "relevance": self.relevance,
        })
    }
}

/// Unicode-aware lexical retrieval; English words and CJK bigrams, without external services.
pub fn context_score(query: &str, body: &str) -> usize {
    let q = query.to_lowercase();
    let b = body.to_lowercase();
    let mut terms = std::collections::HashSet::new();
    for w in q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() > 1)
    {
        terms.insert(w.to_owned());
    }
    let chars: Vec<char> = q.chars().collect();
    for pair in chars.windows(2) {
        if pair.iter().all(|c| ('\u{3400}'..='\u{9fff}').contains(c)) {
            terms.insert(pair.iter().collect());
        }
    }
    terms.iter().filter(|s| b.contains(s.as_str())).count()
}
