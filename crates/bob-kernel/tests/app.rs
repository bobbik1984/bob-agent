use bob_kernel::app::LocalApp;
#[test]
fn command_facade_keeps_identity_history_and_receipt_after_restart() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("app.sqlite");
    let mut app = LocalApp::open(&p).unwrap();
    let session = app.default_session().unwrap();
    let receipt = app
        .accept("request", "message", &session, "hello".into(), 1)
        .unwrap();
    assert_eq!(
        receipt,
        app.accept("request", "message", &session, "hello".into(), 2)
            .unwrap()
    );
    assert_eq!(app.prewarm(), "provider_unconfigured");
    drop(app);
    let app = LocalApp::open(&p).unwrap();
    assert_eq!(app.default_session().unwrap(), session);
    let history = app.history(&session).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].content, "hello");
    assert_eq!(history[0].send_state, "local_saved");
}
#[test]
fn invalid_commands_do_not_save_or_clear_existing_history() {
    let d = tempfile::tempdir().unwrap();
    let mut app = LocalApp::open(&d.path().join("app.sqlite")).unwrap();
    let session = app.default_session().unwrap();
    assert!(app.accept("r", "m", "wrong", "text".into(), 1).is_err());
    assert!(app.history("wrong").is_err());
    assert!(app.accept("r", "m", &session, " ".into(), 1).is_err());
    assert!(app
        .accept("r", "m", &session, "x".repeat(256 * 1024 + 1), 1)
        .is_err());
    assert_eq!(app.history(&session).unwrap().len(), 0);
    app.accept("r", "m", &session, "one".into(), 1).unwrap();
    assert!(app.accept("r", "m", &session, "two".into(), 2).is_err());
    assert_eq!(app.history(&session).unwrap()[0].content, "one");
}

#[test]
fn readiness_reports_disk_counts_without_implying_execution() {
    let d = tempfile::tempdir().unwrap(); let p=d.path().join("app.sqlite");
    let mut app=LocalApp::open(&p).unwrap(); let session=app.default_session().unwrap();
    assert_eq!(app.readiness().unwrap().saved_messages,0);
    app.accept("status-r","status-m",&session,"saved only".into(),1).unwrap();
    drop(app); let app=LocalApp::open(&p).unwrap(); let status=app.readiness().unwrap();
    assert_eq!(status.saved_messages,1); assert_eq!(status.pending_messages,1);
    assert_eq!(status.mode,"local_only"); assert!(!status.execution_available);
}

#[test]
fn captured_real_cli_reply_is_atomic_idempotent_and_restored_without_fake_delivery() {
    let d=tempfile::tempdir().unwrap();let path=d.path().join("app.sqlite");
    let mut app=LocalApp::open(&path).unwrap();let session=app.default_session().unwrap();
    let events=include_str!("fixtures/codex-reply-probe.jsonl");
    assert!(app.record_cli_probe("missing",events,Some(0),2).is_err());
    app.accept("probe","source",&session,"approved independent CLI probe".into(),1).unwrap();
    assert!(app.record_cli_probe("probe",events,Some(1),2).is_err());
    assert_eq!(app.history(&session).unwrap().len(),1);
    let reply=app.record_cli_probe("probe",events,Some(0),2).unwrap();
    assert_eq!(app.record_cli_probe("probe",events,Some(0),3).unwrap(),reply);
    assert!(app.record_cli_probe("probe",&events.replace("2+3=5","changed"),Some(0),4).is_err());
    app.accept("second","source2",&session,"another probe".into(),5).unwrap();
    assert!(app.record_cli_probe("second",events,Some(0),6).is_err());
    drop(app);let app=LocalApp::open(&path).unwrap();let h=app.history(&session).unwrap();
    assert_eq!(h.len(),3);assert_eq!(h[1].role,"assistant");
    assert_eq!(h[1].content,"BOB_REPLY_OK 2+3=5");assert_eq!(h[1].reply_to.as_deref(),Some("source"));
    assert_eq!(h[0].send_state,"local_saved");assert!(!app.readiness().unwrap().execution_available);
}

#[test]
fn conversation_rename_preserves_project_and_history() {
    let d = tempfile::tempdir().unwrap();
    let mut app = LocalApp::open(&d.path().join("app.sqlite")).unwrap();
    app.create_project("proj-rename", "Original Project", 1).unwrap();
    app.create_conversation("conv-r1", Some("proj-rename"), "Old Title", 2).unwrap();
    app.accept("req-r1", "msg-r1", "conv-r1", "keep history".into(), 3).unwrap();

    let snap = app.rename_conversation("conv-r1", "  New Clear Name  ", 4).unwrap();
    let renamed = snap.conversations.iter().find(|c| c.id == "conv-r1").unwrap();
    assert_eq!(renamed.title, "New Clear Name");
    assert_eq!(renamed.project_id.as_deref(), Some("proj-rename"));
    assert_eq!(renamed.message_count, 1);
    assert_eq!(app.history("conv-r1").unwrap().len(), 1);
    assert!(app.rename_conversation("conv-r1", "   ", 5).is_err());
    assert!(app.rename_conversation("assistant:local", "Cannot Rename Assistant", 5).is_err());
    assert!(app.rename_conversation("missing-conv", "No Such Conv", 5).is_err());
}

#[test]
fn move_conversation_to_project_updates_assignment_and_guards_assistant() {
    let d = tempfile::tempdir().unwrap();
    let mut app = LocalApp::open(&d.path().join("app.sqlite")).unwrap();
    app.create_project("proj-a", "Project A", 1).unwrap();
    app.create_project("proj-b", "Project B", 2).unwrap();
    app.upsert_formal_project("proj-arch", "Archived Project", "archived", 2, 2).unwrap();
    app.create_conversation("conv-m1", Some("proj-a"), "Movable Session", 3).unwrap();
    app.accept("req-m1", "msg-m1", "conv-m1", "preserve history".into(), 4).unwrap();
    app.assistant_conversation(5).unwrap();

    let snap = app.move_conversation_to_project("conv-m1", Some("proj-b"), 6).unwrap();
    let moved = snap.conversations.iter().find(|c| c.id == "conv-m1").unwrap();
    assert_eq!(moved.project_id.as_deref(), Some("proj-b"));
    assert_eq!(moved.project_title.as_deref(), Some("Project B"));
    assert_eq!(moved.message_count, 1);
    assert_eq!(app.history("conv-m1").unwrap().len(), 1);

    let snap_unassigned = app.move_conversation_to_project("conv-m1", None, 7).unwrap();
    let unassigned = snap_unassigned.conversations.iter().find(|c| c.id == "conv-m1").unwrap();
    assert_eq!(unassigned.project_id, None);
    assert_eq!(unassigned.project_title, None);

    assert!(app.move_conversation_to_project("assistant:local", Some("proj-a"), 8).is_err());
    assert!(app.move_conversation_to_project("missing-conv", Some("proj-a"), 8).is_err());
    assert!(app.move_conversation_to_project("conv-m1", Some("missing-proj"), 8).is_err());
    assert!(app.move_conversation_to_project("conv-m1", Some("proj-arch"), 8).is_err());
    assert!(app.move_conversation_to_project("conv-m1", Some(""), 8).is_err());
    assert!(app.move_conversation_to_project("conv-m1", Some("local-project:x"), 8).is_err());
    assert!(app.move_conversation_to_project("conv-m1", Some("direct-project:x"), 8).is_err());
}
