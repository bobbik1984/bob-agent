use bob_kernel::{
    app::LocalApp,
    file_intake::{IntakeError, IntakeItem, ProjectChoice, Receipt},
    outbox::{digest, Store},
};
use rusqlite::Connection;

fn item(id: &str) -> IntakeItem {
    IntakeItem {
        id: id.into(),
        batch_id: "batchCanary".into(),
        source_ref: "senderCanary/pathCanary".into(),
        file_name: "L711_门头_#fileCanary_@ownerCanary.pdf".into(),
        content_sha256: digest(b"distinct private payload"),
        byte_len: 24,
        received_at: 42,
        project: ProjectChoice::Conflict,
    }
}

#[test]
fn independent_receipts_survive_restart_and_never_retarget_a_retry() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ordinary.db");
    let a = item("a");
    let mut b = item("b");
    b.source_ref = "different sender".into();
    b.project = ProjectChoice::Manual("chosen".into());
    let mut c = item("c");
    c.content_sha256 = digest(b"second version");
    c.byte_len = 14;
    c.project = ProjectChoice::Unassigned;
    {
        let app = LocalApp::open(&db).unwrap();
        let mut files = app.open_file_intake(dir.path()).unwrap();
        for receipt in [&a, &b, &c] {
            assert_eq!(files.record(receipt).unwrap(), Receipt::Recorded);
        }
        let mut changed = item("a");
        changed.project = ProjectChoice::Manual("other".into());
        assert_eq!(files.record(&changed), Err(IntakeError::Conflict));
        changed = item("a");
        changed.content_sha256 = c.content_sha256.clone();
        assert_eq!(files.record(&changed), Err(IntakeError::Conflict));
    }
    let app = LocalApp::open(&db).unwrap();
    let mut reopened = app.open_file_intake(dir.path()).unwrap();
    for receipt in [&a, &b, &c] {
        assert_eq!(reopened.record(receipt).unwrap(), Receipt::Replay);
        assert!(reopened.get(&receipt.id).unwrap().as_ref() == Some(receipt));
    }
    let other = LocalApp::open(&dir.path().join("other.db")).unwrap();
    assert!(matches!(
        other.open_file_intake(dir.path()),
        Err(IntakeError::WrongDatabase)
    ));
}

#[test]
fn invalid_metadata_does_not_insert_or_surface_private_input() {
    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(dir.path()).unwrap();
    let mut bad = item("bad");
    bad.project = ProjectChoice::Manual("   ".into());
    assert_eq!(files.record(&bad), Err(IntakeError::Invalid));
    bad.project = ProjectChoice::Unassigned;
    bad.content_sha256 = "secretCanary".into();
    let err = files.record(&bad).unwrap_err();
    assert_eq!(err, IntakeError::Invalid);
    assert!(!format!("{err} {err:?}").contains("secretCanary"));
    bad.content_sha256 = digest(b"");
    bad.byte_len = -1;
    assert_eq!(files.record(&bad), Err(IntakeError::Invalid));
    assert!(files.get("bad").unwrap().is_none());
}

#[test]
fn opt_in_only_and_never_migrate_a_foreign_database() {
    let dir = tempfile::tempdir().unwrap();
    let private = dir.path().join("file-intake.sqlite3");
    let app = LocalApp::open(&dir.path().join("ordinary.db")).unwrap();
    assert!(!private.exists());
    Connection::open(&private)
        .unwrap()
        .execute_batch("CREATE TABLE unrelated (id INTEGER);")
        .unwrap();
    let before = std::fs::read(&private).unwrap();
    assert!(matches!(
        app.open_file_intake(dir.path()),
        Err(IntakeError::WrongDatabase)
    ));
    assert_eq!(before, std::fs::read(&private).unwrap());
}

#[test]
fn private_metadata_never_reaches_sparks_fts_memory_sync_or_archive() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ordinary.db");
    let mut app = LocalApp::open(&db).unwrap();
    let ordinary = Connection::open(&db).unwrap();
    let marker = item("intakeCanary");
    let assert_clean = |value: String| {
        for needle in [
            "intakeCanary",
            "batchCanary",
            "fileCanary",
            "ownerCanary",
            "senderCanary",
            "pathCanary",
            &marker.content_sha256,
        ] {
            assert!(!value.contains(needle), "private metadata escaped");
        }
    };
    app.create_capture("text", None, "publicSpark #publicTag @publicOwner", 1)
        .unwrap();
    app.rebuild_or_sync_kb_index().unwrap();
    let bundle = || {
        serde_json::to_string(&app.export_peer_sync_bundle("sync", "{}".into()).unwrap()).unwrap()
    };
    let before = bundle();
    let revision = || {
        ordinary
            .query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let v = revision();
    let mut files = app.open_file_intake(dir.path()).unwrap();
    files.record(&marker).unwrap();
    assert!(files.get(&marker.id).unwrap().as_ref() == Some(&marker));
    assert_eq!(
        v,
        revision(),
        "receipt must not write to the ordinary database"
    );
    assert_eq!(before, bundle());
    assert!(app.kb_search("fileCanary", 20).unwrap().is_empty());
    // Force a real rebuild with a normal image capture. Keep positive controls.
    let image = app
        .put_capture_media("image/png", "iVBORw0KGgo=", 2)
        .unwrap();
    app.capture_with_image("image", None, "publicImage", None, None, Some(&image), 3)
        .unwrap();
    assert_eq!(
        app.capture_image_id("image").unwrap().as_ref(),
        Some(&image)
    );
    let inbox = app.list_inbox(Some("unsorted")).unwrap();
    assert_eq!(inbox.len(), 2);
    assert_clean(serde_json::to_string(&inbox).unwrap());
    assert!(app.capture_image_id(&marker.id).unwrap().is_none());
    app.rebuild_or_sync_kb_index().unwrap();
    assert!(!app.kb_search("publicSpark", 20).unwrap().is_empty());
    assert!(app.kb_search("fileCanary", 20).unwrap().is_empty());
    for (sql, positive) in [
        (
            "SELECT group_concat(doc_id||title||body||tags) FROM kb_fts",
            "publicSpark",
        ),
        (
            "SELECT group_concat(entity_tag) FROM kb_entity_edges",
            "publicTag",
        ),
    ] {
        let rows: String = ordinary.query_row(sql, [], |r| r.get(0)).unwrap();
        assert!(rows.contains(positive));
        assert_clean(rows);
    }
    assert!(app.list_memories(false).unwrap().is_empty());
    assert_clean(
        app.assistant_context(&app.default_session().unwrap(), "L711")
            .unwrap()
            .to_string(),
    );
    let archive = app.export_local_archive("device", "offline", 10).unwrap();
    let local = app
        .export_peer_sync_bundle("app-sync", "{}".into())
        .unwrap();
    for payload in [
        serde_json::to_string(&local).unwrap(),
        serde_json::to_string(&archive).unwrap(),
    ] {
        assert!(payload.contains("publicSpark") && payload.contains("publicImage"));
        assert_clean(payload);
    }
    drop(ordinary);
    drop(app);
    let store = Store::open(&db, 20).unwrap();
    let peer = store
        .export_peer_sync_bundle("peer-sync", "device", "{}".into())
        .unwrap();
    let payload = serde_json::to_string(&peer).unwrap();
    assert!(payload.contains("publicSpark") && payload.contains("publicImage"));
    assert_clean(payload);
}

#[test]
fn damaged_schema_and_ambiguous_directory_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let dir = tmp.path().join("private");
    std::fs::create_dir(&dir).unwrap();
    assert!(matches!(
        app.open_file_intake(&dir.join("..")),
        Err(IntakeError::Storage)
    ));
    let mut files = app.open_file_intake(&dir).unwrap();
    files.record(&item("intact")).unwrap();
    drop(files);
    let db = Connection::open(dir.join("file-intake.sqlite3")).unwrap();
    db.execute("UPDATE intake_schema SET checksum='changed'", [])
        .unwrap();
    assert!(matches!(
        app.open_file_intake(&dir),
        Err(IntakeError::WrongDatabase)
    ));
    let rows: i64 = db
        .query_row("SELECT count(*) FROM intake_items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

#[test]
fn legacy_v1_upgrades_to_v3_and_rejects_future_or_tampered_versions() {
    use bob_kernel::file_intake::{
        ActionIntent, NewActionPlan, NewResource, NewResourceVersion, SensitivityClass,
    };

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();

    // First obtain exact origin string via a helper v3 DB in another dir.
    let probe_dir = tmp.path().join("probe");
    std::fs::create_dir(&probe_dir).unwrap();
    let probe = app.open_file_intake(&probe_dir).unwrap();
    assert_eq!(probe.schema_version().unwrap(), 3);
    drop(probe);
    let probe_conn = Connection::open(probe_dir.join("file-intake.sqlite3")).unwrap();
    let origin: String = probe_conn
        .query_row(
            "SELECT owner_id FROM intake_schema WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let v1_sql = include_str!("../migrations/file_intake/0001.sql");
    let raw_v1_checksum = digest(v1_sql.replace("\r\n", "\n").as_bytes());
    let v3_checksum: String = probe_conn
        .query_row(
            "SELECT checksum FROM intake_schema WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(
        v3_checksum, raw_v1_checksum,
        "upgraded DB must differ from raw v1 checksum so pre-U1-B1 clients fail closed"
    );
    drop(probe_conn);

    // Build an authentic legacy v1 database.
    let legacy_dir = tmp.path().join("legacy_v1");
    std::fs::create_dir(&legacy_dir).unwrap();
    let legacy_path = legacy_dir.join("file-intake.sqlite3");
    let legacy_conn = Connection::open(&legacy_path).unwrap();
    legacy_conn.execute_batch(v1_sql).unwrap();
    legacy_conn
        .execute(
            "INSERT INTO intake_schema (singleton, owner_id, checksum) VALUES (1, ?1, ?2)",
            rusqlite::params![origin, raw_v1_checksum],
        )
        .unwrap();
    let legacy_item = item("legacy-1");
    legacy_conn
        .execute(
            "INSERT INTO intake_items
                (id, batch_id, source_ref, file_name, content_sha256, byte_len,
                 received_at, project_state, project_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'conflict', NULL)",
            rusqlite::params![
                legacy_item.id,
                legacy_item.batch_id,
                legacy_item.source_ref,
                legacy_item.file_name,
                legacy_item.content_sha256,
                legacy_item.byte_len,
                legacy_item.received_at,
            ],
        )
        .unwrap();
    drop(legacy_conn);

    // Reopen through U1-B1 client: must upgrade cleanly to v3 and preserve original row.
    let mut upgraded = app.open_file_intake(&legacy_dir).unwrap();
    assert_eq!(upgraded.schema_version().unwrap(), 3);
    assert!(upgraded.get("legacy-1").unwrap().as_ref() == Some(&legacy_item));
    assert_eq!(upgraded.record(&legacy_item).unwrap(), Receipt::Replay);
    // Upgraded DB supports v2/v3 tables cleanly.
    upgraded
        .create_resource(&NewResource {
            id: "res-legacy".into(),
            project_id: Some("projA".into()),
            canonical_name: "spec.pdf".into(),
            category: "doc".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 100,
        })
        .unwrap();
    upgraded
        .record_version(&NewResourceVersion {
            id: "ver-legacy".into(),
            resource_id: "res-legacy".into(),
            parent_version_id: None,
            version_label: Some("R01".into()),
            content_sha256: legacy_item.content_sha256.clone(),
            byte_len: 24,
            artifact_version_ref: None,
            created_at: 101,
        })
        .unwrap();
    upgraded
        .plan_action(&NewActionPlan {
            id: "act-legacy".into(),
            batch_id: "b1".into(),
            intake_item_id: Some("legacy-1".into()),
            intent: ActionIntent::CopyArchive,
            source_ref: "src".into(),
            source_identity: None,
            expected_byte_len: Some(24),
            staging_uri: None,
            target_uri: "dst".into(),
            resource_id: Some("res-legacy".into()),
            version_id: Some("ver-legacy".into()),
            replica_id: None,
            compensates_action_id: None,
            created_at: 102,
        })
        .unwrap();
    drop(upgraded);

    let verify_conn = Connection::open(&legacy_path).unwrap();
    let stored_checksum: String = verify_conn
        .query_row(
            "SELECT checksum FROM intake_schema WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_checksum, v3_checksum);
    let mig_count: i64 = verify_conn
        .query_row("SELECT count(*) FROM intake_migrations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mig_count, 3);
    drop(verify_conn);

    // Future user_version = 99 must fail closed with UnsupportedVersion without touching bytes.
    let future_dir = tmp.path().join("future_ver");
    std::fs::create_dir(&future_dir).unwrap();
    drop(app.open_file_intake(&future_dir).unwrap());
    let future_path = future_dir.join("file-intake.sqlite3");
    let fconn = Connection::open(&future_path).unwrap();
    fconn.execute_batch("PRAGMA user_version = 99;").unwrap();
    drop(fconn);
    let before_future = std::fs::read(&future_path).unwrap();
    assert_eq!(
        app.open_file_intake(&future_dir).err(),
        Some(IntakeError::UnsupportedVersion)
    );
    assert_eq!(before_future, std::fs::read(&future_path).unwrap());

    // Tampering with intake_migrations checksum must fail closed with WrongDatabase.
    let tamper_dir = tmp.path().join("tamper_mig");
    std::fs::create_dir(&tamper_dir).unwrap();
    drop(app.open_file_intake(&tamper_dir).unwrap());
    let tconn = Connection::open(tamper_dir.join("file-intake.sqlite3")).unwrap();
    tconn
        .execute(
            "UPDATE intake_migrations SET checksum=?1 WHERE version=2",
            [digest(b"tampered")],
        )
        .unwrap();
    drop(tconn);
    assert_eq!(
        app.open_file_intake(&tamper_dir).err(),
        Some(IntakeError::WrongDatabase)
    );

    // Future row inside intake_migrations must also fail closed with UnsupportedVersion without touching bytes.
    let future_row_dir = tmp.path().join("future_row");
    std::fs::create_dir(&future_row_dir).unwrap();
    drop(app.open_file_intake(&future_row_dir).unwrap());
    let future_row_path = future_row_dir.join("file-intake.sqlite3");
    let frconn = Connection::open(&future_row_path).unwrap();
    frconn
        .execute(
            "INSERT INTO intake_migrations (version, checksum, applied_at) VALUES (4, ?1, 200)",
            [digest(b"v4")],
        )
        .unwrap();
    drop(frconn);
    let before_future_row = std::fs::read(&future_row_path).unwrap();
    assert_eq!(
        app.open_file_intake(&future_row_dir).err(),
        Some(IntakeError::UnsupportedVersion)
    );
    assert_eq!(before_future_row, std::fs::read(&future_row_path).unwrap());

    // Dropping a trigger or altering collation must fail schema invariant checks even with intact checksums.
    let tamper_trig_dir = tmp.path().join("tamper_trigger");
    std::fs::create_dir(&tamper_trig_dir).unwrap();
    drop(app.open_file_intake(&tamper_trig_dir).unwrap());
    let ttconn = Connection::open(tamper_trig_dir.join("file-intake.sqlite3")).unwrap();
    ttconn
        .execute_batch("DROP TRIGGER immutable_resource_version_update;")
        .unwrap();
    drop(ttconn);
    assert_eq!(
        app.open_file_intake(&tamper_trig_dir).err(),
        Some(IntakeError::WrongDatabase)
    );

    // Legacy v1 DB with altered schema (renamed file_name) must fail upgrade pre-checks cleanly.
    let bad_v1_dir = tmp.path().join("bad_v1_col");
    std::fs::create_dir(&bad_v1_dir).unwrap();
    let bad_v1_path = bad_v1_dir.join("file-intake.sqlite3");
    let bv1 = Connection::open(&bad_v1_path).unwrap();
    bv1.execute_batch(&v1_sql.replace("file_name", "renamed_col"))
        .unwrap();
    bv1.execute(
        "INSERT INTO intake_schema (singleton, owner_id, checksum) VALUES (1, ?1, ?2)",
        rusqlite::params![origin, raw_v1_checksum],
    )
    .unwrap();
    drop(bv1);
    let before_bad_v1 = std::fs::read(&bad_v1_path).unwrap();
    assert_eq!(
        app.open_file_intake(&bad_v1_dir).err(),
        Some(IntakeError::WrongDatabase)
    );
    assert_eq!(before_bad_v1, std::fs::read(&bad_v1_path).unwrap());
}

#[test]
fn original_receipt_stays_immutable_across_reassignment_and_undo() {
    use bob_kernel::file_intake::{
        ActionIntent, ActionProgressUpdate, ActionStage, DecisionKind, NewActionPlan,
        NewIntakeDecision, NewResource, NewResourceVersion, SensitivityClass,
    };

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(tmp.path()).unwrap();
    assert!(files.foreign_keys_enabled().unwrap());
    assert!(files.recursive_triggers_enabled().unwrap());

    let original = item("orig-1");
    assert_eq!(files.record(&original).unwrap(), Receipt::Recorded);

    files
        .create_resource(&NewResource {
            id: "res-1".into(),
            project_id: Some("projB".into()),
            canonical_name: "door.pdf".into(),
            category: "review".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 50,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "ver-1".into(),
            resource_id: "res-1".into(),
            parent_version_id: None,
            version_label: Some("R01".into()),
            content_sha256: original.content_sha256.clone(),
            byte_len: original.byte_len,
            artifact_version_ref: None,
            created_at: 51,
        })
        .unwrap();

    // Create real committed filing + undo journal entries first.
    files
        .plan_action(&NewActionPlan {
            id: "act-ext".into(),
            batch_id: "batch-1".into(),
            intake_item_id: Some("orig-1".into()),
            intent: ActionIntent::CopyArchive,
            source_ref: original.source_ref.clone(),
            source_identity: None,
            expected_byte_len: Some(original.byte_len),
            staging_uri: Some("managed://staging/orig-1".into()),
            target_uri: "file:///local/projB/door.pdf".into(),
            resource_id: Some("res-1".into()),
            version_id: Some("ver-1".into()),
            replica_id: None,
            compensates_action_id: None,
            created_at: 55,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-ext".into(),
            stage: ActionStage::Staging,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: Some(original.byte_len),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 56,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-ext".into(),
            stage: ActionStage::Verifying,
            staging_uri: None,
            final_sha256: Some(original.content_sha256.clone()),
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 57,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-ext".into(),
            stage: ActionStage::Committing,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 58,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-ext".into(),
            stage: ActionStage::Committed,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 59,
        })
        .unwrap();

    files
        .plan_action(&NewActionPlan {
            id: "act-undo".into(),
            batch_id: "batch-undo".into(),
            intake_item_id: Some("orig-1".into()),
            intent: ActionIntent::UndoCopyArchive,
            source_ref: "file:///local/projB/door.pdf".into(),
            source_identity: None,
            expected_byte_len: Some(original.byte_len),
            staging_uri: None,
            target_uri: "pending".into(),
            resource_id: Some("res-1".into()),
            version_id: Some("ver-1".into()),
            replica_id: None,
            compensates_action_id: Some("act-ext".into()),
            created_at: 63,
        })
        .unwrap();

    // Nonexistent journal_id must be rejected with NotFound.
    assert_eq!(
        files
            .append_decision(&NewIntakeDecision {
                id: "dec-bad-j".into(),
                intake_item_id: "orig-1".into(),
                decision_kind: DecisionKind::Filed,
                project_id: Some("projB".into()),
                resource_id: Some("res-1".into()),
                version_id: Some("ver-1".into()),
                replica_id: None,
                journal_id: Some("missing-journal".into()),
                decided_at: 60,
            })
            .err(),
        Some(IntakeError::NotFound)
    );

    // Contradictory project_id against linked resource's project_id must fail with Invalid.
    assert_eq!(
        files
            .append_decision(&NewIntakeDecision {
                id: "dec-bad-proj".into(),
                intake_item_id: "orig-1".into(),
                decision_kind: DecisionKind::BindVersion,
                project_id: Some("projA".into()),
                resource_id: Some("res-1".into()),
                version_id: Some("ver-1".into()),
                replica_id: None,
                journal_id: None,
                decided_at: 60,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    let d1 = NewIntakeDecision {
        id: "dec-1".into(),
        intake_item_id: "orig-1".into(),
        decision_kind: DecisionKind::AssignProject,
        project_id: Some("projA".into()),
        resource_id: None,
        version_id: None,
        replica_id: None,
        journal_id: None,
        decided_at: 60,
    };
    let (dec1, r1) = files.append_decision(&d1).unwrap();
    assert_eq!(r1, Receipt::Recorded);
    assert_eq!(dec1.seq, 1);
    let (_, r1_replay) = files.append_decision(&d1).unwrap();
    assert_eq!(r1_replay, Receipt::Replay);

    let (dec2, _) = files
        .append_decision(&NewIntakeDecision {
            id: "dec-2".into(),
            intake_item_id: "orig-1".into(),
            decision_kind: DecisionKind::AssignProject,
            project_id: Some("projB".into()),
            resource_id: None,
            version_id: None,
            replica_id: None,
            journal_id: None,
            decided_at: 61,
        })
        .unwrap();
    assert_eq!(dec2.seq, 2);

    files
        .append_decision(&NewIntakeDecision {
            id: "dec-3".into(),
            intake_item_id: "orig-1".into(),
            decision_kind: DecisionKind::BindVersion,
            project_id: Some("projB".into()),
            resource_id: Some("res-1".into()),
            version_id: Some("ver-1".into()),
            replica_id: None,
            journal_id: None,
            decided_at: 62,
        })
        .unwrap();
    files
        .append_decision(&NewIntakeDecision {
            id: "dec-4".into(),
            intake_item_id: "orig-1".into(),
            decision_kind: DecisionKind::Filed,
            project_id: Some("projB".into()),
            resource_id: Some("res-1".into()),
            version_id: Some("ver-1".into()),
            replica_id: None,
            journal_id: Some("act-ext".into()),
            decided_at: 63,
        })
        .unwrap();
    files
        .append_decision(&NewIntakeDecision {
            id: "dec-5".into(),
            intake_item_id: "orig-1".into(),
            decision_kind: DecisionKind::Undone,
            project_id: None,
            resource_id: Some("res-1".into()),
            version_id: Some("ver-1".into()),
            replica_id: None,
            journal_id: Some("act-undo".into()),
            decided_at: 64,
        })
        .unwrap();

    // Original intake_items record remains intact and replayable.
    assert_eq!(files.record(&original).unwrap(), Receipt::Replay);
    assert!(files.get("orig-1").unwrap().as_ref() == Some(&original));
    assert_eq!(files.list_decisions_for_item("orig-1").unwrap().len(), 5);
    drop(files);

    // Immutability triggers AND recursive_triggers block UPDATE, DELETE, and INSERT OR REPLACE.
    let raw = Connection::open(tmp.path().join("file-intake.sqlite3")).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=ON; PRAGMA recursive_triggers=ON;")
        .unwrap();
    assert_eq!(
        raw.query_row("SELECT count(*) FROM intake_items", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(raw
        .execute("UPDATE intake_items SET file_name='tampered'", [])
        .is_err());
    assert!(raw.execute("DELETE FROM intake_items", []).is_err());
    assert!(raw
        .execute(
            "INSERT OR REPLACE INTO intake_items
                (id, batch_id, source_ref, file_name, content_sha256, byte_len,
                 received_at, project_state, project_id)
             VALUES ('orig-1', 'b', 's', 'replaced', ?1, 1, 1, 'unassigned', NULL)",
            [original.content_sha256.clone()],
        )
        .is_err());
    assert!(raw
        .execute("UPDATE intake_decisions SET project_id='X'", [])
        .is_err());
    assert!(raw.execute("DELETE FROM intake_decisions", []).is_err());
    assert!(raw
        .execute(
            "INSERT OR REPLACE INTO intake_decisions
                (id, intake_item_id, seq, decision_kind, project_id, decided_at)
             VALUES ('dec-1', 'orig-1', 1, 'assign_project', 'tampered', 99)",
            [],
        )
        .is_err());
    assert!(raw
        .execute("UPDATE resource_versions SET version_label='R99'", [])
        .is_err());
    assert!(raw.execute("DELETE FROM resource_versions", []).is_err());
    assert!(raw
        .execute(
            "INSERT OR REPLACE INTO resource_versions
                (id, resource_id, parent_version_id, version_label, content_sha256,
                 byte_len, artifact_version_ref, created_at)
             VALUES ('ver-1', 'res-1', NULL, 'R99', ?1, 1, NULL, 99)",
            [original.content_sha256],
        )
        .is_err());
}

#[test]
fn resources_versions_replicas_and_project_scoped_dedup() {
    use bob_kernel::file_intake::{
        NewResource, NewResourceVersion, NewVersionReplica, ReplicaAdapter, ReplicaAvailability,
        ReplicaKind, SensitivityClass, VerifyMethod,
    };

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(tmp.path()).unwrap();

    let shared_sha = digest(b"identical binary bytes");
    files
        .create_resource(&NewResource {
            id: "res-a".into(),
            project_id: Some("projA".into()),
            canonical_name: "plan.pdf".into(),
            category: "doc".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 10,
        })
        .unwrap();
    files
        .create_resource(&NewResource {
            id: "res-b".into(),
            project_id: Some("projB".into()),
            canonical_name: "plan_copy.pdf".into(),
            category: "doc".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 11,
        })
        .unwrap();

    files
        .record_version(&NewResourceVersion {
            id: "ver-a1".into(),
            resource_id: "res-a".into(),
            parent_version_id: None,
            version_label: Some("R01".into()),
            content_sha256: shared_sha.clone(),
            byte_len: 22,
            artifact_version_ref: Some("artifact-ver-77".into()),
            created_at: 12,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "ver-a2".into(),
            resource_id: "res-a".into(),
            parent_version_id: Some("ver-a1".into()),
            version_label: Some("R02".into()),
            content_sha256: digest(b"updated bytes"),
            byte_len: 13,
            artifact_version_ref: None,
            created_at: 13,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "ver-b1".into(),
            resource_id: "res-b".into(),
            parent_version_id: None,
            version_label: Some("R01".into()),
            content_sha256: shared_sha.clone(),
            byte_len: 22,
            artifact_version_ref: None,
            created_at: 14,
        })
        .unwrap();

    // Project-scoped dedup must never cross into projB.
    let hits_a = files
        .find_versions_by_sha_in_project("projA", &shared_sha)
        .unwrap();
    assert_eq!(hits_a.len(), 1);
    assert_eq!(hits_a[0].id, "ver-a1");
    assert_eq!(
        hits_a[0].artifact_version_ref.as_deref(),
        Some("artifact-ver-77")
    );

    // Cross-resource parent_version_id must be rejected.
    assert_eq!(
        files
            .record_version(&NewResourceVersion {
                id: "ver-bad-parent".into(),
                resource_id: "res-b".into(),
                parent_version_id: Some("ver-a1".into()),
                version_label: None,
                content_sha256: digest(b"z"),
                byte_len: 1,
                artifact_version_ref: None,
                created_at: 15,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    // Available replica requires verified_sha256 & verified_at.
    assert_eq!(
        files
            .record_replica(&NewVersionReplica {
                id: "rep-bad-avail".into(),
                version_id: "ver-a1".into(),
                adapter: ReplicaAdapter::LocalFs,
                location_uri: "file:///local/a.pdf".into(),
                replica_kind: ReplicaKind::Exact,
                derived_from_replica_id: None,
                availability: ReplicaAvailability::Available,
                verified_sha256: None,
                verify_method: None,
                verified_at: None,
                created_at: 20,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    // Derived replica requires derived_from_replica_id.
    assert_eq!(
        files
            .record_replica(&NewVersionReplica {
                id: "rep-bad-derived".into(),
                version_id: "ver-a1".into(),
                adapter: ReplicaAdapter::LocalFs,
                location_uri: "file:///local/preview.png".into(),
                replica_kind: ReplicaKind::DerivedPreview,
                derived_from_replica_id: None,
                availability: ReplicaAvailability::Pending,
                verified_sha256: None,
                verify_method: None,
                verified_at: None,
                created_at: 20,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    // Available exact replica with mismatched hash must be rejected on create & update.
    assert_eq!(
        files
            .record_replica(&NewVersionReplica {
                id: "rep-wrong-sha".into(),
                version_id: "ver-a1".into(),
                adapter: ReplicaAdapter::LocalFs,
                location_uri: "file:///local/wrong.pdf".into(),
                replica_kind: ReplicaKind::Exact,
                derived_from_replica_id: None,
                availability: ReplicaAvailability::Available,
                verified_sha256: Some(digest(b"wrong bytes")),
                verify_method: Some(VerifyMethod::StreamSha256),
                verified_at: Some(20),
                created_at: 20,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    files
        .record_replica(&NewVersionReplica {
            id: "rep-1".into(),
            version_id: "ver-a1".into(),
            adapter: ReplicaAdapter::ManagedUnsorted,
            location_uri: "unsorted://staging/a.pdf".into(),
            replica_kind: ReplicaKind::Exact,
            derived_from_replica_id: None,
            availability: ReplicaAvailability::Pending,
            verified_sha256: None,
            verify_method: None,
            verified_at: None,
            created_at: 20,
        })
        .unwrap();
    // Updating exact replica with wrong hash or missing verify_method must fail.
    assert_eq!(
        files
            .update_replica_availability(
                "rep-1",
                ReplicaAvailability::Available,
                Some(digest(b"mismatch")),
                Some(VerifyMethod::StreamSha256),
                Some(25),
                25,
            )
            .err(),
        Some(IntakeError::Invalid)
    );
    assert_eq!(
        files
            .update_replica_availability(
                "rep-1",
                ReplicaAvailability::Available,
                Some(shared_sha.clone()),
                None,
                Some(25),
                25,
            )
            .err(),
        Some(IntakeError::Invalid)
    );
    let updated_rep = files
        .update_replica_availability(
            "rep-1",
            ReplicaAvailability::Available,
            Some(shared_sha.clone()),
            Some(VerifyMethod::StreamSha256),
            Some(25),
            25,
        )
        .unwrap();
    assert_eq!(updated_rep.availability, ReplicaAvailability::Available);
    assert_eq!(
        updated_rep.verified_sha256.as_deref(),
        Some(shared_sha.as_str())
    );

    // Older verification timestamp or missing->available without fresh verify_method must fail.
    files
        .update_replica_availability("rep-1", ReplicaAvailability::Missing, None, None, None, 26)
        .unwrap();
    assert_eq!(
        files
            .update_replica_availability(
                "rep-1",
                ReplicaAvailability::Available,
                Some(shared_sha.clone()),
                Some(VerifyMethod::RehashFull),
                Some(24),
                27,
            )
            .err(),
        Some(IntakeError::Invalid)
    );
    // Revocation is terminal.
    files
        .update_replica_availability("rep-1", ReplicaAvailability::Revoked, None, None, None, 28)
        .unwrap();
    assert_eq!(
        files
            .update_replica_availability(
                "rep-1",
                ReplicaAvailability::Available,
                Some(shared_sha.clone()),
                Some(VerifyMethod::RehashFull),
                Some(29),
                29,
            )
            .err(),
        Some(IntakeError::InvalidTransition)
    );

    // Contradictory replica across resources must fail in append_decision when version_id is omitted.
    let rep_b = files
        .record_replica(&NewVersionReplica {
            id: "rep-b1".into(),
            version_id: "ver-b1".into(),
            adapter: ReplicaAdapter::LocalFs,
            location_uri: "file:///local/b1.pdf".into(),
            replica_kind: ReplicaKind::Exact,
            derived_from_replica_id: None,
            availability: ReplicaAvailability::Available,
            verified_sha256: Some(shared_sha.clone()),
            verify_method: Some(VerifyMethod::StreamSha256),
            verified_at: Some(21),
            created_at: 21,
        })
        .unwrap();
    assert_eq!(rep_b.id, "rep-b1");
    let orig = item("cross-check");
    files.record(&orig).unwrap();
    assert_eq!(
        files
            .append_decision(&bob_kernel::file_intake::NewIntakeDecision {
                id: "dec-cross-rep".into(),
                intake_item_id: "cross-check".into(),
                decision_kind: bob_kernel::file_intake::DecisionKind::Undone,
                project_id: None,
                resource_id: Some("res-a".into()),
                version_id: None,
                replica_id: Some("rep-b1".into()),
                journal_id: None,
                decided_at: 30,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    files
        .record_replica(&NewVersionReplica {
            id: "rep-preview".into(),
            version_id: "ver-a1".into(),
            adapter: ReplicaAdapter::LocalFs,
            location_uri: "file:///local/preview.png".into(),
            replica_kind: ReplicaKind::DerivedPreview,
            derived_from_replica_id: Some("rep-1".into()),
            availability: ReplicaAvailability::Available,
            verified_sha256: Some(digest(b"preview bytes")),
            verify_method: Some(VerifyMethod::RehashFull),
            verified_at: Some(26),
            created_at: 26,
        })
        .unwrap();
    assert_eq!(files.list_replicas_for_version("ver-a1").unwrap().len(), 2);

    // PRAGMA foreign_keys=ON enforced even for direct SQL inserts.
    drop(files);
    let raw = Connection::open(tmp.path().join("file-intake.sqlite3")).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    assert!(raw
        .execute(
            "INSERT INTO resource_versions
                (id, resource_id, parent_version_id, version_label, content_sha256,
                 byte_len, artifact_version_ref, created_at)
             VALUES ('bogus', 'missing-res', NULL, NULL, ?1, 1, NULL, 1)",
            [digest(b"x")],
        )
        .is_err());
}

#[test]
fn pre_copy_action_journal_survives_crash_and_enforces_state_machine() {
    use bob_kernel::file_intake::{
        ActionIntent, ActionProgressUpdate, ActionStage, NewActionPlan, NewTriageRule, RuleScope,
    };

    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("ordinary.db");
    let app = LocalApp::open(&db).unwrap();
    let mut files = app.open_file_intake(tmp.path()).unwrap();

    let eight_gib = 8_i64 * 1024 * 1024 * 1024;
    let three_gib = 3_i64 * 1024 * 1024 * 1024;

    // Undo action without compensates_action_id must fail validation.
    assert_eq!(
        files
            .plan_action(&NewActionPlan {
                id: "bad-undo".into(),
                batch_id: "b1".into(),
                intake_item_id: None,
                intent: ActionIntent::UndoCopyArchive,
                source_ref: "src".into(),
                source_identity: None,
                expected_byte_len: None,
                staging_uri: None,
                target_uri: "dst".into(),
                resource_id: None,
                version_id: None,
                replica_id: None,
                compensates_action_id: None,
                created_at: 10,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    let planned = files
        .plan_action(&NewActionPlan {
            id: "act-8g".into(),
            batch_id: "batch-8g".into(),
            intake_item_id: None,
            intent: ActionIntent::CopyArchive,
            source_ref: "external://8gb_model.zip".into(),
            source_identity: Some("vol:123/inode:456".into()),
            expected_byte_len: Some(eight_gib),
            staging_uri: None,
            target_uri: "local://archive/8gb_model.zip".into(),
            resource_id: None,
            version_id: None,
            replica_id: None,
            compensates_action_id: None,
            created_at: 100,
        })
        .unwrap();
    assert_eq!(planned.stage, ActionStage::Planned);
    assert!(planned.final_sha256.is_none());

    // CopyArchive must not skip Staging directly to Committing.
    assert_eq!(
        files
            .advance_action(&ActionProgressUpdate {
                id: "act-8g".into(),
                stage: ActionStage::Committing,
                staging_uri: None,
                final_sha256: Some(digest(b"fake")),
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 105,
            })
            .err(),
        Some(IntakeError::InvalidTransition)
    );

    let staged = files
        .advance_action(&ActionProgressUpdate {
            id: "act-8g".into(),
            stage: ActionStage::Staging,
            staging_uri: Some("managed://staging/act-8g.part".into()),
            final_sha256: None,
            bytes_copied: Some(three_gib),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 110,
        })
        .unwrap();
    assert_eq!(staged.stage, ActionStage::Staging);
    assert_eq!(staged.bytes_copied, three_gib);

    // Progress exceeding expected_byte_len must fail.
    assert_eq!(
        files
            .advance_action(&ActionProgressUpdate {
                id: "act-8g".into(),
                stage: ActionStage::Staging,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: Some(eight_gib + 1),
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 111,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    // Verifying before full expected_byte_len copied must fail.
    assert_eq!(
        files
            .advance_action(&ActionProgressUpdate {
                id: "act-8g".into(),
                stage: ActionStage::Verifying,
                staging_uri: None,
                final_sha256: Some(digest(b"partial")),
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 112,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    // Simulate crash & restart before final SHA-256 is computed.
    drop(files);
    let mut reopened = app.open_file_intake(tmp.path()).unwrap();
    let incomplete = reopened.list_incomplete_actions().unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].id, "act-8g");
    assert_eq!(incomplete[0].bytes_copied, three_gib);
    assert!(incomplete[0].final_sha256.is_none());

    // Committing without final_sha256 must fail with Invalid (after finishing copy + verifying).
    reopened
        .advance_action(&ActionProgressUpdate {
            id: "act-8g".into(),
            stage: ActionStage::Verifying,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: Some(eight_gib),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 120,
        })
        .unwrap();
    assert_eq!(
        reopened
            .advance_action(&ActionProgressUpdate {
                id: "act-8g".into(),
                stage: ActionStage::Committing,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 121,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    let final_hash = digest(b"8g completed bytes");
    reopened
        .advance_action(&ActionProgressUpdate {
            id: "act-8g".into(),
            stage: ActionStage::Committing,
            staging_uri: None,
            final_sha256: Some(final_hash.clone()),
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 121,
        })
        .unwrap();

    // Changing established final_sha256 or staging_uri must fail with Conflict.
    assert_eq!(
        reopened
            .advance_action(&ActionProgressUpdate {
                id: "act-8g".into(),
                stage: ActionStage::Committed,
                staging_uri: None,
                final_sha256: Some(digest(b"different")),
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: 122,
            })
            .err(),
        Some(IntakeError::Conflict)
    );

    let done = reopened
        .advance_action(&ActionProgressUpdate {
            id: "act-8g".into(),
            stage: ActionStage::Committed,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 123,
        })
        .unwrap();
    assert_eq!(done.stage, ActionStage::Committed);
    assert_eq!(done.final_sha256.as_deref(), Some(final_hash.as_str()));
    assert!(reopened.list_incomplete_actions().unwrap().is_empty());

    // Undo action compensating a mismatched intent (UndoMoveArchive for CopyArchive) must fail.
    assert_eq!(
        reopened
            .plan_action(&NewActionPlan {
                id: "bad-undo-mismatch".into(),
                batch_id: "b1".into(),
                intake_item_id: None,
                intent: ActionIntent::UndoMoveArchive,
                source_ref: "local://archive/8gb_model.zip".into(),
                source_identity: None,
                expected_byte_len: None,
                staging_uri: None,
                target_uri: "pending".into(),
                resource_id: None,
                version_id: None,
                replica_id: None,
                compensates_action_id: Some("act-8g".into()),
                created_at: 124,
            })
            .err(),
        Some(IntakeError::Invalid)
    );

    // Transitioning out of terminal Committed state must fail with InvalidTransition.
    assert_eq!(
        reopened
            .advance_action(&ActionProgressUpdate {
                id: "act-8g".into(),
                stage: ActionStage::Failed,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: Some("LATE".into()),
                updated_at: 124,
            })
            .err(),
        Some(IntakeError::InvalidTransition)
    );

    // Local attribution triage rule roundtrip & cross-project rule isolation.
    reopened
        .upsert_triage_rule(&NewTriageRule {
            id: "rule-1".into(),
            scope: RuleScope::User,
            keyword: "L711".into(),
            project_id: "projA".into(),
            category: "review".into(),
            suggested_subpath: Some("tenants/L711".into()),
            hit_count: 1,
            timestamp: 200,
        })
        .unwrap();
    let updated_rule = reopened
        .upsert_triage_rule(&NewTriageRule {
            id: "rule-1".into(),
            scope: RuleScope::User,
            keyword: "L711".into(),
            project_id: "projA".into(),
            category: "facade".into(),
            suggested_subpath: Some("tenants/L711/facade".into()),
            hit_count: 3,
            timestamp: 205,
        })
        .unwrap();
    assert_eq!(updated_rule.hit_count, 3);
    assert_eq!(reopened.list_user_triage_rules().unwrap().len(), 1);

    reopened
        .upsert_triage_rule(&NewTriageRule {
            id: "rule-pa".into(),
            scope: RuleScope::Project,
            keyword: "floorplan".into(),
            project_id: "projA".into(),
            category: "cad".into(),
            suggested_subpath: None,
            hit_count: 2,
            timestamp: 210,
        })
        .unwrap();
    reopened
        .upsert_triage_rule(&NewTriageRule {
            id: "rule-pb".into(),
            scope: RuleScope::Project,
            keyword: "floorplan".into(),
            project_id: "projB".into(),
            category: "review".into(),
            suggested_subpath: None,
            hit_count: 5,
            timestamp: 211,
        })
        .unwrap();
    let rules_a = reopened.list_project_triage_rules("projA").unwrap();
    let rules_b = reopened.list_project_triage_rules("projB").unwrap();
    assert_eq!(rules_a.len(), 1);
    assert_eq!(rules_a[0].id, "rule-pa");
    assert_eq!(rules_b.len(), 1);
    assert_eq!(rules_b[0].id, "rule-pb");
    assert_eq!(
        reopened.list_project_triage_rules("   ").err(),
        Some(IntakeError::Invalid)
    );
}

#[test]
fn extended_u1_b1_tables_preserve_ordinary_database_and_export_isolation() {
    use bob_kernel::file_intake::{
        ActionIntent, ActionProgressUpdate, ActionStage, DecisionKind, NewActionPlan,
        NewIntakeDecision, NewResource, NewResourceVersion, NewTriageRule, NewVersionReplica,
        ReplicaAdapter, ReplicaAvailability, ReplicaKind, RuleScope, SensitivityClass,
        VerifyMethod,
    };

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ordinary.db");
    let mut app = LocalApp::open(&db).unwrap();
    let ordinary = Connection::open(&db).unwrap();

    app.create_capture("text", None, "publicB1 #publicB1", 1)
        .unwrap();
    app.rebuild_or_sync_kb_index().unwrap();
    let rev_before: i64 = ordinary
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap();

    let mut files = app.open_file_intake(dir.path()).unwrap();
    let secret_sha = digest(b"u1-b1 canary bytes");
    files
        .record(&IntakeItem {
            id: "b1-item".into(),
            batch_id: "b1-batchCanary".into(),
            source_ref: "b1-senderCanary".into(),
            file_name: "b1-fileCanary.dwg".into(),
            content_sha256: secret_sha.clone(),
            byte_len: 18,
            received_at: 10,
            project: ProjectChoice::Unassigned,
        })
        .unwrap();
    files
        .create_resource(&NewResource {
            id: "b1-resCanary".into(),
            project_id: Some("b1-projCanary".into()),
            canonical_name: "b1-canonCanary.dwg".into(),
            category: "cad".into(),
            sensitivity: SensitivityClass::LocalRestricted,
            created_at: 11,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "b1-verCanary".into(),
            resource_id: "b1-resCanary".into(),
            parent_version_id: None,
            version_label: Some("R99".into()),
            content_sha256: secret_sha.clone(),
            byte_len: 18,
            artifact_version_ref: None,
            created_at: 12,
        })
        .unwrap();
    files
        .record_replica(&NewVersionReplica {
            id: "b1-repCanary".into(),
            version_id: "b1-verCanary".into(),
            adapter: ReplicaAdapter::LocalFs,
            location_uri: "file:///private/b1-canonCanary.dwg".into(),
            replica_kind: ReplicaKind::Exact,
            derived_from_replica_id: None,
            availability: ReplicaAvailability::Available,
            verified_sha256: Some(secret_sha.clone()),
            verify_method: Some(VerifyMethod::StreamSha256),
            verified_at: Some(13),
            created_at: 13,
        })
        .unwrap();
    files
        .append_decision(&NewIntakeDecision {
            id: "b1-decCanary".into(),
            intake_item_id: "b1-item".into(),
            decision_kind: DecisionKind::Filed,
            project_id: Some("b1-projCanary".into()),
            resource_id: Some("b1-resCanary".into()),
            version_id: Some("b1-verCanary".into()),
            replica_id: Some("b1-repCanary".into()),
            journal_id: None,
            decided_at: 14,
        })
        .unwrap();
    let act = files
        .plan_action(&NewActionPlan {
            id: "b1-actCanary".into(),
            batch_id: "b1-batchCanary".into(),
            intake_item_id: Some("b1-item".into()),
            intent: ActionIntent::CopyArchive,
            source_ref: "b1-senderCanary".into(),
            source_identity: None,
            expected_byte_len: Some(18),
            staging_uri: Some("managed://b1-stageCanary".into()),
            target_uri: "file:///private/b1-canonCanary.dwg".into(),
            resource_id: Some("b1-resCanary".into()),
            version_id: Some("b1-verCanary".into()),
            replica_id: Some("b1-repCanary".into()),
            compensates_action_id: None,
            created_at: 15,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: act.id.clone(),
            stage: ActionStage::Staging,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: Some(18),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 16,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: act.id.clone(),
            stage: ActionStage::Verifying,
            staging_uri: None,
            final_sha256: Some(secret_sha.clone()),
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 17,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: act.id.clone(),
            stage: ActionStage::Committing,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 18,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: act.id,
            stage: ActionStage::Committed,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 19,
        })
        .unwrap();
    files
        .upsert_triage_rule(&NewTriageRule {
            id: "b1-ruleCanary".into(),
            scope: RuleScope::Project,
            keyword: "b1-keywordCanary".into(),
            project_id: "b1-projCanary".into(),
            category: "cad".into(),
            suggested_subpath: Some("b1-subpathCanary".into()),
            hit_count: 1,
            timestamp: 17,
        })
        .unwrap();
    drop(files);

    let rev_after: i64 = ordinary
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rev_before, rev_after);

    app.rebuild_or_sync_kb_index().unwrap();
    let sync =
        serde_json::to_string(&app.export_peer_sync_bundle("sync", "{}".into()).unwrap()).unwrap();
    let archive =
        serde_json::to_string(&app.export_local_archive("dev", "offline", 20).unwrap()).unwrap();
    let ctx = app
        .assistant_context(&app.default_session().unwrap(), "b1-canonCanary")
        .unwrap()
        .to_string();
    let kb_hits = app.kb_search("b1-canonCanary", 20).unwrap();
    assert!(kb_hits.is_empty());

    for payload in [sync, archive, ctx] {
        for needle in [
            "b1-batchCanary",
            "b1-senderCanary",
            "b1-fileCanary",
            "b1-resCanary",
            "b1-projCanary",
            "b1-canonCanary",
            "b1-verCanary",
            "b1-repCanary",
            "b1-decCanary",
            "b1-actCanary",
            "b1-stageCanary",
            "b1-ruleCanary",
            "b1-keywordCanary",
            "b1-subpathCanary",
            &secret_sha,
        ] {
            assert!(!payload.contains(needle), "u1-b1 canary leaked");
        }
    }
}
