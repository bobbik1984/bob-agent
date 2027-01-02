use bob_kernel::app::LocalApp;

#[test]
fn schedule_edit_preserves_identity_reopens_and_rejects_stale_version() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("schedule.db");
    let mut app = LocalApp::open(&db).unwrap();
    let first = app.create_schedule_item_with_kind("event",None,None,"Initial","event",1000,Some(2000),Some(500),"Initial notes",100).unwrap();
    let edited = app.edit_schedule_item("event", first.version,"Edited",3000,"New notes",200).unwrap();
    assert_eq!(edited.id, first.id);
    assert_eq!(edited.version, first.version + 1);
    assert_eq!(edited.end_at, Some(4000));
    assert_eq!(edited.reminder_at, Some(2500));
    assert_eq!(edited.status, first.status);
    assert!(app.edit_schedule_item("event", first.version,"Stale",5000,"Lost",300).is_err());
    assert!(app.edit_schedule_item("event", edited.version," ",5000,"Lost",300).is_err());
    drop(app);
    let app = LocalApp::open(&db).unwrap();
    let row = app.list_schedule_items().unwrap().into_iter().find(|x|x.id=="event").unwrap();
    assert_eq!(row.title,"Edited");
    assert_eq!(row.notes,"New notes");
    assert_eq!(row.start_at,3000);
    assert_eq!(row.version,edited.version);
}

#[test]
fn upsert_ticket_updates_existing_schedule_end_time_and_skips_date_only_events() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ticket_schedule.db");
    let mut app = LocalApp::open(&db).unwrap();
    let meta = serde_json::json!({
        "category": "flight",
        "number": "ZH9108",
        "origin": "北京首都 (PEK)",
        "destination": "深圳宝安 (SZX)"
    });
    // Initial ticket with start only (no end time yet)
    let (_n1, s1) = app
        .upsert_ticket("ticket-1", "ZH9108 PEK - SZX", "flight", &meta, Some(10_000), None, "ZH9108", 100)
        .unwrap();
    let s1 = s1.expect("timed ticket should create schedule");
    assert_eq!(s1.id, "sched-ticket-1");
    assert_eq!(s1.start_at, 10_000);
    assert_eq!(s1.end_at, None);

    // User edits ticket to include full 3.5-hour flight interval -> schedule must update BOTH start_at and end_at
    let (_n2, s2) = app
        .upsert_ticket(
            "ticket-1",
            "ZH9108 北京首都 - 深圳宝安",
            "flight",
            &meta,
            Some(18_300),
            Some(30_900),
            "ZH9108 · 18E",
            200,
        )
        .unwrap();
    let s2 = s2.expect("edited timed ticket should update schedule");
    assert_eq!(s2.id, "sched-ticket-1");
    assert_eq!(s2.version, s1.version + 1);
    assert_eq!(s2.start_at, 18_300);
    assert_eq!(s2.end_at, Some(30_900));

    // Date-only boarding pass scan (start_at_ms = None) -> saves ticket note without fabricating a timed schedule block
    let (_n3, s3) = app
        .upsert_ticket("ticket-date-only", "CA183 PEK - SHA", "flight", &meta, None, None, "CA183", 300)
        .unwrap();
    assert!(s3.is_none());
    let all_scheds = app.list_schedule_items().unwrap();
    assert_eq!(all_scheds.len(), 1);
    assert_eq!(all_scheds[0].end_at, Some(30_900));
}
