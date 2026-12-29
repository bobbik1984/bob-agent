//! Versioned schema migrations and structural compatibility guards for the
//! private file-intake SQLite database.

use super::{IntakeError, Result};
use crate::outbox::digest;
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) const CURRENT_SCHEMA_VERSION: i64 = 5;

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../../migrations/file_intake/0001.sql")),
    (2, include_str!("../../migrations/file_intake/0002.sql")),
    (3, include_str!("../../migrations/file_intake/0003.sql")),
    (4, include_str!("../../migrations/file_intake/0004.sql")),
    (5, include_str!("../../migrations/file_intake/0005.sql")),
];

pub(super) fn sql_checksum(sql: &str) -> String {
    digest(sql.replace("\r\n", "\n").as_bytes())
}

pub(super) fn chain_checksum(up_to_version: i64) -> Result<String> {
    if up_to_version == 1 {
        return Ok(sql_checksum(MIGRATIONS[0].1));
    }
    if !(2..=CURRENT_SCHEMA_VERSION).contains(&up_to_version) {
        return Err(IntakeError::UnsupportedVersion);
    }
    let parts: Vec<String> = MIGRATIONS
        .iter()
        .take(up_to_version as usize)
        .map(|(_, sql)| sql_checksum(sql))
        .collect();
    let combined = format!("v{up_to_version}:{}", parts.join(":"));
    Ok(digest(combined.as_bytes()))
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(i64::MAX as u64) as i64
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )?;
    Ok(exists)
}

fn read_schema_objects(conn: &Connection) -> Result<Vec<(String, String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT type, name, COALESCE(sql, '')
         FROM sqlite_schema
         WHERE type IN ('table', 'index', 'trigger')
           AND name NOT LIKE 'sqlite_%'
         ORDER BY type ASC, name ASC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let kind: String = r.get(0)?;
            let name: String = r.get(1)?;
            let raw_sql: String = r.get(2)?;
            Ok((kind, name, raw_sql.replace("\r\n", "\n")))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn canonical_schema_objects(version: i64) -> Result<Vec<(String, String, String)>> {
    if !(1..=CURRENT_SCHEMA_VERSION).contains(&version) {
        return Err(IntakeError::UnsupportedVersion);
    }
    let mem = Connection::open_in_memory()?;
    mem.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
    for &(ver, sql) in MIGRATIONS {
        if ver > version {
            break;
        }
        mem.execute_batch(sql)?;
    }
    read_schema_objects(&mem)
}

fn verify_schema_invariants(conn: &Connection, version: i64) -> Result<()> {
    let actual = read_schema_objects(conn)?;
    let expected = canonical_schema_objects(version)?;
    if actual != expected {
        return Err(IntakeError::WrongDatabase);
    }
    Ok(())
}

fn inspect_existing_connection(conn: &Connection, owner_id: &str) -> Result<Option<i64>> {
    let db_ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !(0..=CURRENT_SCHEMA_VERSION).contains(&db_ver) {
        return Err(IntakeError::UnsupportedVersion);
    }

    let empty: bool =
        conn.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
            r.get(0)
        })?;
    if empty {
        if db_ver != 0 {
            return Err(IntakeError::WrongDatabase);
        }
        return Ok(None);
    }

    if !table_exists(conn, "intake_schema")? || !table_exists(conn, "intake_items")? {
        return Err(IntakeError::WrongDatabase);
    }
    let schema_count: i64 =
        conn.query_row("SELECT count(*) FROM intake_schema", [], |r| r.get(0))?;
    if schema_count != 1 {
        return Err(IntakeError::WrongDatabase);
    }
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT owner_id, checksum FROM intake_schema WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (_, stored_checksum) = match row {
        Some(pair) if pair.0 == owner_id => pair,
        _ => return Err(IntakeError::WrongDatabase),
    };

    let has_migrations = table_exists(conn, "intake_migrations")?;
    if !has_migrations {
        if db_ver != 0 || stored_checksum != sql_checksum(MIGRATIONS[0].1) {
            return Err(IntakeError::WrongDatabase);
        }
        verify_schema_invariants(conn, 1)?;
        return Ok(Some(1));
    }

    let mut stmt =
        conn.prepare("SELECT version, checksum FROM intake_migrations ORDER BY version ASC")?;
    let recorded: Vec<(i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);

    if recorded.iter().any(|(v, _)| *v > CURRENT_SCHEMA_VERSION) {
        return Err(IntakeError::UnsupportedVersion);
    }
    if !(1..=CURRENT_SCHEMA_VERSION).contains(&db_ver) {
        return Err(IntakeError::WrongDatabase);
    }
    if recorded.len() != db_ver as usize {
        return Err(IntakeError::WrongDatabase);
    }
    for (idx, (ver, cs)) in recorded.iter().enumerate() {
        let expected_ver = (idx as i64) + 1;
        if *ver != expected_ver || *cs != sql_checksum(MIGRATIONS[idx].1) {
            return Err(IntakeError::WrongDatabase);
        }
    }
    if stored_checksum != chain_checksum(db_ver)? {
        return Err(IntakeError::WrongDatabase);
    }
    verify_schema_invariants(conn, db_ver)?;
    Ok(Some(db_ver))
}

/// Inspects an existing database strictly read-only before opening RW/CREATE so
/// unsupported future versions or foreign databases never experience hot-journal
/// recovery or WAL checkpoints.
pub(super) fn preflight_existing_readonly(path: &Path, owner_id: &str) -> Result<bool> {
    let exists = match std::fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err(IntakeError::Storage),
    };
    if !exists {
        return Ok(false);
    }

    let ro = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    ro.execute_batch("PRAGMA trusted_schema=OFF;")?;
    let _ = inspect_existing_connection(&ro, owner_id)?;
    Ok(true)
}

fn apply_migrations_from(tx: &Transaction<'_>, start_after_version: i64, now: i64) -> Result<()> {
    for &(ver, sql) in MIGRATIONS {
        if ver <= start_after_version {
            continue;
        }
        tx.execute_batch(sql)?;
        if ver == 2 {
            tx.execute(
                "INSERT INTO intake_migrations (version, checksum, applied_at) VALUES (1, ?1, ?2)",
                params![sql_checksum(MIGRATIONS[0].1), now],
            )?;
        }
        tx.execute(
            "INSERT INTO intake_migrations (version, checksum, applied_at) VALUES (?1, ?2, ?3)",
            params![ver, sql_checksum(sql), now],
        )?;
        if ver == 4 {
            tx.execute(
                "INSERT OR IGNORE INTO file_search_docs
                    (resource_id, project_id, project_aliases, canonical_name, category,
                     version_labels, source_names, updated_at)
                 SELECT r.id, r.project_id, '', r.canonical_name, r.category,
                        COALESCE((SELECT group_concat(rv.version_label, ' ')
                                  FROM resource_versions rv
                                  WHERE rv.resource_id = r.id AND rv.version_label IS NOT NULL), ''),
                        COALESCE((SELECT group_concat(ii.file_name, ' ')
                                  FROM intake_decisions d
                                  INNER JOIN intake_items ii ON ii.id = d.intake_item_id
                                  WHERE d.resource_id = r.id), ''),
                        r.updated_at
                 FROM resources r",
                [],
            )?;
        }
    }
    let final_checksum = chain_checksum(CURRENT_SCHEMA_VERSION)?;
    let updated = tx.execute(
        "UPDATE intake_schema SET checksum=?1 WHERE singleton=1",
        [final_checksum],
    )?;
    if updated != 1 {
        return Err(IntakeError::WrongDatabase);
    }
    tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    verify_schema_invariants(tx, CURRENT_SCHEMA_VERSION)?;
    let recorded_checksum: String = tx.query_row(
        "SELECT checksum FROM intake_schema WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if recorded_checksum != chain_checksum(CURRENT_SCHEMA_VERSION)? {
        return Err(IntakeError::WrongDatabase);
    }
    Ok(())
}

pub(super) fn initialize_or_migrate(db: &mut Connection, owner_id: &str) -> Result<()> {
    let now = now_unix_secs();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match inspect_existing_connection(&tx, owner_id)? {
        None => {
            tx.execute_batch(MIGRATIONS[0].1)?;
            tx.execute(
                "INSERT INTO intake_schema VALUES(1, ?1, ?2)",
                params![owner_id, sql_checksum(MIGRATIONS[0].1)],
            )?;
            apply_migrations_from(&tx, 1, now)?;
        }
        Some(ver) if ver < CURRENT_SCHEMA_VERSION => {
            apply_migrations_from(&tx, ver, now)?;
        }
        Some(_) => {}
    }
    tx.commit()?;
    Ok(())
}
