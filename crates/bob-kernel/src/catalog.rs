//! Multi-project, multi-conversation directory catalog, per-session view state
//! (draft with revision CAS, scroll anchor/offset, unread tracking), and
//! device-grouped / project-grouped projection.
use crate::{
    app::LocalApp,
    outbox::{digest, Error, LocalAccepted, Result},
};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;

const MIGRATION_0005: &str = include_str!("../migrations/0005.sql");

fn default_project_version() -> i64 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectItem {
    pub id: String,
    pub title: String,
    pub status: String,
    #[serde(default = "default_project_version")]
    pub version: i64,
    pub conversation_count: i64,
    pub unread_count: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationViewState {
    pub conversation_id: String,
    pub draft: String,
    pub draft_revision: i64,
    pub scroll_anchor_message_id: Option<String>,
    pub scroll_offset: i64,
    pub last_read_message_id: Option<String>,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceUiPreferences {
    pub selected_conversation_id: String,
    pub sidebar_group_mode: String,
    pub locale: String,
    pub theme: String,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationItem {
    pub id: String,
    pub project_id: Option<String>,
    pub project_title: Option<String>,
    pub title: String,
    pub acceptance: String,
    pub can_delete: bool,
    pub target_device_id: String,
    pub target_device_label: String,
    pub target_device_online: bool,
    pub status_reason: String,
    pub message_count: i64,
    pub unread_count: i64,
    pub has_running_execution: bool,
    pub last_message_preview: String,
    pub updated_at: i64,
    pub view_state: ConversationViewState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceDirectoryGroup {
    pub device_id: String,
    pub label: String,
    pub role: String,
    pub availability_state: String,
    pub immediate_execution_available: bool,
    pub status_reason: String,
    pub conversations: Vec<ConversationItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSnapshot {
    pub selected_conversation_id: String,
    pub default_session_id: String,
    pub preferences: DeviceUiPreferences,
    pub projects: Vec<ProjectItem>,
    pub conversations: Vec<ConversationItem>,
    pub standalone_conversations: Vec<ConversationItem>,
    pub device_groups: Vec<DeviceDirectoryGroup>,
}

pub(crate) fn migrate(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let hash = digest(MIGRATION_0005.replace("\r\n", "\n").as_bytes());
    let previous: Option<String> = tx
        .query_row(
            "SELECT checksum FROM schema_migrations WHERE version=5",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match previous {
        Some(v) if v != hash => return Err(Error::SchemaMismatch),
        Some(_) => {}
        None => {
            tx.execute_batch(MIGRATION_0005)?;
            tx.execute(
                "INSERT INTO schema_migrations VALUES(5,?1,?2)",
                params![hash, now],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn ensure_bootstrap_catalog_in_tx(
    tx: &Transaction<'_>,
    origin: &str,
    default_session: &str,
    now: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE conversations SET project_id=NULL WHERE project_id LIKE 'local-project:%' OR project_id LIKE 'direct-project:%'",
        [],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO conversations(id,project_id,title,acceptance,version,created_at) VALUES(?1,NULL,'','local',1,?2)",
        params![default_session, now],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO conversation_view_states(origin_device_id,conversation_id,draft,draft_revision,scroll_anchor_message_id,scroll_offset,last_read_message_id,updated_at) VALUES(?1,?2,'',0,NULL,0,NULL,?3)",
        params![origin, default_session, now],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO device_ui_preferences(origin_device_id,selected_conversation_id,sidebar_group_mode,locale,theme,updated_at) VALUES(?1,?2,'project','zh-CN','system',?3)",
        params![origin, default_session, now],
    )?;
    tx.execute(
        "UPDATE device_ui_preferences SET selected_conversation_id=?2 WHERE origin_device_id=?1 AND (selected_conversation_id IS NULL OR NOT EXISTS(SELECT 1 FROM conversations c WHERE c.id=device_ui_preferences.selected_conversation_id AND c.archived_at IS NULL))",
        params![origin, default_session],
    )?;
    Ok(())
}

fn valid_id(id: &str) -> bool {
    let trimmed = id.trim();
    !trimmed.is_empty() && trimmed.len() <= 128 && !trimmed.contains('\0')
}

fn has_running_execution(db: &rusqlite::Connection, cid: &str) -> Result<bool> {
    let local_running: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM executions e JOIN tasks t ON t.id=e.task_id JOIN messages m ON m.id=t.source_message_id WHERE m.conversation_id=?1 AND e.status IN ('pending','dispatching','running','paused','unknown'))",
        [&cid],
        |r| r.get(0),
    )?;
    let remote_running: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM domain_events e JOIN intent_outbox o ON o.request_id=e.request_id WHERE e.object_kind='remote_execution' AND o.session_id=?1 AND NOT EXISTS(SELECT 1 FROM domain_events newer WHERE newer.object_kind='remote_execution' AND newer.request_id=e.request_id AND newer.object_version>e.object_version) AND json_extract(e.payload_json,'$.status') IN ('pending','dispatching','running','paused','unknown'))",
        [&cid],
        |r| r.get(0),
    )?;
    Ok(local_running || remote_running)
}

impl LocalApp {
    pub(crate) fn ensure_active_conversation(&self, session_id: &str) -> Result<()> {
        if session_id.trim().is_empty() {
            return Err(Error::InvalidTransition);
        }
        let exists: bool = self.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?1 AND archived_at IS NULL)",
            [session_id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(Error::InvalidTransition);
        }
        Ok(())
    }

    pub fn selected_conversation(&self) -> Result<String> {
        let selected: Option<String> = self
            .store
            .db
            .query_row(
                "SELECT selected_conversation_id FROM device_ui_preferences WHERE origin_device_id=?1",
                [&self.origin],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(selected.unwrap_or_else(|| self.session.clone()))
    }

    pub fn accept_with_draft_revision(
        &mut self,
        request_id: &str,
        message_id: &str,
        session_id: &str,
        content: String,
        expected_draft_revision: Option<i64>,
        now: i64,
    ) -> Result<LocalAccepted> {
        let accepted = self.accept(request_id, message_id, session_id, content, now)?;
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO conversation_view_states(origin_device_id,conversation_id,draft,draft_revision,scroll_anchor_message_id,scroll_offset,last_read_message_id,updated_at) VALUES(?1,?2,'',0,NULL,0,?3,?4)",
            params![self.origin, session_id, message_id, now],
        )?;
        if let Some(expected_rev) = expected_draft_revision {
            tx.execute(
                "UPDATE conversation_view_states SET draft='',draft_revision=draft_revision+1,last_read_message_id=?3,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2 AND draft_revision=?5",
                params![self.origin, session_id, message_id, now, expected_rev],
            )?;
            tx.execute(
                "UPDATE conversation_view_states SET last_read_message_id=?3,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2 AND draft_revision!=?5",
                params![self.origin, session_id, message_id, now, expected_rev],
            )?;
        } else {
            tx.execute(
                "UPDATE conversation_view_states SET last_read_message_id=?3,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2",
                params![self.origin, session_id, message_id, now],
            )?;
        }
        tx.commit()?;
        Ok(accepted)
    }

    pub fn create_project(
        &mut self,
        project_id: &str,
        title: &str,
        now: i64,
    ) -> Result<ProjectItem> {
        let title = title.trim();
        if !valid_id(project_id)
            || project_id.starts_with("local-project:")
            || title.is_empty()
            || title.len() > 256
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT title FROM projects WHERE id=?1",
                [project_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old_title) = existing {
            if old_title != title {
                return Err(Error::IdentityConflict);
            }
        } else {
            tx.execute(
                "INSERT INTO projects(id,title,acceptance,status,version,created_at,updated_at) VALUES(?1,?2,'local','active',1,?3,?3)",
                params![project_id, title, now],
            )?;
        }
        tx.commit()?;
        let snapshot = self.catalog_snapshot()?;
        snapshot
            .projects
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or(Error::InvalidTransition)
    }

    pub fn find_active_project_by_title(&self, title: &str) -> Result<Option<ProjectItem>> {
        let needle = title.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Ok(None);
        }
        let snapshot = self.catalog_snapshot()?;
        Ok(snapshot
            .projects
            .into_iter()
            .find(|p| p.title.trim().to_ascii_lowercase() == needle))
    }

    fn ensure_project_tombstones_table(conn: &rusqlite::Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS project_tombstones (
                project_id TEXT PRIMARY KEY,
                kind TEXT NOT NULL CHECK(kind IN ('deleted','merged')),
                target_project_id TEXT,
                tombstoned_at INTEGER NOT NULL
            );",
        )?;
        Ok(())
    }

    pub fn list_archived_projects(&self) -> Result<Vec<ProjectItem>> {
        let db = &self.store.db;
        let has_tombstones: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_tombstones')",
            [],
            |r| r.get(0),
        )?;
        let sql = if has_tombstones {
            "SELECT id, title, status, version, updated_at
             FROM projects
             WHERE status = 'archived'
               AND id != '__bob_test_archive__'
               AND id NOT LIKE 'local-project:%'
               AND id NOT LIKE 'direct-project:%'
               AND id NOT IN (SELECT project_id FROM project_tombstones)
             ORDER BY updated_at DESC, rowid ASC"
        } else {
            "SELECT id, title, status, version, updated_at
             FROM projects
             WHERE status = 'archived'
               AND id != '__bob_test_archive__'
               AND id NOT LIKE 'local-project:%'
               AND id NOT LIKE 'direct-project:%'
             ORDER BY updated_at DESC, rowid ASC"
        };
        let mut stmt = db.prepare(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ProjectItem {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    status: r.get(2)?,
                    version: r.get(3)?,
                    conversation_count: 0,
                    unread_count: 0,
                    updated_at: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn rename_project(
        &mut self,
        project_id: &str,
        new_title: &str,
        expected_version: Option<i64>,
        now: i64,
    ) -> Result<ProjectItem> {
        let title = new_title.trim();
        if !valid_id(project_id)
            || project_id.starts_with("local-project:")
            || project_id.starts_with("direct-project:")
            || project_id == crate::project_links::TEST_ARCHIVE_PROJECT_ID
            || title.is_empty()
            || title.len() > 256
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cur: Option<(String, i64)> = tx
            .query_row(
                "SELECT status, version FROM projects WHERE id=?1",
                [project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (status, cur_ver) = cur.ok_or(Error::InvalidTransition)?;
        if status == "archived" {
            return Err(Error::InvalidTransition);
        }
        if let Some(ev) = expected_version {
            if cur_ver != ev {
                return Err(Error::IdentityConflict);
            }
        }
        tx.execute(
            "UPDATE projects SET title=?2, acceptance='local', version=version+1, updated_at=?3
             WHERE id=?1",
            params![project_id, title, now],
        )?;
        tx.commit()?;
        let snapshot = self.catalog_snapshot()?;
        snapshot
            .projects
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or(Error::InvalidTransition)
    }

    pub fn set_project_archived(
        &mut self,
        project_id: &str,
        archived: bool,
        expected_version: Option<i64>,
        now: i64,
    ) -> Result<()> {
        if !valid_id(project_id)
            || project_id.starts_with("local-project:")
            || project_id.starts_with("direct-project:")
            || project_id == crate::project_links::TEST_ARCHIVE_PROJECT_ID
        {
            return Err(Error::InvalidTransition);
        }
        let next_status = if archived { "archived" } else { "active" };
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::ensure_project_tombstones_table(&tx)?;
        if !archived {
            let tombstoned: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_tombstones WHERE project_id=?1)",
                [project_id],
                |r| r.get(0),
            )?;
            if tombstoned {
                return Err(Error::InvalidTransition);
            }
        }
        let cur_ver: i64 = tx
            .query_row(
                "SELECT version FROM projects WHERE id=?1",
                [project_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::InvalidTransition)?;
        if let Some(ev) = expected_version {
            if cur_ver != ev {
                return Err(Error::IdentityConflict);
            }
        }
        tx.execute(
            "UPDATE projects SET status=?2, acceptance='local', version=version+1, updated_at=?3
             WHERE id=?1",
            params![project_id, next_status, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Safely deletes a project grouping without destroying conversations, messages, or remote
    /// workspace files, and without broadening previously project-scoped notes or captures into
    /// global-unassigned retrieval. Records an irreversible tombstone in `project_tombstones` so
    /// deleted projects cannot be restored or resurrected by formal registry sync.
    pub fn delete_project(
        &mut self,
        project_id: &str,
        expected_version: Option<i64>,
        now: i64,
    ) -> Result<()> {
        if !valid_id(project_id)
            || project_id.starts_with("local-project:")
            || project_id.starts_with("direct-project:")
            || project_id == crate::project_links::TEST_ARCHIVE_PROJECT_ID
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::ensure_project_tombstones_table(&tx)?;
        let cur_ver: i64 = tx
            .query_row(
                "SELECT version FROM projects WHERE id=?1",
                [project_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::InvalidTransition)?;
        if let Some(ev) = expected_version {
            if cur_ver != ev {
                return Err(Error::IdentityConflict);
            }
        }
        // Unlink conversations, remote session links, and schedule items so chats stay visible
        // in Ungrouped. Deliberately keep project-scoped notes & capture_project_links bound to
        // the tombstoned project_id so private project knowledge NEVER leaks to global retrieval.
        tx.execute(
            "UPDATE conversations SET project_id=NULL, version=version+1 WHERE project_id=?1",
            [project_id],
        )?;
        tx.execute(
            "UPDATE project_session_links SET project_id=NULL, version=version+1, updated_at=?2 WHERE project_id=?1",
            params![project_id, now],
        )?;
        tx.execute(
            "UPDATE schedule_items SET project_id=NULL, version=version+1, updated_at=?2 WHERE project_id=?1",
            params![project_id, now],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO project_tombstones(project_id, kind, target_project_id, tombstoned_at)
             VALUES(?1, 'deleted', NULL, ?2)",
            params![project_id, now],
        )?;
        tx.execute(
            "UPDATE projects SET status='archived', acceptance='local', version=version+1, updated_at=?2 WHERE id=?1",
            params![project_id, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Merges `source_project_id` into `target_project_id`, migrating all local conversations,
    /// remote session links, notes, schedules, capture links, and workspace bindings before
    /// irreversibly tombstoning `source_project_id` in `project_tombstones`.
    pub fn merge_projects(
        &mut self,
        source_project_id: &str,
        target_project_id: &str,
        expected_source_version: Option<i64>,
        expected_target_version: Option<i64>,
        now: i64,
    ) -> Result<ProjectItem> {
        if !valid_id(source_project_id)
            || !valid_id(target_project_id)
            || source_project_id == target_project_id
            || source_project_id.starts_with("local-project:")
            || source_project_id.starts_with("direct-project:")
            || source_project_id == crate::project_links::TEST_ARCHIVE_PROJECT_ID
            || target_project_id.starts_with("local-project:")
            || target_project_id.starts_with("direct-project:")
            || target_project_id == crate::project_links::TEST_ARCHIVE_PROJECT_ID
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::ensure_project_tombstones_table(&tx)?;
        let src_ver: i64 = tx
            .query_row(
                "SELECT version FROM projects WHERE id=?1 AND status != 'archived'",
                [source_project_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::InvalidTransition)?;
        let tgt_ver: i64 = tx
            .query_row(
                "SELECT version FROM projects WHERE id=?1 AND status != 'archived'",
                [target_project_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::InvalidTransition)?;
        if let Some(ev) = expected_source_version {
            if src_ver != ev {
                return Err(Error::IdentityConflict);
            }
        }
        if let Some(ev) = expected_target_version {
            if tgt_ver != ev {
                return Err(Error::IdentityConflict);
            }
        }
        tx.execute(
            "UPDATE conversations SET project_id=?2, version=version+1 WHERE project_id=?1",
            params![source_project_id, target_project_id],
        )?;
        tx.execute(
            "UPDATE project_session_links SET project_id=?2, version=version+1, updated_at=?3 WHERE project_id=?1",
            params![source_project_id, target_project_id, now],
        )?;
        tx.execute(
            "UPDATE notes SET project_id=?2, version=version+1, updated_at=?3 WHERE project_id=?1",
            params![source_project_id, target_project_id, now],
        )?;
        tx.execute(
            "UPDATE schedule_items SET project_id=?2, version=version+1, updated_at=?3 WHERE project_id=?1",
            params![source_project_id, target_project_id, now],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO project_workspaces(project_id, workspace_id)
             SELECT ?2, workspace_id FROM project_workspaces WHERE project_id=?1",
            params![source_project_id, target_project_id],
        )?;
        let has_capture_links: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='capture_project_links')",
            [],
            |r| r.get(0),
        )?;
        if has_capture_links {
            tx.execute(
                "UPDATE capture_project_links SET project_id=?2 WHERE project_id=?1",
                params![source_project_id, target_project_id],
            )?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO project_tombstones(project_id, kind, target_project_id, tombstoned_at)
             VALUES(?1, 'merged', ?2, ?3)",
            params![source_project_id, target_project_id, now],
        )?;
        tx.execute(
            "UPDATE projects SET acceptance='local', version=version+1, updated_at=?2 WHERE id=?1",
            params![target_project_id, now],
        )?;
        tx.execute(
            "UPDATE projects SET status='archived', acceptance='local', version=version+1, updated_at=?2 WHERE id=?1",
            params![source_project_id, now],
        )?;
        tx.commit()?;
        let snapshot = self.catalog_snapshot()?;
        snapshot
            .projects
            .into_iter()
            .find(|p| p.id == target_project_id)
            .ok_or(Error::InvalidTransition)
    }

    /// Ensures a remote `(connection, harness, session)` is linked to `project_id` when not yet
    /// linked to another project. Returns `Ok(true)` only when the session is confirmed bound to
    /// `project_id`, and `Ok(false)` when it is already bound to a different project.
    pub fn link_remote_session_to_project_if_unlinked(
        &mut self,
        connection: &str,
        harness: &str,
        session: &str,
        project_id: &str,
        now: i64,
    ) -> Result<bool> {
        let existing: Option<(i64, Option<String>)> = self
            .store
            .db
            .query_row(
                "SELECT version, project_id FROM project_session_links WHERE connection_id=?1 AND harness=?2 AND native_session_id=?3",
                params![connection, harness, session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((_, Some(existing_pid))) => Ok(existing_pid == project_id),
            Some((ver, None)) => {
                let _ = self.set_project_session_link(
                    connection,
                    harness,
                    session,
                    Some(project_id),
                    ver,
                    now,
                )?;
                Ok(true)
            }
            None => {
                let _ = self.set_project_session_link(
                    connection,
                    harness,
                    session,
                    Some(project_id),
                    0,
                    now,
                )?;
                Ok(true)
            }
        }
    }

    /// Idempotently upsert a formal project entry or tombstone (`status = "archived"`).
    /// Bumps `version` only when `title` or `status` changes so sync order stays stable.
    pub fn upsert_formal_project(
        &mut self,
        project_id: &str,
        title: &str,
        status: &str,
        seed_updated_at: i64,
        now: i64,
    ) -> Result<()> {
        let title = title.trim();
        if !valid_id(project_id)
            || project_id.starts_with("local-project:")
            || project_id.starts_with("direct-project:")
            || title.is_empty()
            || title.len() > 256
            || !matches!(status, "active" | "completed" | "archived")
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::ensure_project_tombstones_table(&tx)?;
        let tombstoned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_tombstones WHERE project_id=?1)",
            [project_id],
            |r| r.get(0),
        )?;
        if tombstoned {
            tx.commit()?;
            return Ok(());
        }
        let existing: Option<(String, String, i64)> = tx
            .query_row(
                "SELECT title, status, version FROM projects WHERE id=?1",
                [project_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        match existing {
            Some((old_title, old_status, cur_ver)) => {
                // Never overwrite user-renamed or user-archived formal projects (`version > 1`)
                // unless explicitly archiving via registry exclusion.
                let user_customized = cur_ver > 1;
                if !user_customized && (old_title != title || old_status != status) {
                    tx.execute(
                        "UPDATE projects SET title=?2, acceptance='local', status=?3, version=?4, updated_at=?5 WHERE id=?1",
                        params![project_id, title, status, cur_ver.max(1) + 1, now],
                    )?;
                } else if status == "archived" && old_status != "archived" {
                    tx.execute(
                        "UPDATE projects SET status='archived', acceptance='local', version=?2, updated_at=?3 WHERE id=?1",
                        params![project_id, cur_ver.max(1) + 1, now],
                    )?;
                }
            }
            None if status != "archived" => {
                tx.execute(
                    "INSERT INTO projects(id,title,acceptance,status,version,created_at,updated_at)
                     VALUES(?1,?2,'local',?3,1,?4,?5)",
                    params![project_id, title, status, now, seed_updated_at],
                )?;
            }
            None => {}
        }
        tx.commit()?;
        Ok(())
    }

    /// One persistent assistant entry per independent instance. It is not a
    /// replica of a remote Harness conversation and does not change ownership.
    pub fn assistant_conversation(&mut self, now: i64) -> Result<String> {
        let id = format!("assistant:{}", self.origin);
        self.import_conversation(&id, None, "", now)?;
        Ok(id)
    }

    pub fn create_conversation(
        &mut self,
        conversation_id: &str,
        project_id: Option<&str>,
        title: &str,
        now: i64,
    ) -> Result<ConversationItem> {
        self.create_conversation_impl(conversation_id, project_id, title, now, true)
    }

    /// Background imports must never change the user's active conversation.
    pub fn import_conversation(
        &mut self, conversation_id: &str, project_id: Option<&str>, title: &str, now: i64,
    ) -> Result<ConversationItem> {
        self.create_conversation_impl(conversation_id, project_id, title, now, false)
    }

    fn create_conversation_impl(
        &mut self, conversation_id: &str, project_id: Option<&str>, title: &str, now: i64,
        select: bool,
    ) -> Result<ConversationItem> {
        let title = title.trim();
        let project_id = project_id.map(str::trim).filter(|s| !s.is_empty());
        if !valid_id(conversation_id) || title.len() > 256 {
            return Err(Error::InvalidTransition);
        }
        if let Some(pid) = project_id {
            if !valid_id(pid) || pid.starts_with("local-project:") {
                return Err(Error::InvalidTransition);
            }
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(pid) = project_id {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND id NOT LIKE 'local-project:%' AND status!='archived')",
                [pid],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(Error::InvalidTransition);
            }
        }
        let existing: Option<(Option<String>, String, Option<i64>)> = tx
            .query_row(
                "SELECT project_id, title, archived_at FROM conversations WHERE id=?1",
                [conversation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((old_pid, old_title, archived_at)) = existing {
            if archived_at.is_some() {
                return Err(Error::InvalidTransition);
            }
            if old_pid.as_deref() != project_id || (!title.is_empty() && old_title != title) {
                return Err(Error::IdentityConflict);
            }
        } else {
            tx.execute(
                "INSERT INTO conversations(id,project_id,title,acceptance,version,created_at) VALUES(?1,?2,?3,'local',1,?4)",
                params![conversation_id, project_id, title, now],
            )?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO conversation_view_states(origin_device_id,conversation_id,draft,draft_revision,scroll_anchor_message_id,scroll_offset,last_read_message_id,updated_at) VALUES(?1,?2,'',0,NULL,0,NULL,?3)",
            params![self.origin, conversation_id, now],
        )?;
        if select {
        tx.execute(
            "UPDATE device_ui_preferences SET selected_conversation_id=?2,updated_at=?3 WHERE origin_device_id=?1",
            params![self.origin, conversation_id, now],
        )?;
        }
        if let Some(pid) = project_id {
            tx.execute(
                "UPDATE projects SET updated_at=?2,version=version+1 WHERE id=?1",
                params![pid, now],
            )?;
        }
        tx.commit()?;
        let snapshot = self.catalog_snapshot()?;
        snapshot
            .conversations
            .into_iter()
            .find(|c| c.id == conversation_id)
            .ok_or(Error::InvalidTransition)
    }

    /// Rename a local conversation without altering its ID, project link, or message history.
    pub fn rename_conversation(
        &mut self,
        conversation_id: &str,
        title: &str,
        _now: i64,
    ) -> Result<CatalogSnapshot> {
        let cid = conversation_id.trim();
        let clean_title = title.trim();
        if !valid_id(cid)
            || cid.starts_with("assistant:")
            || clean_title.is_empty()
            || clean_title.len() > 256
            || clean_title.contains('\0')
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?1 AND archived_at IS NULL)",
            [cid],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(Error::InvalidTransition);
        }
        tx.execute(
            "UPDATE conversations SET title=?2, version=version+1 WHERE id=?1 AND archived_at IS NULL",
            params![cid, clean_title],
        )?;
        tx.commit()?;
        self.catalog_snapshot()
    }

    pub fn move_conversation_to_project(
        &mut self,
        conversation_id: &str,
        project_id: Option<&str>,
        now: i64,
    ) -> Result<CatalogSnapshot> {
        let cid = conversation_id.trim();
        if !valid_id(cid) || cid.starts_with("assistant:") {
            return Err(Error::InvalidTransition);
        }
        let target_pid = match project_id {
            None => None,
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty()
                    || !valid_id(trimmed)
                    || trimmed.starts_with("local-project:")
                    || trimmed.starts_with("direct-project:")
                {
                    return Err(Error::InvalidTransition);
                }
                Some(trimmed)
            }
        };
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let conv_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?1 AND archived_at IS NULL)",
            [cid],
            |r| r.get(0),
        )?;
        if !conv_exists {
            return Err(Error::InvalidTransition);
        }
        if let Some(pid) = target_pid {
            let proj_exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND status != 'archived')",
                [pid],
                |r| r.get(0),
            )?;
            if !proj_exists {
                return Err(Error::InvalidTransition);
            }
        }
        tx.execute(
            "UPDATE conversations SET project_id=?2, version=version+1 WHERE id=?1 AND archived_at IS NULL",
            params![cid, target_pid],
        )?;
        if let Some(pid) = target_pid {
            tx.execute(
                "UPDATE projects SET updated_at=?2 WHERE id=?1",
                params![pid, now],
            )?;
        }
        tx.commit()?;
        self.catalog_snapshot()
    }

    pub fn promote_conversation_to_project(
        &mut self,
        conversation_id: &str,
        project_id: &str,
        project_title: &str,
        now: i64,
    ) -> Result<CatalogSnapshot> {
        let cid = conversation_id.trim();
        let pid = project_id.trim();
        let ptitle = project_title.trim();
        if !valid_id(cid)
            || !valid_id(pid)
            || pid.starts_with("local-project:")
            || ptitle.is_empty()
            || ptitle.len() > 256
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing_conv: Option<(Option<String>, String)> = tx
            .query_row(
                "SELECT project_id, title FROM conversations WHERE id=?1 AND archived_at IS NULL",
                [cid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((current_pid, current_title)) = existing_conv else {
            return Err(Error::InvalidTransition);
        };
        if let Some(ref cur) = current_pid {
            if cur != pid {
                return Err(Error::IdentityConflict);
            }
        }
        tx.execute(
            "INSERT INTO projects(id,title,acceptance,status,version,created_at,updated_at)
             VALUES(?1,?2,'local','active',1,?3,?3)
             ON CONFLICT(id) DO UPDATE SET updated_at=?3",
            params![pid, ptitle, now],
        )?;
        let effective_title = if current_title.trim().is_empty() {
            ptitle.to_owned()
        } else {
            current_title
        };
        if current_pid.as_deref() != Some(pid) {
            tx.execute(
                "UPDATE conversations SET project_id=?2, title=?3, version=version+1 WHERE id=?1",
                params![cid, pid, effective_title],
            )?;
        }
        tx.execute(
            "UPDATE notes SET project_id=?2, version=version+1, updated_at=?3 WHERE conversation_id=?1 AND project_id IS NULL",
            params![cid, pid, now],
        )?;
        let source_msg_id: Option<String> = tx
            .query_row(
                "SELECT id FROM messages WHERE conversation_id=?1 ORDER BY created_at ASC, rowid ASC LIMIT 1",
                [cid],
                |r| r.get(0),
            )
            .optional()?;
        let task_id = format!("task-conv-{}", &digest(cid.as_bytes())[..24]);
        let constraints = json!({
            "conversation_id": cid,
            "promoted_from_standalone": true
        })
        .to_string();
        tx.execute(
            "INSERT INTO tasks(id,project_id,goal_id,milestone_id,source_message_id,title,status,constraints_json,version,created_at,updated_at)
             VALUES(?1,?2,NULL,NULL,?3,?4,'running',?5,1,?6,?6)
             ON CONFLICT(id) DO UPDATE SET project_id=?2, updated_at=?6",
            params![task_id, pid, source_msg_id, effective_title, constraints, now],
        )?;
        tx.execute(
            "UPDATE decisions SET project_id=?2, task_id=COALESCE(task_id,?3), version=version+1
             WHERE source_message_id IN (SELECT id FROM messages WHERE conversation_id=?1)",
            params![cid, pid, task_id],
        )?;
        tx.execute(
            "UPDATE device_ui_preferences SET selected_conversation_id=?2, updated_at=?3 WHERE origin_device_id=?1",
            params![self.origin, cid, now],
        )?;
        tx.commit()?;
        self.catalog_snapshot()
    }

    /// Used by Chief of Staff `organize_projects` to assign or re-assign a local
    /// conversation to a platform project without overwriting its conversation
    /// title or stealing UI focus from the active assistant conversation.
    pub fn assign_conversation_to_project(
        &mut self,
        conversation_id: &str,
        project_id: &str,
        project_title: &str,
        now: i64,
    ) -> Result<()> {
        let cid = conversation_id.trim();
        let pid = project_id.trim();
        let ptitle = project_title.trim();
        if !valid_id(cid)
            || !valid_id(pid)
            || pid.starts_with("local-project:")
            || ptitle.is_empty()
            || ptitle.len() > 256
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO projects(id,title,acceptance,status,version,created_at,updated_at)
             VALUES(?1,?2,'local','active',1,?3,?3)
             ON CONFLICT(id) DO UPDATE SET updated_at=?3",
            params![pid, ptitle, now],
        )?;
        tx.execute(
            "UPDATE conversations SET project_id=?2, version=version+1 WHERE id=?1 AND archived_at IS NULL",
            params![cid, pid],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remove an ordinary local conversation from active views while preserving its history.
    pub fn delete_local_conversation(&mut self, id: &str, now: i64) -> Result<()> {
        if !valid_id(id) || id == self.session || id.starts_with("assistant:") {
            return Err(Error::InvalidTransition);
        }
        let default_target = self.paired_home()?.map(|(home, _, _)| home)
            .unwrap_or_else(|| self.origin.clone());
        let tx = self.store.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (acceptance, archived_at, target): (String, Option<i64>, String) = tx.query_row(
            "SELECT acceptance, archived_at, COALESCE(
                (SELECT target_device_id FROM intent_outbox WHERE session_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1), ?2)
             FROM conversations WHERE id=?1",
            params![id, default_target],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?.ok_or(Error::InvalidTransition)?;
        if acceptance != "local" || target != self.origin {
            return Err(Error::InvalidTransition);
        }
        if archived_at.is_some() {
            return Ok(());
        }
        if has_running_execution(&tx, id)? {
            return Err(Error::InvalidTransition);
        }
        let assistant = format!("assistant:{}", self.origin);
        tx.execute(
            "UPDATE conversations SET archived_at=?2, version=version+1 WHERE id=?1",
            params![id, now],
        )?;
        tx.execute(
            "UPDATE device_ui_preferences
             SET selected_conversation_id=COALESCE(
                 (SELECT id FROM conversations WHERE id=?2 AND archived_at IS NULL), ?3), updated_at=?4
             WHERE origin_device_id=?5 AND selected_conversation_id=?1",
            params![id, assistant, self.session, now, self.origin],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn select_conversation(
        &mut self,
        conversation_id: &str,
        now: i64,
    ) -> Result<ConversationItem> {
        self.ensure_active_conversation(conversation_id)?;
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let latest_msg: Option<String> = tx
            .query_row(
                "SELECT id FROM messages WHERE conversation_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [conversation_id],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT OR IGNORE INTO conversation_view_states(origin_device_id,conversation_id,draft,draft_revision,scroll_anchor_message_id,scroll_offset,last_read_message_id,updated_at) VALUES(?1,?2,'',0,NULL,0,?3,?4)",
            params![self.origin, conversation_id, latest_msg, now],
        )?;
        if let Some(msg_id) = latest_msg {
            tx.execute(
                "UPDATE conversation_view_states SET last_read_message_id=?3,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2",
                params![self.origin, conversation_id, msg_id, now],
            )?;
        }
        tx.execute(
            "UPDATE device_ui_preferences SET selected_conversation_id=?2,updated_at=?3 WHERE origin_device_id=?1",
            params![self.origin, conversation_id, now],
        )?;
        tx.commit()?;
        let snapshot = self.catalog_snapshot()?;
        snapshot
            .conversations
            .into_iter()
            .find(|c| c.id == conversation_id)
            .ok_or(Error::InvalidTransition)
    }

    pub fn save_conversation_view_state(
        &mut self,
        conversation_id: &str,
        draft: Option<&str>,
        scroll_anchor_message_id: Option<Option<&str>>,
        scroll_offset: Option<i64>,
        mark_read: bool,
        now: i64,
    ) -> Result<ConversationViewState> {
        self.ensure_active_conversation(conversation_id)?;
        if let Some(d) = draft {
            if d.len() > 256 * 1024 {
                return Err(Error::InvalidTransition);
            }
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO conversation_view_states(origin_device_id,conversation_id,draft,draft_revision,scroll_anchor_message_id,scroll_offset,last_read_message_id,updated_at) VALUES(?1,?2,'',0,NULL,0,NULL,?3)",
            params![self.origin, conversation_id, now],
        )?;
        if let Some(new_draft) = draft {
            let current_draft: String = tx.query_row(
                "SELECT draft FROM conversation_view_states WHERE origin_device_id=?1 AND conversation_id=?2",
                params![self.origin, conversation_id],
                |r| r.get(0),
            )?;
            if current_draft != new_draft {
                tx.execute(
                    "UPDATE conversation_view_states SET draft=?3,draft_revision=draft_revision+1,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2",
                    params![self.origin, conversation_id, new_draft, now],
                )?;
            }
        }
        if let Some(anchor) = scroll_anchor_message_id {
            let anchor = anchor.map(str::trim).filter(|s| !s.is_empty());
            tx.execute(
                "UPDATE conversation_view_states SET scroll_anchor_message_id=?3,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2",
                params![self.origin, conversation_id, anchor, now],
            )?;
        }
        if let Some(offset) = scroll_offset {
            tx.execute(
                "UPDATE conversation_view_states SET scroll_offset=?3,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2",
                params![self.origin, conversation_id, offset.max(0), now],
            )?;
        }
        if mark_read {
            let latest_msg: Option<String> = tx
                .query_row(
                    "SELECT id FROM messages WHERE conversation_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    [conversation_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(msg_id) = latest_msg {
                tx.execute(
                    "UPDATE conversation_view_states SET last_read_message_id=?3,updated_at=?4 WHERE origin_device_id=?1 AND conversation_id=?2",
                    params![self.origin, conversation_id, msg_id, now],
                )?;
            }
        }
        let state = query_view_state(&tx, &self.origin, conversation_id)?;
        tx.commit()?;
        Ok(state)
    }

    pub fn conversation_view_state(&self, conversation_id: &str) -> Result<ConversationViewState> {
        self.ensure_active_conversation(conversation_id)?;
        query_view_state(&self.store.db, &self.origin, conversation_id)
    }

    pub fn save_ui_preferences(
        &mut self,
        sidebar_group_mode: Option<&str>,
        locale: Option<&str>,
        theme: Option<&str>,
        now: i64,
    ) -> Result<DeviceUiPreferences> {
        if let Some(mode) = sidebar_group_mode {
            if !matches!(mode, "project" | "device") {
                return Err(Error::InvalidTransition);
            }
        }
        if let Some(loc) = locale {
            if !matches!(loc, "zh-CN" | "en-US") {
                return Err(Error::InvalidTransition);
            }
        }
        if let Some(th) = theme {
            if !matches!(th, "system" | "light" | "dark") {
                return Err(Error::InvalidTransition);
            }
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(mode) = sidebar_group_mode {
            tx.execute(
                "UPDATE device_ui_preferences SET sidebar_group_mode=?2,updated_at=?3 WHERE origin_device_id=?1",
                params![self.origin, mode, now],
            )?;
        }
        if let Some(loc) = locale {
            tx.execute(
                "UPDATE device_ui_preferences SET locale=?2,updated_at=?3 WHERE origin_device_id=?1",
                params![self.origin, loc, now],
            )?;
        }
        if let Some(th) = theme {
            tx.execute(
                "UPDATE device_ui_preferences SET theme=?2,updated_at=?3 WHERE origin_device_id=?1",
                params![self.origin, th, now],
            )?;
        }
        let prefs = query_preferences(&tx, &self.origin, &self.session)?;
        tx.commit()?;
        Ok(prefs)
    }

    pub fn ui_preferences(&self) -> Result<DeviceUiPreferences> {
        query_preferences(&self.store.db, &self.origin, &self.session)
    }

    pub fn set_device_availability(
        &mut self,
        device_id: &str,
        availability_state: &str,
        reason: &str,
        now: i64,
    ) -> Result<()> {
        if !valid_id(device_id)
            || !matches!(availability_state, "online" | "sleeping" | "offline")
            || reason.len() > 512
        {
            return Err(Error::InvalidTransition);
        }
        let tx = self
            .store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO devices(id,label,trust_state,created_at) VALUES(?1,?1,'unpaired',?2)",
            params![device_id, now],
        )?;
        let ws_id = format!("device-workspace:{device_id}");
        tx.execute(
            "INSERT OR IGNORE INTO workspaces(id,device_id,directory_ref,policy_ref,version) VALUES(?1,?2,'device-default','default',1)",
            params![ws_id, device_id],
        )?;
        tx.execute(
            "INSERT INTO workspace_states(workspace_id,availability_state,availability_reason,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(workspace_id) DO UPDATE SET availability_state=excluded.availability_state,availability_reason=excluded.availability_reason,updated_at=excluded.updated_at",
            params![ws_id, availability_state, reason.trim(), now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn catalog_snapshot(&self) -> Result<CatalogSnapshot> {
        let db = &self.store.db;
        let preferences = query_preferences(db, &self.origin, &self.session)?;
        let selected_conversation_id = preferences.selected_conversation_id.clone();
        let paired_home = self.paired_home()?;
        let default_target_device_id = paired_home
            .as_ref()
            .map(|(h, _, _)| h.clone())
            .unwrap_or_else(|| self.origin.clone());

        let mut conv_stmt = db.prepare(
            "SELECT c.id, c.project_id, p.title, c.title, c.acceptance, c.created_at
             FROM conversations c
             LEFT JOIN projects p ON p.id = c.project_id AND p.id NOT LIKE 'local-project:%' AND p.id NOT LIKE 'direct-project:%'
             WHERE c.archived_at IS NULL
             ORDER BY c.created_at ASC, c.rowid ASC",
        )?;
        let raw_convs: Vec<(String, Option<String>, Option<String>, String, String, i64)> =
            conv_stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, Option<String>>(1)?
                            .filter(|pid| !pid.starts_with("local-project:") && !pid.starts_with("direct-project:")),
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut conversations = Vec::with_capacity(raw_convs.len());
        for (cid, project_id, project_title, raw_title, acceptance, created_at) in raw_convs {
            let view_state = query_view_state(db, &self.origin, &cid).unwrap_or(
                ConversationViewState {
                    conversation_id: cid.clone(),
                    draft: String::new(),
                    draft_revision: 0,
                    scroll_anchor_message_id: None,
                    scroll_offset: 0,
                    last_read_message_id: None,
                    updated_at: created_at,
                },
            );
            let message_count: i64 = db.query_row(
                "SELECT count(*) FROM messages WHERE conversation_id=?1",
                [&cid],
                |r| r.get(0),
            )?;
            let last_msg: Option<(String, String, i64, i64)> = db
                .query_row(
                    "SELECT id, content_json, created_at, rowid FROM messages WHERE conversation_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    [&cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let first_user_preview: Option<String> = db
                .query_row(
                    "SELECT json_extract(content_json,'$.text') FROM messages WHERE conversation_id=?1 AND role='user' ORDER BY created_at ASC, rowid ASC LIMIT 1",
                    [&cid],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();

            let last_read_rowid: i64 = match &view_state.last_read_message_id {
                Some(mid) => db
                    .query_row(
                        "SELECT rowid FROM messages WHERE id=?1 AND conversation_id=?2",
                        params![mid, cid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(0),
                None => 0,
            };
            let unread_count: i64 = if cid == selected_conversation_id {
                0
            } else {
                db.query_row(
                    "SELECT count(*) FROM messages WHERE conversation_id=?1 AND role='assistant' AND rowid>?2",
                    params![cid, last_read_rowid],
                    |r| r.get(0),
                )?
            };

            let has_running_execution = has_running_execution(db, &cid)?;

            let target_device_id: String = db
                .query_row(
                    "SELECT target_device_id FROM intent_outbox WHERE session_id=?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    [&cid],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_else(|| default_target_device_id.clone());

            let (target_device_label, availability_state, custom_reason) =
                device_status_info(db, &self.origin, &target_device_id, paired_home.is_some())?;
            let target_device_online = availability_state == "online";
            let status_reason = if !custom_reason.is_empty() {
                custom_reason
            } else if target_device_online {
                "当前执行设备在线，可直接发送并继续会话。".to_owned()
            } else {
                "原执行设备当前离线，历史消息与草稿可正常查看；新消息将保存在本地待唤醒发送，或切换至其他已同步副本工作区继续。".to_owned()
            };

            let last_message_preview = match &last_msg {
                Some((_, json_str, _, _)) => serde_json::from_str::<serde_json::Value>(json_str)
                    .ok()
                    .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_owned))
                    .unwrap_or_default()
                    .chars()
                    .take(60)
                    .collect(),
                None => String::new(),
            };
            let updated_at = last_msg
                .as_ref()
                .map(|(_, _, ts, _)| *ts)
                .unwrap_or(created_at);

            let display_title = if !raw_title.trim().is_empty() {
                raw_title
            } else if let Some(preview) = first_user_preview.filter(|s| !s.trim().is_empty()) {
                preview.trim().chars().take(28).collect()
            } else if cid == self.session {
                "默认会话".to_owned()
            } else {
                "新会话".to_owned()
            };

            let can_delete = acceptance == "local" && target_device_id == self.origin
                && cid != self.session && !cid.starts_with("assistant:");
            conversations.push(ConversationItem {
                id: cid,
                project_id,
                project_title,
                title: display_title,
                acceptance,
                can_delete,
                target_device_id,
                target_device_label,
                target_device_online,
                status_reason,
                message_count,
                unread_count,
                has_running_execution,
                last_message_preview,
                updated_at,
                view_state,
            });
        }

        let mut proj_stmt = db.prepare(
            "SELECT id, title, status, version, updated_at
             FROM projects
             WHERE id NOT LIKE 'local-project:%' AND id NOT LIKE 'direct-project:%' AND status != 'archived'
             ORDER BY updated_at DESC, rowid ASC",
        )?;
        let raw_projects: Vec<(String, String, String, i64, i64)> = proj_stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut projects = Vec::with_capacity(raw_projects.len());
        for (pid, title, status, version, proj_updated_at) in raw_projects {
            let proj_convs: Vec<&ConversationItem> = conversations
                .iter()
                .filter(|c| c.project_id.as_deref() == Some(pid.as_str()))
                .collect();
            let conversation_count = proj_convs.len() as i64;
            let unread_count: i64 = proj_convs.iter().map(|c| c.unread_count).sum();
            let updated_at = proj_convs
                .iter()
                .map(|c| c.updated_at)
                .max()
                .unwrap_or(proj_updated_at);
            projects.push(ProjectItem {
                id: pid,
                title,
                status,
                version,
                conversation_count,
                unread_count,
                updated_at,
            });
        }

        let standalone_conversations: Vec<ConversationItem> = conversations
            .iter()
            .filter(|c| c.project_id.is_none())
            .cloned()
            .collect();

        let mut device_ids: Vec<String> = vec![self.origin.clone()];
        if let Some((home_id, _, _)) = &paired_home {
            if !device_ids.contains(home_id) {
                device_ids.insert(0, home_id.clone());
            }
        }
        for conv in &conversations {
            if !device_ids.contains(&conv.target_device_id) {
                device_ids.push(conv.target_device_id.clone());
            }
        }
        let mut extra_dev_stmt = db.prepare(
            "SELECT DISTINCT device_id FROM workspaces WHERE device_id IS NOT NULL ORDER BY device_id",
        )?;
        let extra_devs: Vec<String> = extra_dev_stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for dev_id in extra_devs {
            if !device_ids.contains(&dev_id) {
                device_ids.push(dev_id);
            }
        }

        let mut device_groups = Vec::new();
        for dev_id in device_ids {
            let (label, availability_state, custom_reason) =
                device_status_info(db, &self.origin, &dev_id, paired_home.is_some())?;
            let role = if Some(dev_id.as_str())
                == paired_home.as_ref().map(|(h, _, _)| h.as_str())
            {
                "paired_home".to_owned()
            } else if dev_id == self.origin {
                "local".to_owned()
            } else {
                "replica".to_owned()
            };
            let immediate_execution_available = availability_state == "online";
            let status_reason = if !custom_reason.is_empty() {
                custom_reason
            } else if immediate_execution_available {
                "当前执行设备在线，可直接在此设备上继续会话或启动只读执行。".to_owned()
            } else {
                "该设备当前离线，立即执行已置灰；历史与草稿仍可查看，新消息将本地保存待唤醒，或切换至其他已同步副本工作区继续。".to_owned()
            };
            let dev_convs: Vec<ConversationItem> = conversations
                .iter()
                .filter(|c| c.target_device_id == dev_id)
                .cloned()
                .collect();
            device_groups.push(DeviceDirectoryGroup {
                device_id: dev_id,
                label,
                role,
                availability_state,
                immediate_execution_available,
                status_reason,
                conversations: dev_convs,
            });
        }

        Ok(CatalogSnapshot {
            selected_conversation_id,
            default_session_id: self.session.clone(),
            preferences,
            projects,
            conversations,
            standalone_conversations,
            device_groups,
        })
    }
}

fn query_view_state(
    db: &rusqlite::Connection,
    origin: &str,
    conversation_id: &str,
) -> Result<ConversationViewState> {
    let row: Option<ConversationViewState> = db
        .query_row(
            "SELECT conversation_id, draft, draft_revision, scroll_anchor_message_id, scroll_offset, last_read_message_id, updated_at
             FROM conversation_view_states
             WHERE origin_device_id=?1 AND conversation_id=?2",
            params![origin, conversation_id],
            |r| {
                Ok(ConversationViewState {
                    conversation_id: r.get(0)?,
                    draft: r.get(1)?,
                    draft_revision: r.get(2)?,
                    scroll_anchor_message_id: r.get(3)?,
                    scroll_offset: r.get(4)?,
                    last_read_message_id: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_else(|| ConversationViewState {
        conversation_id: conversation_id.to_owned(),
        draft: String::new(),
        draft_revision: 0,
        scroll_anchor_message_id: None,
        scroll_offset: 0,
        last_read_message_id: None,
        updated_at: 0,
    }))
}

fn query_preferences(
    db: &rusqlite::Connection,
    origin: &str,
    default_session: &str,
) -> Result<DeviceUiPreferences> {
    let row: Option<DeviceUiPreferences> = db
        .query_row(
            "SELECT COALESCE(selected_conversation_id, ?2), sidebar_group_mode, locale, theme, updated_at
             FROM device_ui_preferences
             WHERE origin_device_id=?1",
            params![origin, default_session],
            |r| {
                Ok(DeviceUiPreferences {
                    selected_conversation_id: r.get(0)?,
                    sidebar_group_mode: r.get(1)?,
                    locale: r.get(2)?,
                    theme: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_else(|| DeviceUiPreferences {
        selected_conversation_id: default_session.to_owned(),
        sidebar_group_mode: "project".to_owned(),
        locale: "zh-CN".to_owned(),
        theme: "system".to_owned(),
        updated_at: 0,
    }))
}

fn device_status_info(
    db: &rusqlite::Connection,
    origin: &str,
    device_id: &str,
    has_paired_home: bool,
) -> Result<(String, String, String)> {
    let raw_label: Option<String> = db
        .query_row(
            "SELECT label FROM devices WHERE id=?1",
            [device_id],
            |r| r.get(0),
        )
        .optional()?;
    let label = match raw_label.as_deref() {
        Some("local") | None if device_id == origin => {
            if has_paired_home {
                "本机 (副本)".to_owned()
            } else {
                "本机 (Local)".to_owned()
            }
        }
        Some("Home") => "已配对电脑 (Home)".to_owned(),
        Some(l) if !l.trim().is_empty() && l != device_id => l.to_owned(),
        _ => {
            let short: String = device_id.chars().take(8).collect();
            format!("设备 {short}")
        }
    };
    let ws_state: Option<(String, String)> = db
        .query_row(
            "SELECT ws.availability_state, ws.availability_reason
             FROM workspace_states ws
             JOIN workspaces w ON w.id = ws.workspace_id
             WHERE w.device_id = ?1
             ORDER BY ws.updated_at DESC
             LIMIT 1",
            [device_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (availability_state, reason) = ws_state.unwrap_or_else(|| ("online".to_owned(), String::new()));
    Ok((label, availability_state, reason))
}
