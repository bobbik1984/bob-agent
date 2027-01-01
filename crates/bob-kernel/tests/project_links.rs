use bob_kernel::app::LocalApp;
#[test]
fn links_preserve_source_identity_and_cas_across_reopen() {
 let dir=tempfile::tempdir().unwrap();let path=dir.path().join("app.sqlite");
 let mut app=LocalApp::open(&path).unwrap();app.create_project("p","Shared",1).unwrap();
 app.set_project_session_link("device-a","dsh","same",Some("p"),0,2).unwrap();
 app.set_project_session_link("device-b","claude","same",Some("p"),0,3).unwrap();
 assert!(app.set_project_session_link("device-a","dsh","same",None,0,4).is_err());
 assert!(app.set_project_session_link("device-c","dsh","s",Some("missing"),0,4).is_err());
 drop(app);let mut app=LocalApp::open(&path).unwrap();
 assert_eq!(app.project_session_links().unwrap()["links"].as_array().unwrap().len(),2);
 let links=app.set_project_session_link("device-a","dsh","same",None,1,5).unwrap();
 assert_eq!(links["links"][0]["version"],2);assert!(links["links"][0]["project_id"].is_null());
 assert_eq!(links["links"][1]["project_id"],"p");
}


#[test]
fn scoped_and_owner_writers_share_cas_and_source_project_guard() {
    use bob_kernel::project_links::ProjectLinkAuthority;
    let d=tempfile::tempdir().unwrap(); let mut app=LocalApp::open(&d.path().join("kernel.sqlite")).unwrap();
    for id in ["p","private"] {app.create_project(id,id,1).unwrap();}
    let projects=vec!["p".to_string()];
    let sessions=vec![("node".to_string(),"dsh".to_string(),"s".to_string())];
    let scope=||ProjectLinkAuthority::Scoped{organize:true,projects:&projects,sessions:&sessions};
    app.set_project_session_link_authorized(scope(),"node","dsh","s",Some("p"),0,2).unwrap();
    // A normal owner write advances the very same version; the bot cannot overwrite it.
    app.set_project_session_link("node","dsh","s",Some("private"),1,3).unwrap();
    assert!(app.set_project_session_link_authorized(scope(),"node","dsh","s",Some("p"),1,4).is_err());
    assert!(app.set_project_session_link_authorized(scope(),"node","dsh","s",Some("p"),2,4).is_err());
    let rows=app.project_session_links().unwrap();assert_eq!(rows["links"][0]["project_id"],"private");
    assert_eq!(rows["links"][0]["version"],2);
}

#[test]
fn scoped_kernel_entry_denies_without_transport_checks() {
    use bob_kernel::project_links::ProjectLinkAuthority;
    let d=tempfile::tempdir().unwrap(); let mut app=LocalApp::open(&d.path().join("kernel.sqlite")).unwrap();
    app.create_project("p","P",1).unwrap();let projects=vec!["p".to_string()];
    let sessions=vec![("n".into(),"dsh".into(),"s".into())];
    let ro=ProjectLinkAuthority::Scoped{organize:false,projects:&projects,sessions:&sessions};
    assert!(app.set_project_session_link_authorized(ro,"n","dsh","s",Some("p"),0,2).is_err());
    let scope=||ProjectLinkAuthority::Scoped{organize:true,projects:&projects,sessions:&sessions};
    assert!(app.set_project_session_link_authorized(scope(),"n","dsh","other",Some("p"),0,2).is_err());
    assert!(app.set_project_session_link_authorized(scope(),"n","dsh","s",None,0,2).is_err());
    assert!(app.set_project_session_link_authorized(scope(),"n","dsh","s",Some("p"),i64::MAX,2).is_err());
    assert_eq!(app.project_session_links().unwrap()["links"].as_array().unwrap().len(),0);
}

#[test]
fn archived_project_tombstone_syncs_and_suppresses_stale_active_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut hub = LocalApp::open(&dir.path().join("hub.sqlite")).unwrap();
    let mut phone = LocalApp::open(&dir.path().join("phone.sqlite")).unwrap();

    hub.create_project("junk", "Junk", 10).unwrap();
    phone.create_project("junk", "Junk", 10).unwrap();

    hub.upsert_formal_project("junk", "Junk", "archived", 10, 20)
        .unwrap();
    assert!(hub.catalog_snapshot().unwrap().projects.is_empty());

    // Phone pushing its older active copy (version 1) must not resurrect the archived row on Hub.
    let phone_payload = phone.export_projects_and_links().unwrap();
    hub.merge_projects_and_links(&phone_payload, 30).unwrap();
    assert!(hub.catalog_snapshot().unwrap().projects.is_empty());

    // Hub exporting archived tombstone (version 2) archives the stale active copy on Phone.
    let hub_payload = hub.export_projects_and_links().unwrap();
    phone.merge_projects_and_links(&hub_payload, 30).unwrap();
    assert!(phone.catalog_snapshot().unwrap().projects.is_empty());
}

#[test]
fn test_archive_sentinel_links_persist_and_sync_without_polluting_catalog_snapshot() {
    use bob_kernel::project_links::TEST_ARCHIVE_PROJECT_ID;
    let dir = tempfile::tempdir().unwrap();
    let mut hub = LocalApp::open(&dir.path().join("hub.sqlite")).unwrap();
    let mut phone = LocalApp::open(&dir.path().join("phone.sqlite")).unwrap();

    let links = hub
        .set_project_session_link("n1", "codex", "codex:1", Some(TEST_ARCHIVE_PROJECT_ID), 0, 10)
        .unwrap();
    assert_eq!(links["links"][0]["project_id"], TEST_ARCHIVE_PROJECT_ID);
    assert!(hub.catalog_snapshot().unwrap().projects.is_empty());

    let hub_payload = hub.export_projects_and_links().unwrap();
    phone.merge_projects_and_links(&hub_payload, 20).unwrap();
    let phone_links = phone.project_session_links().unwrap();
    assert_eq!(phone_links["links"][0]["project_id"], TEST_ARCHIVE_PROJECT_ID);
    assert!(phone.catalog_snapshot().unwrap().projects.is_empty());
}

#[test]
fn project_rename_archive_delete_and_merge_preserve_sessions_and_sync_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let mut hub = LocalApp::open(&dir.path().join("hub.sqlite")).unwrap();
    let mut phone = LocalApp::open(&dir.path().join("phone.sqlite")).unwrap();

    hub.create_project("p1", "Urban Commons", 10).unwrap();
    hub.create_project("p2", "urban commons dup", 11).unwrap();
    hub.create_conversation("c1", Some("p1"), "Main chat", 12).unwrap();
    hub.create_conversation("c2", Some("p2"), "Dup chat", 13).unwrap();
    hub.set_project_session_link("vps3", "codex", "codex:s1", Some("p1"), 0, 14)
        .unwrap();
    hub.set_project_session_link("vps3", "codex", "codex:s2", Some("p2"), 0, 15)
        .unwrap();
    hub.upsert_note("n-p2", Some("p2"), None, "P2 Note", "secret terms", &[], 16)
        .unwrap();

    // Case-insensitive title lookup (version is 2 after create_project + create_conversation)
    let found = hub.find_active_project_by_title("  urban commons ").unwrap();
    assert_eq!(found.as_ref().map(|p| p.id.as_str()), Some("p1"));
    assert_eq!(found.as_ref().map(|p| p.version), Some(2));

    // CAS mismatch rejected on stale expected_version
    assert!(hub.rename_project("p1", "Bad", Some(99), 19).is_err());

    // Rename with CAS
    let renamed = hub.rename_project("p1", "Urban Commons HQ", Some(2), 20).unwrap();
    assert_eq!(renamed.title, "Urban Commons HQ");
    assert_eq!(renamed.version, 3);

    // Formal registry sync must NOT overwrite user-renamed project
    hub.upsert_formal_project("p1", "Urban Commons", "active", 10, 21)
        .unwrap();
    assert_eq!(
        hub.catalog_snapshot().unwrap().projects.iter().find(|p| p.id == "p1").unwrap().title,
        "Urban Commons HQ"
    );

    // Merge p2 (v2) -> p1 (v3) moves conversations, remote links, and notes cleanly, and tombstones p2
    let merged = hub.merge_projects("p2", "p1", Some(2), Some(3), 30).unwrap();
    assert_eq!(merged.id, "p1");
    assert_eq!(merged.conversation_count, 2);
    let snap = hub.catalog_snapshot().unwrap();
    assert_eq!(snap.projects.len(), 1);
    assert_eq!(snap.projects[0].id, "p1");
    // Merged p2 must NOT appear in restorable archived list and cannot be restored or resurrected
    assert!(hub.list_archived_projects().unwrap().is_empty());
    assert!(hub.set_project_archived("p2", false, None, 31).is_err());
    hub.upsert_formal_project("p2", "urban commons dup", "active", 32, 32)
        .unwrap();
    assert_eq!(hub.catalog_snapshot().unwrap().projects.len(), 1);

    let links = hub.project_session_links().unwrap();
    let linked_pids: Vec<_> = links["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["project_id"].as_str())
        .collect();
    assert_eq!(linked_pids, vec![Some("p1"), Some("p1")]);

    // Sync to phone reflects merge AND note project_id transfer
    let payload = hub.export_projects_and_links().unwrap();
    phone.merge_projects_and_links(&payload, 35).unwrap();
    assert_eq!(phone.catalog_snapshot().unwrap().projects.len(), 1);

    // Archive and restore (user-archived projects ARE restorable)
    let p1_ver = hub.catalog_snapshot().unwrap().projects[0].version;
    hub.set_project_archived("p1", true, Some(p1_ver), 40).unwrap();
    assert!(hub.catalog_snapshot().unwrap().projects.is_empty());
    let archived = hub.list_archived_projects().unwrap();
    assert!(archived.iter().any(|p| p.id == "p1"));
    let p1_arch_ver = archived.iter().find(|p| p.id == "p1").unwrap().version;
    hub.set_project_archived("p1", false, Some(p1_arch_ver), 45).unwrap();
    assert_eq!(hub.catalog_snapshot().unwrap().projects.len(), 1);

    // Delete unlinks conversations & links, keeps project-scoped note quarantined (NOT global!), and tombstones p1
    let p1_del_ver = hub.catalog_snapshot().unwrap().projects[0].version;
    hub.delete_project("p1", Some(p1_del_ver), 50).unwrap();
    let after_del = hub.catalog_snapshot().unwrap();
    assert!(after_del.projects.is_empty());
    assert!(hub.list_archived_projects().unwrap().is_empty());
    assert!(hub.set_project_archived("p1", false, None, 51).is_err());
    assert!(after_del.conversations.iter().any(|c| c.id == "c1" && c.project_id.is_none()));
    assert!(after_del.conversations.iter().any(|c| c.id == "c2" && c.project_id.is_none()));
    let del_links = hub.project_session_links().unwrap();
    assert!(del_links["links"].as_array().unwrap().iter().all(|l| l["project_id"].is_null()));
    // Note remains bound to tombstoned project p1 (never broadened to NULL/global)
    let notes = hub.list_notes(None).unwrap();
    assert!(notes.iter().any(|n| n.id == "n-p2" && n.project_id.as_deref() == Some("p1")));

    // Auto-link helper returns true when linking unlinked, and false when already bound to another project
    hub.create_project("p3", "Fresh", 60).unwrap();
    hub.create_project("p4", "Other", 60).unwrap();
    assert_eq!(
        hub.link_remote_session_to_project_if_unlinked("vps3", "codex", "codex:new", "p3", 61)
            .unwrap(),
        true
    );
    assert_eq!(
        hub.link_remote_session_to_project_if_unlinked("vps3", "codex", "codex:new", "p4", 62)
            .unwrap(),
        false
    );
}
