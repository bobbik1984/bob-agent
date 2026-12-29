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
    assert_eq!(probe.schema_version().unwrap(), 5);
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

    // Reopen through current client: must upgrade cleanly to v5 and preserve original row.
    let mut upgraded = app.open_file_intake(&legacy_dir).unwrap();
    assert_eq!(upgraded.schema_version().unwrap(), 5);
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
    assert_eq!(mig_count, 5);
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
            "INSERT INTO intake_migrations (version, checksum, applied_at) VALUES (6, ?1, 200)",
            [digest(b"v6")],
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

#[test]
fn f4_u1_first_minute_offline_three_files_restart_search_open_undo() {
    use bob_kernel::file_intake::{
        local_path_from_uri, CopyArchiveRequest, LocalClassifyInput, ResourceSearchQuery,
        SensitivityClass, UndoArchiveRequest,
    };

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let private_dir = tmp.path().join("private");
    let external_dir = tmp.path().join("external");
    let staging_dir = tmp.path().join("staging");
    let archive_dir = tmp.path().join("archive");
    for d in [&private_dir, &external_dir, &staging_dir, &archive_dir] {
        std::fs::create_dir(d).unwrap();
    }

    // Three files: A and B share identical bytes from different senders; C shares A's name with different bytes.
    let src_a = external_dir.join("L711_门头方案.pdf");
    let src_b_dir = external_dir.join("sender_b");
    std::fs::create_dir(&src_b_dir).unwrap();
    let src_b = src_b_dir.join("L711_门头方案.pdf");
    let src_c_dir = external_dir.join("sender_c");
    std::fs::create_dir(&src_c_dir).unwrap();
    let src_c = src_c_dir.join("L711_门头方案.pdf");

    let bytes_ab = b"identical architectural facade spec v1 payload";
    let bytes_c = b"revised different facade spec v2 payload!";
    std::fs::write(&src_a, bytes_ab).unwrap();
    std::fs::write(&src_b, bytes_ab).unwrap();
    std::fs::write(&src_c, bytes_c).unwrap();
    let sha_ab = digest(bytes_ab);
    let sha_c = digest(bytes_c);

    let mut files = app.open_file_intake(&private_dir).unwrap();
    let presets = vec![("L711".into(), "proj-north".into())];

    // Step 1: Receive A, B, C with distinct intake IDs.
    let item_a = IntakeItem {
        id: "u1-a".into(),
        batch_id: "u1-batch".into(),
        source_ref: "sender-a".into(),
        file_name: "L711_门头方案.pdf".into(),
        content_sha256: sha_ab.clone(),
        byte_len: bytes_ab.len() as i64,
        received_at: 100,
        project: ProjectChoice::Manual("proj-north".into()),
    };
    let item_b = IntakeItem {
        id: "u1-b".into(),
        batch_id: "u1-batch".into(),
        source_ref: "sender-b".into(),
        file_name: "L711_门头方案.pdf".into(),
        content_sha256: sha_ab.clone(),
        byte_len: bytes_ab.len() as i64,
        received_at: 101,
        project: ProjectChoice::Manual("proj-north".into()),
    };
    let item_c = IntakeItem {
        id: "u1-c".into(),
        batch_id: "u1-batch".into(),
        source_ref: "sender-c".into(),
        file_name: "L711_门头方案.pdf".into(),
        content_sha256: sha_c.clone(),
        byte_len: bytes_c.len() as i64,
        received_at: 102,
        project: ProjectChoice::Manual("proj-north".into()),
    };
    files.record(&item_a).unwrap();
    files.record(&item_b).unwrap();
    files.record(&item_c).unwrap();

    // Archive A first.
    let target_a = archive_dir.join("L711_门头方案_v1.pdf");
    let out_a = files
        .copy_archive_file(
            &CopyArchiveRequest {
                action_id: "act-u1-a".into(),
                batch_id: "u1-batch".into(),
                intake_item_id: Some("u1-a".into()),
                source_path: src_a.clone(),
                staging_dir: staging_dir.clone(),
                target_path: target_a.clone(),
                project_id: Some("proj-north".into()),
                resource_id: "res-u1".into(),
                version_id: "ver-u1-ab".into(),
                replica_id: "rep-u1-ab".into(),
                decision_id: "dec-u1-a".into(),
                canonical_name: "L711_门头方案.pdf".into(),
                category: "review".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: None,
                version_label: Some("R01".into()),
                artifact_version_ref: None,
                timestamp: 105,
                available_space_override: None,
            },
            None,
            |_| {},
        )
        .unwrap();
    assert_eq!(out_a.version.content_sha256, sha_ab);

    // Inspect B: classifier immediately identifies exact byte duplicate against ver-u1-ab!
    let cls_b = files
        .classify_local_candidate(&LocalClassifyInput {
            file_name: "L711_门头方案.pdf".into(),
            content_sha256: Some(sha_ab.clone()),
            byte_len: bytes_ab.len() as u64,
            project_presets: presets.clone(),
        })
        .unwrap();
    assert_eq!(cls_b.exact_duplicate_version_ids, vec!["ver-u1-ab"]);
    assert!(!cls_b.same_name_different_content);

    // Record B's provenance on ver-u1-ab without erasing A.
    files
        .append_decision(&bob_kernel::file_intake::NewIntakeDecision {
            id: "dec-u1-b".into(),
            intake_item_id: "u1-b".into(),
            decision_kind: bob_kernel::file_intake::DecisionKind::BindVersion,
            project_id: Some("proj-north".into()),
            resource_id: Some("res-u1".into()),
            version_id: Some("ver-u1-ab".into()),
            replica_id: Some("rep-u1-ab".into()),
            journal_id: None,
            decided_at: 106,
        })
        .unwrap();

    // Inspect C: classifier sees same filename, different content -> candidate new version, never overwrite!
    let cls_c = files
        .classify_local_candidate(&LocalClassifyInput {
            file_name: "L711_门头方案.pdf".into(),
            content_sha256: Some(sha_c.clone()),
            byte_len: bytes_c.len() as u64,
            project_presets: presets,
        })
        .unwrap();
    assert!(cls_c.exact_duplicate_version_ids.is_empty());
    assert!(cls_c.same_name_different_content);

    let target_c = archive_dir.join("L711_门头方案_v2.pdf");
    files
        .copy_archive_file(
            &CopyArchiveRequest {
                action_id: "act-u1-c".into(),
                batch_id: "u1-batch".into(),
                intake_item_id: Some("u1-c".into()),
                source_path: src_c.clone(),
                staging_dir: staging_dir.clone(),
                target_path: target_c.clone(),
                project_id: Some("proj-north".into()),
                resource_id: "res-u1".into(),
                version_id: "ver-u1-c".into(),
                replica_id: "rep-u1-c".into(),
                decision_id: "dec-u1-c".into(),
                canonical_name: "L711_门头方案.pdf".into(),
                category: "review".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: Some("ver-u1-ab".into()),
                version_label: Some("R02".into()),
                artifact_version_ref: None,
                timestamp: 107,
                available_space_override: None,
            },
            None,
            |_| {},
        )
        .unwrap();

    // Check 3 disk-usage metrics.
    let disk = files.compute_disk_usage(&staging_dir, 100).unwrap();
    assert_eq!(disk.estimated_additional_bytes, 100);
    assert_eq!(disk.staging_occupied_bytes, 0);
    assert_eq!(
        disk.verified_archive_bytes,
        (bytes_ab.len() + bytes_c.len()) as u64
    );

    // Restart DB.
    drop(files);
    let mut reopened = app.open_file_intake(&private_dir).unwrap();
    let res = reopened
        .search_resources(&ResourceSearchQuery {
            query: "L711 门头".into(),
            authorized_projects: vec!["proj-north".into()],
            limit: 10,
        })
        .unwrap();
    assert_eq!(res.total_count, 2);
    let total_sources: usize = res.hits.iter().map(|h| h.intake_count).sum();
    assert_eq!(total_sources, 3);

    // Open verified path from hit and verify exact bytes match.
    let hit_c = res
        .hits
        .iter()
        .find(|h| h.version.id == "ver-u1-c")
        .unwrap();
    let rep_c = hit_c.best_replica.as_ref().unwrap();
    let path_c = local_path_from_uri(&rep_c.location_uri).unwrap();
    assert_eq!(std::fs::read(&path_c).unwrap(), bytes_c);

    // Undo copy archive: external source C stays completely untouched, replica C becomes Revoked.
    let undo_out = reopened
        .undo_archive_action(&UndoArchiveRequest {
            undo_action_id: "undo-u1-c".into(),
            batch_id: "undo-batch".into(),
            target_action_id: "act-u1-c".into(),
            decision_id: "dec-undo-c".into(),
            return_pending_decision_id: Some("dec-pend-c".into()),
            restore_to_alternate_path: None,
            timestamp: 120,
        })
        .unwrap();
    assert_eq!(
        undo_out.revoked_replica.as_ref().unwrap().availability,
        bob_kernel::file_intake::ReplicaAvailability::Revoked
    );
    assert_eq!(std::fs::read(&src_c).unwrap(), bytes_c);
}

#[test]
fn f4_u2_chinese_multi_token_search_and_permission_isolation() {
    use bob_kernel::file_intake::{
        NewResource, NewResourceVersion, ResourceSearchQuery, SensitivityClass,
    };

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(tmp.path()).unwrap();

    // Authorized dataset: facade R06/R07/R08 + floorplan R07 under "proj-north" aliased as "北区商业".
    files
        .create_resource(&NewResource {
            id: "res-facade".into(),
            project_id: Some("proj-north".into()),
            canonical_name: "L711_门头效果图".into(),
            category: "门头".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 10,
        })
        .unwrap();
    files
        .set_resource_project_aliases("res-facade", "北区商业 NorthCommercial", 10)
        .unwrap();
    for (idx, lbl) in ["R06", "R07", "R08"].iter().enumerate() {
        files
            .record_version(&NewResourceVersion {
                id: format!("ver-facade-{lbl}"),
                resource_id: "res-facade".into(),
                parent_version_id: None,
                version_label: Some((*lbl).into()),
                content_sha256: digest(format!("facade-{lbl}").as_bytes()),
                byte_len: 10,
                artifact_version_ref: None,
                created_at: 20 + idx as i64,
            })
            .unwrap();
    }

    files
        .create_resource(&NewResource {
            id: "res-plan".into(),
            project_id: Some("proj-north".into()),
            canonical_name: "L711_平面条件图".into(),
            category: "平面图".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 11,
        })
        .unwrap();
    files
        .set_resource_project_aliases("res-plan", "北区商业 NorthCommercial", 11)
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "ver-plan-R07".into(),
            resource_id: "res-plan".into(),
            parent_version_id: None,
            version_label: Some("R07".into()),
            content_sha256: digest(b"plan-R07"),
            byte_len: 8,
            artifact_version_ref: None,
            created_at: 25,
        })
        .unwrap();

    // Exact query assertions required by F4-U2 BEFORE inserting unauthorized data.
    let q = |db_files: &bob_kernel::file_intake::FileIntake, text: &str| {
        db_files
            .search_resources(&ResourceSearchQuery {
                query: text.into(),
                authorized_projects: vec!["proj-north".into()],
                limit: 20,
            })
            .unwrap()
    };
    assert_eq!(q(&files, "门头").total_count, 3);
    assert_eq!(q(&files, "L711 门头").total_count, 3);
    let exact_one = q(&files, "北区商业 门头 R07");
    assert_eq!(exact_one.total_count, 1);
    assert_eq!(exact_one.hits[0].version.id, "ver-facade-R07");
    assert_eq!(q(&files, "L711 R07").total_count, 2);
    // SQL wildcards must be treated literally.
    assert_eq!(q(&files, "%").total_count, 0);
    assert_eq!(q(&files, "____").total_count, 0);

    // Insert identically named file into unauthorized "secret-proj".
    files
        .create_resource(&NewResource {
            id: "res-secret".into(),
            project_id: Some("secret-proj".into()),
            canonical_name: "L711_门头效果图".into(),
            category: "门头".into(),
            sensitivity: SensitivityClass::LocalRestricted,
            created_at: 30,
        })
        .unwrap();
    files
        .set_resource_project_aliases("res-secret", "北区商业", 30)
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "ver-secret-R07".into(),
            resource_id: "res-secret".into(),
            parent_version_id: None,
            version_label: Some("R07".into()),
            content_sha256: digest(b"secret"),
            byte_len: 6,
            artifact_version_ref: None,
            created_at: 31,
        })
        .unwrap();

    // Results, counts, and version IDs for "proj-north" must stay 100% invariant.
    assert_eq!(q(&files, "门头").total_count, 3);
    assert_eq!(q(&files, "L711 门头").total_count, 3);
    let exact_after = q(&files, "北区商业 门头 R07");
    assert_eq!(exact_after.total_count, 1);
    assert_eq!(exact_after.hits[0].version.id, "ver-facade-R07");
    assert_eq!(q(&files, "L711 R07").total_count, 2);

    // Empty authorized project list leaks 0 hits & 0 count.
    assert_eq!(
        files
            .search_resources(&ResourceSearchQuery {
                query: "门头".into(),
                authorized_projects: vec![],
                limit: 20,
            })
            .unwrap()
            .total_count,
        0
    );
}

#[test]
fn f4_u3_real_file_isolation_regression() {
    use bob_kernel::file_intake::{CopyArchiveRequest, LocalClassifyInput, SensitivityClass};

    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("ordinary.db");
    let private_dir = tmp.path().join("private");
    let src_dir = tmp.path().join("src");
    let stage_dir = tmp.path().join("stage");
    let dst_dir = tmp.path().join("dst");
    for d in [&private_dir, &src_dir, &stage_dir, &dst_dir] {
        std::fs::create_dir(d).unwrap();
    }

    let mut app = LocalApp::open(&db).unwrap();
    let ordinary = Connection::open(&db).unwrap();
    app.create_capture("text", None, "publicControl #publicCtrl", 1)
        .unwrap();
    app.rebuild_or_sync_kb_index().unwrap();
    let rev_before: i64 = ordinary
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap();

    let mut files = app.open_file_intake(&private_dir).unwrap();

    // Real sensitive & unclassified files stay LocalRestricted / never hit ordinary DB or exports.
    let secret_src = src_dir.join("租金合同_realCanary.xlsx");
    let secret_bytes = b"confidential rent ledger canaryBytes";
    std::fs::write(&secret_src, secret_bytes).unwrap();
    let secret_sha = digest(secret_bytes);

    let cls = files
        .classify_local_candidate(&LocalClassifyInput {
            file_name: "租金合同_realCanary.xlsx".into(),
            content_sha256: Some(secret_sha.clone()),
            byte_len: secret_bytes.len() as u64,
            project_presets: vec![],
        })
        .unwrap();
    assert_eq!(cls.sensitivity, SensitivityClass::LocalRestricted);

    files
        .copy_archive_file(
            &CopyArchiveRequest {
                action_id: "act-u3".into(),
                batch_id: "batch-u3".into(),
                intake_item_id: None,
                source_path: secret_src,
                staging_dir: stage_dir,
                target_path: dst_dir.join("租金合同_realCanary.xlsx"),
                project_id: Some("proj-priv".into()),
                resource_id: "res-u3".into(),
                version_id: "ver-u3".into(),
                replica_id: "rep-u3".into(),
                decision_id: "dec-u3".into(),
                canonical_name: "租金合同_realCanary.xlsx".into(),
                category: cls.category,
                sensitivity: cls.sensitivity,
                parent_version_id: None,
                version_label: None,
                artifact_version_ref: None,
                timestamp: 50,
                available_space_override: None,
            },
            None,
            |_| {},
        )
        .unwrap();
    drop(files);

    let rev_after: i64 = ordinary
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rev_before, rev_after);

    app.rebuild_or_sync_kb_index().unwrap();
    assert!(!app.kb_search("publicControl", 20).unwrap().is_empty());
    assert!(app.kb_search("realCanary", 20).unwrap().is_empty());
    let sync =
        serde_json::to_string(&app.export_peer_sync_bundle("sync", "{}".into()).unwrap()).unwrap();
    let archive =
        serde_json::to_string(&app.export_local_archive("dev", "offline", 20).unwrap()).unwrap();
    let ctx_secret = app
        .assistant_context(&app.default_session().unwrap(), "realCanary")
        .unwrap()
        .to_string();
    for payload in [sync, archive] {
        assert!(payload.contains("publicControl"));
        assert!(!payload.contains("realCanary"));
        assert!(!payload.contains(&secret_sha));
    }
    assert!(!ctx_secret.contains("realCanary"));
    assert!(!ctx_secret.contains(&secret_sha));
}

#[test]
fn f4_u4_safety_copy_fast_move_faults_and_undo_conflicts() {
    use bob_kernel::file_intake::{
        ActionIntent, ActionProgressUpdate, ActionStage, CopyArchiveRequest,
        FastMoveArchiveRequest, FastMoveIneligibleReason, NewActionPlan, SensitivityClass,
        UndoArchiveRequest,
    };
    use std::sync::atomic::AtomicBool;

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let private_dir = tmp.path().join("private");
    let external_dir = tmp.path().join("external");
    let managed_unsorted = tmp.path().join("managed_unsorted");
    let staging_dir = tmp.path().join("staging");
    let archive_dir = tmp.path().join("archive");
    let synced_dir = tmp.path().join("synced_dir");
    for d in [
        &private_dir,
        &external_dir,
        &managed_unsorted,
        &staging_dir,
        &archive_dir,
        &synced_dir,
    ] {
        std::fs::create_dir(d).unwrap();
    }
    // Simulate Syncthing synced folder via `.stfolder` marker.
    std::fs::create_dir(synced_dir.join(".stfolder")).unwrap();

    let mut files = app.open_file_intake(&private_dir).unwrap();

    // 1. Insufficient disk space must fail cleanly without creating staging or target files.
    let src_ext = external_dir.join("model_pkg.zip");
    let payload = vec![0x5Au8; 600 * 1024];
    std::fs::write(&src_ext, &payload).unwrap();
    assert_eq!(
        files
            .copy_archive_file(
                &CopyArchiveRequest {
                    action_id: "act-nospace".into(),
                    batch_id: "b".into(),
                    intake_item_id: None,
                    source_path: src_ext.clone(),
                    staging_dir: staging_dir.clone(),
                    target_path: archive_dir.join("model_pkg.zip"),
                    project_id: None,
                    resource_id: "r1".into(),
                    version_id: "v1".into(),
                    replica_id: "rep1".into(),
                    decision_id: "d1".into(),
                    canonical_name: "model_pkg.zip".into(),
                    category: "package".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 10,
                    available_space_override: Some(1024),
                },
                None,
                |_| {},
            )
            .err(),
        Some(IntakeError::InsufficientSpace)
    );
    assert!(!archive_dir.join("model_pkg.zip").exists());

    // 2. Synced folder target is rejected.
    assert_eq!(
        files
            .copy_archive_file(
                &CopyArchiveRequest {
                    action_id: "act-synced".into(),
                    batch_id: "b".into(),
                    intake_item_id: None,
                    source_path: src_ext.clone(),
                    staging_dir: staging_dir.clone(),
                    target_path: synced_dir.join("model_pkg.zip"),
                    project_id: None,
                    resource_id: "r1".into(),
                    version_id: "v1".into(),
                    replica_id: "rep1".into(),
                    decision_id: "d1".into(),
                    canonical_name: "model_pkg.zip".into(),
                    category: "package".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 11,
                    available_space_override: None,
                },
                None,
                |_| {},
            )
            .err(),
        Some(IntakeError::SyncedOrCloudDirectory)
    );

    // 3. Cancellation mid-copy cleans only uncommitted staging file & keeps source intact.
    let cancel = AtomicBool::new(false);
    let mut callbacks = 0usize;
    let cancel_res = files.copy_archive_file(
        &CopyArchiveRequest {
            action_id: "act-cancel".into(),
            batch_id: "b".into(),
            intake_item_id: None,
            source_path: src_ext.clone(),
            staging_dir: staging_dir.clone(),
            target_path: archive_dir.join("cancelled.zip"),
            project_id: None,
            resource_id: "r-cancel".into(),
            version_id: "v-cancel".into(),
            replica_id: "rep-cancel".into(),
            decision_id: "d-cancel".into(),
            canonical_name: "cancelled.zip".into(),
            category: "package".into(),
            sensitivity: SensitivityClass::LocalStandard,
            parent_version_id: None,
            version_label: None,
            artifact_version_ref: None,
            timestamp: 12,
            available_space_override: None,
        },
        Some(&cancel),
        |_| {
            callbacks += 1;
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        },
    );
    assert_eq!(cancel_res.err(), Some(IntakeError::Cancelled));
    assert_eq!(callbacks, 1);
    assert_eq!(
        std::fs::read_dir(&staging_dir).unwrap().count(),
        0,
        "generated staging file must be completely removed on cancellation"
    );
    assert!(src_ext.exists());

    // 4. Target collision is refused (TargetExists), existing target untouched.
    let existing_target = archive_dir.join("already.zip");
    std::fs::write(&existing_target, b"existing target content").unwrap();
    assert_eq!(
        files
            .copy_archive_file(
                &CopyArchiveRequest {
                    action_id: "act-collision".into(),
                    batch_id: "b".into(),
                    intake_item_id: None,
                    source_path: src_ext.clone(),
                    staging_dir: staging_dir.clone(),
                    target_path: existing_target.clone(),
                    project_id: None,
                    resource_id: "r-col".into(),
                    version_id: "v-col".into(),
                    replica_id: "rep-col".into(),
                    decision_id: "d-col".into(),
                    canonical_name: "already.zip".into(),
                    category: "package".into(),
                    sensitivity: SensitivityClass::LocalStandard,
                    parent_version_id: None,
                    version_label: None,
                    artifact_version_ref: None,
                    timestamp: 13,
                    available_space_override: None,
                },
                None,
                |_| {},
            )
            .err(),
        Some(IntakeError::TargetExists)
    );
    assert_eq!(
        std::fs::read(&existing_target).unwrap(),
        b"existing target content"
    );

    // 5. Fast move ineligible when unconfigured, outside managed root, or hardlinked!
    assert_eq!(
        files
            .check_fast_move_eligibility(None, &src_ext, &archive_dir.join("x.zip"))
            .err(),
        Some(IntakeError::FastMoveIneligible(
            FastMoveIneligibleReason::NotConfigured
        ))
    );
    assert_eq!(
        files
            .check_fast_move_eligibility(
                Some(&managed_unsorted),
                &src_ext,
                &archive_dir.join("x.zip")
            )
            .err(),
        Some(IntakeError::FastMoveIneligible(
            FastMoveIneligibleReason::OutsideManagedUnsorted
        ))
    );
    let hl_a = managed_unsorted.join("hardlink_a.bin");
    let hl_b = external_dir.join("hardlink_b.bin");
    std::fs::write(&hl_a, b"hardlink bytes").unwrap();
    if std::fs::hard_link(&hl_a, &hl_b).is_ok() {
        assert_eq!(
            files
                .check_fast_move_eligibility(
                    Some(&managed_unsorted),
                    &hl_a,
                    &archive_dir.join("hardlink.bin"),
                )
                .err(),
            Some(IntakeError::FastMoveIneligible(
                FastMoveIneligibleReason::HardLinkOrReparse
            ))
        );
    }

    // 6. Managed fast move succeeds, then undo conflicts (target edited, original occupied -> alternate path).
    let fm_src = managed_unsorted.join("managed_big.dwg");
    let fm_bytes = b"managed fast move CAD drawing bytes";
    std::fs::write(&fm_src, fm_bytes).unwrap();
    let fm_target = archive_dir.join("managed_big.dwg");
    files
        .fast_move_archive_file(&FastMoveArchiveRequest {
            action_id: "act-fm".into(),
            batch_id: "b-fm".into(),
            intake_item_id: None,
            managed_unsorted_root: Some(managed_unsorted.clone()),
            source_path: fm_src.clone(),
            target_path: fm_target.clone(),
            project_id: Some("proj-fm".into()),
            resource_id: "res-fm".into(),
            version_id: "ver-fm".into(),
            replica_id: "rep-fm".into(),
            decision_id: "dec-fm".into(),
            canonical_name: "managed_big.dwg".into(),
            category: "cad".into(),
            sensitivity: SensitivityClass::LocalStandard,
            parent_version_id: None,
            version_label: None,
            artifact_version_ref: None,
            timestamp: 20,
        })
        .unwrap();
    assert!(!fm_src.exists());
    assert_eq!(std::fs::read(&fm_target).unwrap(), fm_bytes);

    // Edit target -> undo refuses to fabricate old-byte recovery!
    std::fs::write(&fm_target, b"USER EDITED CAD BYTES").unwrap();
    assert_eq!(
        files
            .undo_archive_action(&UndoArchiveRequest {
                undo_action_id: "undo-fm-edited".into(),
                batch_id: "ub1".into(),
                target_action_id: "act-fm".into(),
                decision_id: "ud1".into(),
                return_pending_decision_id: None,
                restore_to_alternate_path: None,
                timestamp: 21,
            })
            .err(),
        Some(IntakeError::SourceChanged)
    );
    assert_eq!(
        files.get_action("undo-fm-edited").unwrap().unwrap().stage,
        ActionStage::ConflictPaused
    );

    // Restore unmodified bytes, occupy original path -> undo pauses without overwriting new file, then alternate path succeeds.
    std::fs::write(&fm_target, fm_bytes).unwrap();
    std::fs::write(&fm_src, b"NEW FILE AT ORIGINAL PATH").unwrap();
    assert_eq!(
        files
            .undo_archive_action(&UndoArchiveRequest {
                undo_action_id: "undo-fm-occupied".into(),
                batch_id: "ub2".into(),
                target_action_id: "act-fm".into(),
                decision_id: "ud2".into(),
                return_pending_decision_id: None,
                restore_to_alternate_path: None,
                timestamp: 22,
            })
            .err(),
        Some(IntakeError::TargetExists)
    );
    assert_eq!(
        std::fs::read(&fm_src).unwrap(),
        b"NEW FILE AT ORIGINAL PATH"
    );

    let alt_restore = managed_unsorted.join("managed_big_restored.dwg");
    files
        .undo_archive_action(&UndoArchiveRequest {
            undo_action_id: "undo-fm-alt".into(),
            batch_id: "ub3".into(),
            target_action_id: "act-fm".into(),
            decision_id: "ud3".into(),
            return_pending_decision_id: None,
            restore_to_alternate_path: Some(alt_restore.clone()),
            timestamp: 23,
        })
        .unwrap();
    assert_eq!(std::fs::read(&alt_restore).unwrap(), fm_bytes);

    // 7. Reconcile safety (`P0-01` & `P1-01`): hand-crafted actions without
    //    kernel execution intent MUST pause safely instead of deleting files
    //    or inventing recovered metadata.
    let stale_stage = staging_dir.join("act-stale.part");
    std::fs::write(&stale_stage, b"partial").unwrap();
    files
        .plan_action(&NewActionPlan {
            id: "act-stale".into(),
            batch_id: "b-rec".into(),
            intake_item_id: None,
            intent: ActionIntent::CopyArchive,
            source_ref: bob_kernel::file_intake::canonical_local_uri(&src_ext).unwrap(),
            source_identity: None,
            expected_byte_len: Some(7),
            staging_uri: Some(bob_kernel::file_intake::canonical_local_uri(&stale_stage).unwrap()),
            target_uri: bob_kernel::file_intake::canonical_local_uri(
                &archive_dir.join("stale_never.bin"),
            )
            .unwrap(),
            resource_id: None,
            version_id: None,
            replica_id: None,
            compensates_action_id: None,
            created_at: 30,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-stale".into(),
            stage: ActionStage::Staging,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: Some(7),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 31,
        })
        .unwrap();

    let landed_path = archive_dir.join("landed_before_db.bin");
    let landed_bytes = b"landed safely on disk";
    std::fs::write(&landed_path, landed_bytes).unwrap();
    let landed_sha = digest(landed_bytes);
    let landed_stage = staging_dir.join("act-landed.part");
    files
        .plan_action(&NewActionPlan {
            id: "act-landed".into(),
            batch_id: "b-rec".into(),
            intake_item_id: None,
            intent: ActionIntent::CopyArchive,
            source_ref: bob_kernel::file_intake::canonical_local_uri(&src_ext).unwrap(),
            source_identity: None,
            expected_byte_len: Some(landed_bytes.len() as i64),
            staging_uri: Some(bob_kernel::file_intake::canonical_local_uri(&landed_stage).unwrap()),
            target_uri: bob_kernel::file_intake::canonical_local_uri(&landed_path).unwrap(),
            resource_id: None,
            version_id: None,
            replica_id: None,
            compensates_action_id: None,
            created_at: 32,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-landed".into(),
            stage: ActionStage::Staging,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: Some(landed_bytes.len() as i64),
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 33,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-landed".into(),
            stage: ActionStage::Verifying,
            staging_uri: None,
            final_sha256: Some(landed_sha),
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 34,
        })
        .unwrap();
    files
        .advance_action(&ActionProgressUpdate {
            id: "act-landed".into(),
            stage: ActionStage::Committing,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: None,
            updated_at: 35,
        })
        .unwrap();

    let rec = files.reconcile_incomplete_actions(40).unwrap();
    assert_eq!(rec.failed_uncommitted, 0);
    assert_eq!(rec.backfilled_committed, 0);
    assert_eq!(rec.conflict_paused, 4);
    assert!(
        stale_stage.exists(),
        "must never delete unowned staging path"
    );
    assert_eq!(
        files.get_action("act-stale").unwrap().unwrap().stage,
        ActionStage::ConflictPaused
    );
    assert_eq!(
        files.get_action("act-landed").unwrap().unwrap().stage,
        ActionStage::ConflictPaused
    );
}

#[test]
fn codex_p2_search_precision_project_rules_and_replay_conflict() {
    use bob_kernel::file_intake::{
        CopyArchiveRequest, IntakeItem, LocalClassifyInput, NewResource, NewResourceVersion,
        NewTriageRule, ProjectChoice, ResourceSearchQuery, RuleScope, SensitivityClass,
    };

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(tmp.path()).unwrap();

    // 1. Version precision (`P2-01`): R06 without receipts must not inherit R07 sources,
    //    and querying R07 must not match R070.
    files
        .create_resource(&NewResource {
            id: "r-ver-prec".into(),
            project_id: Some("p-prec".into()),
            canonical_name: "门头方案.dwg".into(),
            category: "cad".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 1,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "v-r06".into(),
            resource_id: "r-ver-prec".into(),
            parent_version_id: None,
            version_label: Some("R06".into()),
            content_sha256: digest(b"r06"),
            byte_len: 3,
            artifact_version_ref: None,
            created_at: 2,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "v-r07".into(),
            resource_id: "r-ver-prec".into(),
            parent_version_id: Some("v-r06".into()),
            version_label: Some("R07".into()),
            content_sha256: digest(b"r07"),
            byte_len: 3,
            artifact_version_ref: None,
            created_at: 3,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "v-r070".into(),
            resource_id: "r-ver-prec".into(),
            parent_version_id: Some("v-r07".into()),
            version_label: Some("R070".into()),
            content_sha256: digest(b"r070"),
            byte_len: 4,
            artifact_version_ref: None,
            created_at: 4,
        })
        .unwrap();
    files
        .record(&IntakeItem {
            id: "it-r07".into(),
            batch_id: "b-prec".into(),
            source_ref: "file:///C:/tmp/only_r07_source.dwg".into(),
            file_name: "only_r07_source.dwg".into(),
            content_sha256: digest(b"r07"),
            byte_len: 3,
            received_at: 5,
            project: ProjectChoice::Manual("p-prec".into()),
        })
        .unwrap();
    files
        .append_decision(&bob_kernel::file_intake::NewIntakeDecision {
            id: "dec-r07".into(),
            intake_item_id: "it-r07".into(),
            decision_kind: bob_kernel::file_intake::DecisionKind::Filed,
            project_id: Some("p-prec".into()),
            resource_id: Some("r-ver-prec".into()),
            version_id: Some("v-r07".into()),
            replica_id: None,
            journal_id: None,
            decided_at: 6,
        })
        .unwrap();

    let only_r07 = files
        .search_resources(&ResourceSearchQuery {
            query: "only_r07_source".into(),
            authorized_projects: vec!["p-prec".into()],
            limit: 10,
        })
        .unwrap();
    assert_eq!(only_r07.hits.len(), 1);
    assert_eq!(only_r07.hits[0].version.id, "v-r07");

    let exact_r07 = files
        .search_resources(&ResourceSearchQuery {
            query: "R07".into(),
            authorized_projects: vec!["p-prec".into()],
            limit: 10,
        })
        .unwrap();
    assert_eq!(exact_r07.hits.len(), 1);
    assert_eq!(exact_r07.hits[0].version.id, "v-r07");

    // 2. Two-stage classification (`P2-02`): project-scoped rule applies on unique match;
    //    conflicting project rules suppress project-derived category.
    files
        .upsert_triage_rule(&NewTriageRule {
            id: "u-north".into(),
            scope: RuleScope::User,
            keyword: "北区".into(),
            project_id: "proj-n".into(),
            category: "review".into(),
            suggested_subpath: None,
            hit_count: 1,
            timestamp: 10,
        })
        .unwrap();
    files
        .upsert_triage_rule(&NewTriageRule {
            id: "u-south".into(),
            scope: RuleScope::User,
            keyword: "南区".into(),
            project_id: "proj-s".into(),
            category: "review".into(),
            suggested_subpath: None,
            hit_count: 1,
            timestamp: 11,
        })
        .unwrap();
    files
        .upsert_triage_rule(&NewTriageRule {
            id: "p-elec".into(),
            scope: RuleScope::Project,
            keyword: "机电".into(),
            project_id: "proj-n".into(),
            category: "mep_spec".into(),
            suggested_subpath: None,
            hit_count: 1,
            timestamp: 12,
        })
        .unwrap();

    let proj_cls = files
        .classify_local_candidate(&LocalClassifyInput {
            file_name: "北区_机电点位_V1.2.dat".into(),
            content_sha256: None,
            byte_len: 10,
            project_presets: vec![],
        })
        .unwrap();
    assert!(proj_cls.project == ProjectChoice::Manual("proj-n".into()));
    assert_eq!(proj_cls.category, "mep_spec");
    assert_eq!(proj_cls.version_label.as_deref(), Some("V1.2"));

    let conflict_cls = files
        .classify_local_candidate(&LocalClassifyInput {
            file_name: "北区南区_机电说明.dat".into(),
            content_sha256: None,
            byte_len: 10,
            project_presets: vec![],
        })
        .unwrap();
    assert!(conflict_cls.project == ProjectChoice::Conflict);
    assert_eq!(conflict_cls.category, "other");

    // 3. Reused replica/resource ID mismatch fails closed BEFORE copying (`P1-06`).
    let staging = tmp.path().join("stg");
    let archive = tmp.path().join("arch");
    let ext = tmp.path().join("ext");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::create_dir_all(&ext).unwrap();
    let src_file = ext.join("sample.dat");
    std::fs::write(&src_file, b"payload-1").unwrap();
    let target_a = archive.join("sample_a.dat");
    let target_b = archive.join("sample_b.dat");
    files
        .copy_archive_file(
            &CopyArchiveRequest {
                action_id: "act-id-1".into(),
                batch_id: "b-id".into(),
                intake_item_id: None,
                source_path: src_file.clone(),
                staging_dir: staging.clone(),
                target_path: target_a,
                project_id: Some("p-prec".into()),
                resource_id: "res-reuse".into(),
                version_id: "ver-reuse".into(),
                replica_id: "rep-reuse".into(),
                decision_id: "dec-reuse".into(),
                canonical_name: "sample.dat".into(),
                category: "other".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: None,
                version_label: None,
                artifact_version_ref: None,
                timestamp: 20,
                available_space_override: None,
            },
            None,
            |_| {},
        )
        .unwrap();
    let err = files
        .copy_archive_file(
            &CopyArchiveRequest {
                action_id: "act-id-2".into(),
                batch_id: "b-id".into(),
                intake_item_id: None,
                source_path: src_file,
                staging_dir: staging,
                target_path: target_b.clone(),
                project_id: Some("p-prec".into()),
                resource_id: "res-reuse".into(),
                version_id: "ver-reuse".into(),
                replica_id: "rep-reuse".into(),
                decision_id: "dec-reuse-2".into(),
                canonical_name: "sample.dat".into(),
                category: "other".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: None,
                version_label: None,
                artifact_version_ref: None,
                timestamp: 21,
                available_space_override: None,
            },
            None,
            |_| {},
        )
        .err();
    assert_eq!(err, Some(IntakeError::Conflict));
    assert!(!target_b.exists());
}

#[test]
fn codex_p1_05_sync_root_exclusion_and_populated_v3_to_v4_backfill() {
    use bob_kernel::file_intake::{validate_local_managed_dir, ResourceSearchQuery};

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();

    // 1. P1-05: Hydrated directory under BOB_FILE_INTAKE_BLOCKED_SYNC_ROOTS is rejected.
    let custom_sync = tmp.path().join("CustomHydratedCloud");
    let custom_sub = custom_sync.join("nested_folder");
    std::fs::create_dir_all(&custom_sub).unwrap();
    let prev_env = std::env::var_os("BOB_FILE_INTAKE_BLOCKED_SYNC_ROOTS");
    unsafe {
        std::env::set_var("BOB_FILE_INTAKE_BLOCKED_SYNC_ROOTS", &custom_sync);
    }
    let sync_res = validate_local_managed_dir(&custom_sub);
    match prev_env {
        Some(v) => unsafe { std::env::set_var("BOB_FILE_INTAKE_BLOCKED_SYNC_ROOTS", v) },
        None => unsafe { std::env::remove_var("BOB_FILE_INTAKE_BLOCKED_SYNC_ROOTS") },
    }
    assert_eq!(sync_res, Err(IntakeError::SyncedOrCloudDirectory));

    // 2. Populated v3 -> v4 backfill verifies file_search_docs and search_resources immediately.
    let probe_dir = tmp.path().join("probe_v4");
    std::fs::create_dir_all(&probe_dir).unwrap();
    let probe = app.open_file_intake(&probe_dir).unwrap();
    drop(probe);
    let probe_conn = Connection::open(probe_dir.join("file-intake.sqlite3")).unwrap();
    let owner: String = probe_conn
        .query_row(
            "SELECT owner_id FROM intake_schema WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(probe_conn);

    let s1 = include_str!("../migrations/file_intake/0001.sql").replace("\r\n", "\n");
    let s2 = include_str!("../migrations/file_intake/0002.sql").replace("\r\n", "\n");
    let s3 = include_str!("../migrations/file_intake/0003.sql").replace("\r\n", "\n");
    let c1 = digest(s1.as_bytes());
    let c2 = digest(s2.as_bytes());
    let c3 = digest(s3.as_bytes());
    let v3_chain = digest(format!("v3:{c1}:{c2}:{c3}").as_bytes());

    let v3_dir = tmp.path().join("pop_v3");
    std::fs::create_dir_all(&v3_dir).unwrap();
    let v3_db = v3_dir.join("file-intake.sqlite3");
    let conn = Connection::open(&v3_db).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    conn.execute_batch(&s1).unwrap();
    conn.execute(
        "INSERT INTO intake_schema (singleton, owner_id, checksum) VALUES (1, ?1, ?2)",
        rusqlite::params![owner, v3_chain],
    )
    .unwrap();
    conn.execute_batch(&s2).unwrap();
    conn.execute_batch(&s3).unwrap();
    for (ver, cs) in [(1_i64, &c1), (2, &c2), (3, &c3)] {
        conn.execute(
            "INSERT INTO intake_migrations (version, checksum, applied_at) VALUES (?1, ?2, 10)",
            rusqlite::params![ver, cs],
        )
        .unwrap();
    }
    conn.pragma_update(None, "user_version", 3).unwrap();

    // Populate v3 resource, version, intake_item, and decision prior to v4 upgrade.
    conn.execute(
        "INSERT INTO resources (id, owner_instance, revision, project_id, canonical_name, category, sensitivity, created_at, updated_at)
         VALUES ('res-v3', ?1, 1, 'proj-v3', '龙华北站_幕墙节点.dwg', 'cad', 'local_standard', 100, 100)",
        [owner],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO resource_versions (id, resource_id, parent_version_id, version_label, content_sha256, byte_len, artifact_version_ref, created_at)
         VALUES ('ver-v3', 'res-v3', NULL, 'R03', ?1, 42, NULL, 101)",
        [digest(b"v3-file-bytes")],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO intake_items (id, batch_id, source_ref, file_name, content_sha256, byte_len, received_at, project_state, project_id)
         VALUES ('it-v3', 'b-v3', 'file:///C:/v3/src_muqiang.dwg', 'src_muqiang.dwg', ?1, 42, 99, 'manual', 'proj-v3')",
        [digest(b"v3-file-bytes")],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO intake_decisions (id, intake_item_id, seq, decision_kind, project_id, resource_id, version_id, replica_id, journal_id, decided_at)
         VALUES ('dec-v3', 'it-v3', 1, 'filed', 'proj-v3', 'res-v3', 'ver-v3', NULL, NULL, 102)",
        [],
    )
    .unwrap();
    drop(conn);

    // Upgrade v3 -> v5 via normal open_file_intake and verify backfill + search.
    let upgraded = app.open_file_intake(&v3_dir).unwrap();
    assert_eq!(upgraded.schema_version().unwrap(), 5);
    let hits = upgraded
        .search_resources(&ResourceSearchQuery {
            query: "幕墙 R03".into(),
            authorized_projects: vec!["proj-v3".into()],
            limit: 10,
        })
        .unwrap();
    assert_eq!(hits.hits.len(), 1);
    assert_eq!(hits.hits[0].resource.id, "res-v3");
    assert_eq!(hits.hits[0].intake_count, 1);
}

#[test]
fn codex_round2_preflight_search_and_disk_accounting_regressions() {
    use bob_kernel::file_intake::{
        extract_version_label, CopyArchiveRequest, FastMoveArchiveRequest, NewResource,
        NewResourceVersion, ResourceSearchQuery, SensitivityClass, UndoArchiveRequest,
    };

    assert_eq!(extract_version_label("report_V1.2"), Some("V1.2".into()));

    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(tmp.path()).unwrap();

    // 1. Existing version_id with different digest AND invalid parent_version_id both fail
    //    preflight BEFORE moving source!
    let staging = tmp.path().join("stg");
    let archive = tmp.path().join("arch");
    let unsorted = tmp.path().join("unsorted");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::create_dir_all(&unsorted).unwrap();

    files
        .create_resource(&NewResource {
            id: "r-pf".into(),
            project_id: Some("p-pf".into()),
            canonical_name: "report_R07.pdf".into(),
            category: "doc".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 1,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "v-pf-existing".into(),
            resource_id: "r-pf".into(),
            parent_version_id: None,
            version_label: None, // No explicit version label; filename carries R07.pdf
            content_sha256: digest(b"old-content"),
            byte_len: 11,
            artifact_version_ref: None,
            created_at: 2,
        })
        .unwrap();

    // Search "R07" must match report_R07.pdf cleanly.
    let r07_hits = files
        .search_resources(&ResourceSearchQuery {
            query: "R07".into(),
            authorized_projects: vec!["p-pf".into()],
            limit: 10,
        })
        .unwrap();
    assert_eq!(r07_hits.hits.len(), 1);
    assert_eq!(r07_hits.hits[0].version.id, "v-pf-existing");

    // Fast-move with existing version_id & different digest must leave source untouched!
    let mv_src = unsorted.join("diff_digest.bin");
    let mv_dst = archive.join("diff_digest.bin");
    std::fs::write(&mv_src, b"new-diff-bytes").unwrap();
    let err_digest = files
        .fast_move_archive_file(&FastMoveArchiveRequest {
            action_id: "act-pf-diff".into(),
            batch_id: "b-pf".into(),
            intake_item_id: None,
            managed_unsorted_root: Some(unsorted.clone()),
            source_path: mv_src.clone(),
            target_path: mv_dst.clone(),
            project_id: Some("p-pf".into()),
            resource_id: "r-pf".into(),
            version_id: "v-pf-existing".into(),
            replica_id: "rep-pf-diff".into(),
            decision_id: "dec-pf-diff".into(),
            canonical_name: "report_R07.pdf".into(),
            category: "doc".into(),
            sensitivity: SensitivityClass::LocalStandard,
            parent_version_id: None,
            version_label: None,
            artifact_version_ref: None,
            timestamp: 5,
        })
        .err();
    assert_eq!(err_digest, Some(IntakeError::Conflict));
    assert!(
        mv_src.exists(),
        "source must remain untouched after preflight rejection"
    );
    assert!(!mv_dst.exists());

    // Fast-move with missing parent_version_id must fail BEFORE moving source!
    let err_parent = files
        .fast_move_archive_file(&FastMoveArchiveRequest {
            action_id: "act-pf-parent".into(),
            batch_id: "b-pf".into(),
            intake_item_id: None,
            managed_unsorted_root: Some(unsorted.clone()),
            source_path: mv_src.clone(),
            target_path: mv_dst.clone(),
            project_id: Some("p-pf".into()),
            resource_id: "r-pf".into(),
            version_id: "v-pf-new".into(),
            replica_id: "rep-pf-new".into(),
            decision_id: "dec-pf-new".into(),
            canonical_name: "report_R07.pdf".into(),
            category: "doc".into(),
            sensitivity: SensitivityClass::LocalStandard,
            parent_version_id: Some("missing-parent".into()),
            version_label: None,
            artifact_version_ref: None,
            timestamp: 6,
        })
        .err();
    assert_eq!(err_parent, Some(IntakeError::NotFound));
    assert!(mv_src.exists());
    assert!(!mv_dst.exists());

    // 2. Copy-undo leaves archived local copy intact -> retained occupancy still counted in compute_disk_usage.
    let cp_src = tmp.path().join("ext_keep.bin");
    let cp_dst = archive.join("archived_keep.bin");
    let cp_bytes = b"physical-retained-bytes-12345";
    std::fs::write(&cp_src, cp_bytes).unwrap();
    files
        .copy_archive_file(
            &CopyArchiveRequest {
                action_id: "act-cp-keep".into(),
                batch_id: "b-cpk".into(),
                intake_item_id: None,
                source_path: cp_src,
                staging_dir: staging.clone(),
                target_path: cp_dst,
                project_id: Some("p-pf".into()),
                resource_id: "r-cpk".into(),
                version_id: "v-cpk".into(),
                replica_id: "rep-cpk".into(),
                decision_id: "dec-cpk".into(),
                canonical_name: "ext_keep.bin".into(),
                category: "other".into(),
                sensitivity: SensitivityClass::LocalStandard,
                parent_version_id: None,
                version_label: None,
                artifact_version_ref: None,
                timestamp: 10,
                available_space_override: None,
            },
            None,
            |_| {},
        )
        .unwrap();
    files
        .undo_archive_action(&UndoArchiveRequest {
            undo_action_id: "undo-cpk".into(),
            batch_id: "b-ucpk".into(),
            target_action_id: "act-cp-keep".into(),
            decision_id: "dec-ucpk".into(),
            return_pending_decision_id: None,
            restore_to_alternate_path: None,
            timestamp: 11,
        })
        .unwrap();
    let usage = files.compute_disk_usage(&staging, 0).unwrap();
    assert_eq!(usage.verified_archive_bytes, cp_bytes.len() as u64);
}
