//! Opt-in, local-only receipt metadata. No general Store connection, model,
//! network, file reader, automatic project resolver or serialization boundary.
use crate::app::LocalApp;
use crate::outbox::{digest, reject_link};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::path::Path;

const SCHEMA: &str = include_str!("../migrations/file_intake/0001.sql");
const DB_NAME: &str = "file-intake.sqlite3";

// Keep errors safe to log. Paths, SQL values and underlying errors stay private.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum IntakeError {
    #[error("private intake storage unavailable")]
    Storage,
    #[error("private intake identity or schema mismatch")]
    WrongDatabase,
    #[error("invalid intake metadata")]
    Invalid,
    #[error("intake identity reused with different metadata")]
    Conflict,
}

impl From<rusqlite::Error> for IntakeError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

type Result<T> = std::result::Result<T, IntakeError>;

/// Project selection never grants read, export, inference or file-move rights.
#[derive(PartialEq, Eq)]
pub enum ProjectChoice {
    Unassigned,
    Conflict,
    Manual(String),
}

/// Trusted local metadata only. Never derive Serialize or Debug for this type.
#[derive(PartialEq, Eq)]
pub struct IntakeItem {
    pub id: String,
    pub batch_id: String,
    pub source_ref: String,
    pub file_name: String,
    pub content_sha256: String,
    pub byte_len: i64,
    pub received_at: i64,
    pub project: ProjectChoice,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Receipt {
    Recorded,
    Replay,
}

pub struct FileIntake {
    db: Connection,
}

impl LocalApp {
    /// Only a trusted host may supply this private, non-synced directory.
    /// No user-selected source path, remote request or normal app startup may
    /// choose it. Opening the ordinary app never opens the private database.
    pub fn open_file_intake(&self, private_dir: &Path) -> Result<FileIntake> {
        if !private_dir.is_absolute()
            || !private_dir.is_dir()
            || private_dir
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(IntakeError::Storage);
        }
        for dir in private_dir.ancestors() {
            if dir.as_os_str().is_empty() {
                break;
            }
            // Only reject symlink / reparse directories, not directory link counts.
            let meta = dir.symlink_metadata().map_err(|_| IntakeError::Storage)?;
            if meta.is_symlink() {
                return Err(IntakeError::Storage);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(IntakeError::Storage);
                }
            }
        }
        let path = private_dir.join(DB_NAME);
        for suffix in ["", "-journal", "-wal", "-shm"] {
            reject_link(&private_dir.join(format!("{DB_NAME}{suffix}")))
                .map_err(|_| IntakeError::Storage)?;
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut db = Connection::open_with_flags(path, flags)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; PRAGMA synchronous=FULL;",
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let checksum = digest(SCHEMA.replace("\r\n", "\n").as_bytes());
        let empty: bool =
            tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get(0)
            })?;
        if empty {
            tx.execute_batch(SCHEMA)?;
            tx.execute(
                "INSERT INTO intake_schema VALUES(1, ?1, ?2)",
                params![self.origin, checksum],
            )?;
        } else {
            let matches: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM intake_schema
                    WHERE singleton=1 AND owner_id=?1 AND checksum=?2)
                 AND EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='intake_items')",
                params![self.origin, checksum],
                |r| r.get(0),
            ).map_err(|_| IntakeError::WrongDatabase)?;
            if !matches {
                return Err(IntakeError::WrongDatabase);
            }
        }
        tx.commit()?;
        Ok(FileIntake { db })
    }
}

impl FileIntake {
    /// The caller assigns a fresh ID per occurrence and retains it across retries.
    /// No hash lookup or cross-project duplicate hint occurs here.
    pub fn record(&mut self, item: &IntakeItem) -> Result<Receipt> {
        let valid = |s: &str| !s.trim().is_empty() && !s.contains('\0');
        let (state, project) = match &item.project {
            ProjectChoice::Unassigned => ("unassigned", None),
            ProjectChoice::Conflict => ("conflict", None),
            ProjectChoice::Manual(id) if valid(id) => ("manual", Some(id)),
            _ => return Err(IntakeError::Invalid),
        };
        if ![&item.id, &item.batch_id, &item.source_ref, &item.file_name]
            .iter()
            .all(|s| valid(s))
            || item.byte_len < 0
            || item.received_at < 0
            || item.content_sha256.len() != 64
            || !item
                .content_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(IntakeError::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO intake_items
                (id, batch_id, source_ref, file_name, content_sha256, byte_len,
                 received_at, project_state, project_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT(id) DO NOTHING",
            params![
                item.id,
                item.batch_id,
                item.source_ref,
                item.file_name,
                item.content_sha256,
                item.byte_len,
                item.received_at,
                state,
                project,
            ],
        )?;
        let receipt = if inserted == 1 {
            Receipt::Recorded
        } else if Self::read(&tx, &item.id)?.as_ref() == Some(item) {
            Receipt::Replay
        } else {
            return Err(IntakeError::Conflict);
        };
        tx.commit()?;
        Ok(receipt)
    }

    /// For the local owner only. Deliberately no cross-project listing or export.
    pub fn get(&self, id: &str) -> Result<Option<IntakeItem>> {
        Self::read(&self.db, id)
    }

    fn read(db: &Connection, id: &str) -> Result<Option<IntakeItem>> {
        let found = db
            .query_row(
                "SELECT id, batch_id, source_ref, file_name, content_sha256, byte_len,
                    received_at, project_state, project_id
             FROM intake_items WHERE id=?1",
                [id],
                Self::decode,
            )
            .optional()?;
        Ok(found)
    }

    fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<IntakeItem> {
        let state: String = row.get(7)?;
        let project = match (state.as_str(), row.get::<_, Option<String>>(8)?) {
            ("manual", Some(id)) => ProjectChoice::Manual(id),
            ("conflict", None) => ProjectChoice::Conflict,
            ("unassigned", None) => ProjectChoice::Unassigned,
            _ => return Err(rusqlite::Error::InvalidQuery),
        };
        Ok(IntakeItem {
            id: row.get(0)?,
            batch_id: row.get(1)?,
            source_ref: row.get(2)?,
            file_name: row.get(3)?,
            content_sha256: row.get(4)?,
            byte_len: row.get(5)?,
            received_at: row.get(6)?,
            project,
        })
    }
}
