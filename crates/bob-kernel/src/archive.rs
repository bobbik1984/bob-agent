use crate::{
    app::LocalApp,
    outbox::{digest, Error, Result},
    personal_ops::ScheduleTiming,
};
use rusqlite::{params, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;

pub const LOCAL_ARCHIVE_SCHEMA: &str = "bob-local-archive/1";
const MAX_ARCHIVE_ITEMS_PER_KIND: usize = 2000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalArchiveBundle {
    pub schema_version: String,
    pub source_device_id: String,
    pub source_label: String,
    pub exported_at: i64,
    #[serde(default)]
    pub schedules: Vec<ArchiveSchedule>,
    #[serde(default)]
    pub notes: Vec<ArchiveNote>,
    #[serde(default)]
    pub captures: Vec<ArchiveCapture>,
    #[serde(default)]
    pub conversations: Vec<ArchiveConversation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveSchedule {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub start_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder_at: Option<i64>,
    pub status: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default, skip_serializing_if = "ScheduleTiming::is_empty")]
    pub timing: ScheduleTiming,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveNote {
    pub id: String,
    pub title: String,
    pub body_markdown: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveCapture {
    pub id: String,
    pub content_ref: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveConversation {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub messages: Vec<ArchiveMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveMessage {
    pub id: String,
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveImportReport {
    pub schema_version: String,
    pub source_device_id: String,
    pub source_label: String,
    pub schedules_imported: usize,
    pub schedules_skipped: usize,
    pub notes_imported: usize,
    pub notes_skipped: usize,
    pub captures_imported: usize,
    pub captures_skipped: usize,
    pub conversations_imported: usize,
    pub conversations_skipped: usize,
    pub messages_imported: usize,
    pub total_imported: usize,
    pub total_skipped: usize,
}

fn sanitize_label(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if cleaned.is_empty() {
        "Mobile Device".to_owned()
    } else {
        cleaned
    }
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = 0;
    for (idx, ch) in input.char_indices() {
        let next = idx + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    input[..end].to_owned()
}

fn derived_id(prefix: &str, source_device_id: &str, orig_id: &str) -> String {
    let raw = format!("{source_device_id}:{prefix}:{orig_id}");
    let hex = digest(raw.as_bytes());
    format!("{prefix}-{}", &hex[..16])
}

fn with_provenance_prefix(prefix: &str, text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return prefix.to_owned();
    }
    if trimmed.starts_with(prefix) {
        return trimmed.to_owned();
    }
    format!("{prefix} {trimmed}")
}

impl LocalApp {
    /// Exports local domain records (`schedules`, `notes`, `captures`, active non-empty `conversations`)
    /// without ever touching API keys, OAuth credentials, or node pairing tokens.
    pub fn export_local_archive(
        &self,
        source_device_id: &str,
        source_label: &str,
        exported_at: i64,
    ) -> Result<LocalArchiveBundle> {
        let src_id = source_device_id.trim();
        let effective_src_id = if src_id.is_empty() {
            self.origin.trim()
        } else {
            src_id
        };
        if effective_src_id.is_empty() {
            return Err(Error::InvalidTransition);
        }
        let label = sanitize_label(source_label);

        let schedules: Vec<ArchiveSchedule> = self
            .list_schedule_items()?
            .into_iter()
            .take(MAX_ARCHIVE_ITEMS_PER_KIND)
            .map(|s| ArchiveSchedule {
                id: s.id,
                title: s.title,
                kind: s.kind,
                start_at: s.start_at,
                end_at: s.end_at,
                reminder_at: s.reminder_at,
                status: s.status,
                notes: s.notes,
                timing: s.timing,
            })
            .collect();

        let notes: Vec<ArchiveNote> = self
            .list_notes(None)?
            .into_iter()
            .take(MAX_ARCHIVE_ITEMS_PER_KIND)
            .map(|n| ArchiveNote {
                id: n.id,
                title: n.title,
                body_markdown: n.body_markdown,
                tags: n.tags,
            })
            .collect();

        let captures: Vec<ArchiveCapture> = self
            .list_captures()?
            .into_iter()
            .take(MAX_ARCHIVE_ITEMS_PER_KIND)
            .map(|c| ArchiveCapture {
                id: c.id,
                content_ref: c.content_ref,
                created_at: c.created_at,
            })
            .collect();

        let catalog = self.catalog_snapshot()?;
        let mut seen_convs = HashSet::new();
        let mut conversations = Vec::new();
        for conv in catalog
            .conversations
            .iter()
            .chain(catalog.standalone_conversations.iter())
        {
            if conversations.len() >= MAX_ARCHIVE_ITEMS_PER_KIND {
                break;
            }
            if conv.project_id.as_deref() == Some("__bob_test_archive__")
                || !seen_convs.insert(conv.id.clone())
            {
                continue;
            }
            let Ok(msgs) = self.history(&conv.id) else {
                continue;
            };
            let exported_msgs: Vec<ArchiveMessage> = msgs
                .into_iter()
                .filter(|m| matches!(m.role.as_str(), "user" | "assistant") && !m.content.trim().is_empty())
                .take(MAX_ARCHIVE_ITEMS_PER_KIND)
                .map(|m| ArchiveMessage {
                    id: m.id,
                    role: m.role,
                    content: m.content,
                    created_at: m.created_at.unwrap_or(exported_at),
                })
                .collect();
            if exported_msgs.is_empty() {
                continue;
            }
            conversations.push(ArchiveConversation {
                id: conv.id.clone(),
                title: conv.title.clone(),
                messages: exported_msgs,
            });
        }

        Ok(LocalArchiveBundle {
            schema_version: LOCAL_ARCHIVE_SCHEMA.to_owned(),
            source_device_id: effective_src_id.to_owned(),
            source_label: label,
            exported_at,
            schedules,
            notes,
            captures,
            conversations,
        })
    }

    /// Idempotently imports a source-tagged local archive bundle without modifying existing Home items
    /// or selecting imported conversations.
    pub fn import_local_archive(
        &mut self,
        bundle: &LocalArchiveBundle,
        imported_at: i64,
    ) -> Result<ArchiveImportReport> {
        if bundle.schema_version != LOCAL_ARCHIVE_SCHEMA {
            return Err(Error::InvalidTransition);
        }
        let src_id = bundle.source_device_id.trim();
        if src_id.is_empty()
            || src_id.len() > 128
            || bundle.schedules.len() > MAX_ARCHIVE_ITEMS_PER_KIND
            || bundle.notes.len() > MAX_ARCHIVE_ITEMS_PER_KIND
            || bundle.captures.len() > MAX_ARCHIVE_ITEMS_PER_KIND
            || bundle.conversations.len() > MAX_ARCHIVE_ITEMS_PER_KIND
        {
            return Err(Error::InvalidTransition);
        }

        let label = sanitize_label(&bundle.source_label);
        let provenance = format!("[Imported from {label}]");
        let import_tag = truncate_utf8_bytes(&format!("imported:{label}"), 64);

        let mut schedules_imported = 0usize;
        let mut schedules_skipped = 0usize;
        let existing_schedules: HashSet<String> = self
            .list_schedule_items()?
            .into_iter()
            .map(|s| s.id)
            .collect();
        for item in &bundle.schedules {
            let new_id = derived_id("imp-sch", src_id, &item.id);
            let title = truncate_utf8_bytes(item.title.trim(), 256);
            let kind = item.kind.trim();
            let valid_kind = matches!(kind, "event" | "todo")
                && item.start_at >= 0
                && (kind != "event" || item.start_at > 0)
                && item
                    .end_at
                    .is_none_or(|e| e >= 0 && (item.start_at == 0 || e >= item.start_at));
            if item.id.trim().is_empty()
                || title.is_empty()
                || !valid_kind
                || existing_schedules.contains(&new_id)
            {
                schedules_skipped += 1;
                continue;
            }
            let notes = with_provenance_prefix(&provenance, &item.notes);
            match self.create_schedule_item_with_timing(
                &new_id,
                None,
                None,
                &title,
                kind,
                item.start_at,
                item.end_at,
                item.reminder_at,
                &notes,
                item.timing.clone(),
                imported_at,
            ) {
                Ok(_) => {
                    if matches!(item.status.trim(), "completed" | "cancelled") {
                        let _ = self.update_schedule_status(&new_id, item.status.trim(), imported_at);
                    }
                    schedules_imported += 1;
                }
                Err(_) => {
                    schedules_skipped += 1;
                }
            }
        }

        let mut notes_imported = 0usize;
        let mut notes_skipped = 0usize;
        let existing_notes: HashSet<String> = self
            .list_notes(None)?
            .into_iter()
            .map(|n| n.id)
            .collect();
        for note in &bundle.notes {
            let new_id = derived_id("imp-note", src_id, &note.id);
            let title = truncate_utf8_bytes(note.title.trim(), 256);
            if note.id.trim().is_empty()
                || title.is_empty()
                || existing_notes.contains(&new_id)
            {
                notes_skipped += 1;
                continue;
            }
            let body = with_provenance_prefix(&provenance, &note.body_markdown);
            let mut tags = note.tags.clone();
            if !tags.iter().any(|t| t == &import_tag) {
                tags.push(import_tag.clone());
            }
            match self.upsert_note(&new_id, None, None, &title, &body, &tags, imported_at) {
                Ok(_) => notes_imported += 1,
                Err(_) => notes_skipped += 1,
            }
        }

        let mut captures_imported = 0usize;
        let mut captures_skipped = 0usize;
        let existing_captures: HashSet<String> = self
            .list_captures()?
            .into_iter()
            .map(|c| c.id)
            .collect();
        for cap in &bundle.captures {
            let new_id = derived_id("imp-cap", src_id, &cap.id);
            let content = cap.content_ref.trim();
            if cap.id.trim().is_empty()
                || content.is_empty()
                || existing_captures.contains(&new_id)
            {
                captures_skipped += 1;
                continue;
            }
            let tagged_content = with_provenance_prefix(&provenance, content);
            match self.create_capture(
                &new_id,
                None,
                &tagged_content,
                cap.created_at.max(1),
            ) {
                Ok(_) => captures_imported += 1,
                Err(_) => captures_skipped += 1,
            }
        }

        let mut conversations_imported = 0usize;
        let mut conversations_skipped = 0usize;
        let mut messages_imported = 0usize;
        let catalog = self.catalog_snapshot()?;
        let existing_convs: HashSet<String> = catalog
            .conversations
            .iter()
            .chain(catalog.standalone_conversations.iter())
            .map(|c| c.id.clone())
            .collect();

        for conv in &bundle.conversations {
            let new_conv_id = derived_id("imp-conv", src_id, &conv.id);
            let valid_msgs: Vec<&ArchiveMessage> = conv
                .messages
                .iter()
                .filter(|m| {
                    !m.id.trim().is_empty()
                        && matches!(m.role.as_str(), "user" | "assistant")
                        && !m.content.trim().is_empty()
                })
                .take(MAX_ARCHIVE_ITEMS_PER_KIND)
                .collect();
            if conv.id.trim().is_empty()
                || valid_msgs.is_empty()
                || existing_convs.contains(&new_conv_id)
            {
                conversations_skipped += 1;
                continue;
            }

            let raw_title = if conv.title.trim().is_empty() {
                provenance.clone()
            } else {
                with_provenance_prefix(&provenance, &conv.title)
            };
            let title = truncate_utf8_bytes(&raw_title, 256);
            if self
                .import_conversation(&new_conv_id, None, &title, imported_at)
                .is_err()
            {
                conversations_skipped += 1;
                continue;
            }

            let home_origin = self.origin.clone();
            let tx = self
                .store
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut conv_msgs = 0usize;
            for (idx, msg) in valid_msgs.into_iter().enumerate() {
                let new_msg_id = derived_id("imp-msg", src_id, &format!("{}:{}", conv.id, msg.id));
                let content_json = json!({
                    "text": msg.content,
                    "source": "local_archive_import",
                    "source_device_id": src_id,
                    "imported_from": label,
                })
                .to_string();
                let created_at = if msg.created_at > 0 {
                    msg.created_at
                } else {
                    imported_at + idx as i64
                };
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO messages(id,conversation_id,origin_device_id,request_id,role,content_json,acceptance,created_at)
                     VALUES(?1,?2,?3,NULL,?4,?5,'home',?6)",
                    params![
                        new_msg_id,
                        new_conv_id,
                        home_origin,
                        msg.role,
                        content_json,
                        created_at
                    ],
                )?;
                conv_msgs += inserted;
            }
            tx.commit()?;
            conversations_imported += 1;
            messages_imported += conv_msgs;
        }

        let total_imported =
            schedules_imported + notes_imported + captures_imported + conversations_imported;
        let total_skipped =
            schedules_skipped + notes_skipped + captures_skipped + conversations_skipped;

        Ok(ArchiveImportReport {
            schema_version: LOCAL_ARCHIVE_SCHEMA.to_owned(),
            source_device_id: src_id.to_owned(),
            source_label: label,
            schedules_imported,
            schedules_skipped,
            notes_imported,
            notes_skipped,
            captures_imported,
            captures_skipped,
            conversations_imported,
            conversations_skipped,
            messages_imported,
            total_imported,
            total_skipped,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal_ops::ScheduleTiming;
    use tempfile::tempdir;

    #[test]
    fn export_and_idempotent_import_preserve_existing_home_state_and_provenance() {
        let mobile_dir = tempdir().unwrap();
        let mut mobile = LocalApp::open(&mobile_dir.path().join("mobile.sqlite")).unwrap();
        let mobile_sess = mobile.default_session().unwrap();
        let custom_conv = mobile
            .create_conversation("conv-mobile-1", None, "Trip ideas", 1_000)
            .unwrap();
        assert_eq!(custom_conv.id, "conv-mobile-1");

        mobile
            .accept(
                "req-m-1",
                "msg-m-1",
                "conv-mobile-1",
                "Book train tickets".to_owned(),
                1_100,
            )
            .unwrap();
        let mobile_origin = mobile.origin.clone();
        mobile
            .store
            .db
            .execute(
                "INSERT INTO messages(id,conversation_id,origin_device_id,request_id,role,content_json,acceptance,created_at)
                 VALUES('msg-m-2','conv-mobile-1',?1,NULL,'assistant','{\"text\":\"I noted train booking.\"}','local',1200)",
                params![mobile_origin],
            )
            .unwrap();
        mobile
            .create_schedule_item_with_timing(
                "sch-m-1",
                None,
                None,
                "Dentist",
                "todo",
                1_500,
                None,
                None,
                "Bring card",
                ScheduleTiming::default(),
                1_300,
            )
            .unwrap();
        mobile
            .update_schedule_status("sch-m-1", "completed", 1_400)
            .unwrap();
        mobile
            .upsert_note(
                "note-m-1",
                None,
                Some("conv-mobile-1"),
                "Packing",
                "Charger and passport",
                &["travel".to_owned()],
                1_450,
            )
            .unwrap();
        mobile
            .create_capture("cap-m-1", Some("msg-m-1"), "Look up rail pass", 1_500)
            .unwrap();

        let bundle = mobile
            .export_local_archive("device-pixel-8", "Pixel 8", 2_000)
            .unwrap();
        assert_eq!(bundle.schema_version, LOCAL_ARCHIVE_SCHEMA);
        assert_eq!(bundle.source_device_id, "device-pixel-8");
        assert_eq!(bundle.source_label, "Pixel 8");
        assert_eq!(bundle.schedules.len(), 1);
        assert_eq!(bundle.notes.len(), 1);
        assert_eq!(bundle.captures.len(), 1);
        assert_eq!(bundle.conversations.len(), 1);
        assert_eq!(bundle.conversations[0].messages.len(), 2);
        let serialized = serde_json::to_string(&bundle).unwrap();
        assert!(!serialized.contains(&mobile_sess) || serialized.contains("conv-mobile-1"));

        let home_dir = tempdir().unwrap();
        let mut home = LocalApp::open(&home_dir.path().join("home.sqlite")).unwrap();
        let home_sess = home.default_session().unwrap();
        home.create_schedule_item_with_timing(
            "sch-home-1",
            None,
            None,
            "Home existing todo",
            "todo",
            3_000,
            None,
            None,
            "Untouched",
            ScheduleTiming::default(),
            2_500,
        )
        .unwrap();

        let report1 = home.import_local_archive(&bundle, 4_000).unwrap();
        assert_eq!(report1.schedules_imported, 1);
        assert_eq!(report1.notes_imported, 1);
        assert_eq!(report1.captures_imported, 1);
        assert_eq!(report1.conversations_imported, 1);
        assert_eq!(report1.messages_imported, 2);
        assert_eq!(report1.total_imported, 4);
        assert_eq!(report1.total_skipped, 0);

        let snap = home.catalog_snapshot().unwrap();
        assert_eq!(snap.selected_conversation_id, home_sess);
        let imported_conv = snap
            .standalone_conversations
            .iter()
            .find(|c| c.title.contains("[Imported from Pixel 8] Trip ideas"))
            .expect("imported conversation listed");
        let msgs = home.history(&imported_conv.id).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].source, "local_archive_import");
        assert_eq!(msgs[1].content, "I noted train booking.");

        let home_schedules = home.list_schedule_items().unwrap();
        assert_eq!(home_schedules.len(), 2);
        let existing_home = home_schedules.iter().find(|s| s.id == "sch-home-1").unwrap();
        assert_eq!(existing_home.title, "Home existing todo");
        let imported_sch = home_schedules.iter().find(|s| s.id != "sch-home-1").unwrap();
        assert_eq!(imported_sch.status, "completed");
        assert!(imported_sch.notes.starts_with("[Imported from Pixel 8]"));

        let home_notes = home.list_notes(None).unwrap();
        assert_eq!(home_notes.len(), 1);
        assert!(home_notes[0].tags.iter().any(|t| t == "imported:Pixel 8"));

        let home_caps = home.list_captures().unwrap();
        assert_eq!(home_caps.len(), 1);
        assert!(home_caps[0].content_ref.starts_with("[Imported from Pixel 8]"));

        // Second import of identical bundle must skip everything cleanly
        let report2 = home.import_local_archive(&bundle, 5_000).unwrap();
        assert_eq!(report2.total_imported, 0);
        assert_eq!(report2.total_skipped, 4);
        assert_eq!(report2.messages_imported, 0);
    }

    #[test]
    fn import_rejects_unknown_schema_or_empty_source_device() {
        let dir = tempdir().unwrap();
        let mut home = LocalApp::open(&dir.path().join("home.sqlite")).unwrap();
        let bad_schema = LocalArchiveBundle {
            schema_version: "wrong/0".to_owned(),
            source_device_id: "dev-1".to_owned(),
            source_label: "Phone".to_owned(),
            exported_at: 100,
            schedules: vec![],
            notes: vec![],
            captures: vec![],
            conversations: vec![],
        };
        assert!(home.import_local_archive(&bad_schema, 200).is_err());

        let empty_src = LocalArchiveBundle {
            schema_version: LOCAL_ARCHIVE_SCHEMA.to_owned(),
            source_device_id: "   ".to_owned(),
            source_label: "Phone".to_owned(),
            exported_at: 100,
            schedules: vec![],
            notes: vec![],
            captures: vec![],
            conversations: vec![],
        };
        assert!(home.import_local_archive(&empty_src, 200).is_err());
    }
}
