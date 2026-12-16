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
