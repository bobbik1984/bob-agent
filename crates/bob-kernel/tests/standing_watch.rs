use bob_kernel::{
    app::LocalApp,
    file_intake::{
        IntakeError, IntakeItem, MissingDayGap, NewResource, NewResourceVersion, NewStandingWatch,
        ProjectChoice, ResourceSearchQuery, SensitivityClass, WatchScanStatus, WatchState,
        DEFAULT_MAX_DEPTH, DEFAULT_MAX_FILES_PER_SCAN, WATCH_ACTION_NEW, WATCH_ACTION_UPDATED,
        WATCH_ACTION_VERIFIED_UNCHANGED,
    },
    outbox::digest,
};
use rusqlite::Connection;
use std::path::PathBuf;

fn new_watch(id: &str, root_path: PathBuf, project_id: Option<&str>) -> NewStandingWatch {
    NewStandingWatch {
        id: id.into(),
        root_path,
        project_id: project_id.map(Into::into),
        purpose: "daily_project_folder_intake".into(),
        allow_cloud_llm: false,
        max_depth: DEFAULT_MAX_DEPTH,
        max_files_per_scan: DEFAULT_MAX_FILES_PER_SCAN,
        expires_at: None,
        created_at: 1_000,
    }
}

#[test]
fn rejects_sync_roots_and_overly_broad_root_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    std::fs::create_dir_all(&private_dir).unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();

    // 1. Cloud sync roots & nested subdirectories must be rejected fail-closed.
    for sync_name in [
        "OneDrive",
        "OneDrive - Personal",
        "Google Drive",
        "My Drive",
        "Dropbox",
        "iCloudDrive",
        "Syncthing",
    ] {
        let sync_dir = tmp.path().join(sync_name).join("project_a");
        std::fs::create_dir_all(&sync_dir).unwrap();
        let err = files
            .register_standing_watch(&new_watch(
                &format!("w-sync-{sync_name}"),
                sync_dir,
                Some("proj-sync"),
            ))
            .err();
        assert_eq!(
            err,
            Some(IntakeError::SyncedOrCloudDirectory),
            "expected sync root rejection for {sync_name}"
        );
    }

    // 2. Folder containing a sync marker (.stfolder) must also be rejected.
    let marker_parent = tmp.path().join("syncthing_like");
    let marker_child = marker_parent.join("work");
    std::fs::create_dir_all(marker_parent.join(".stfolder")).unwrap();
    std::fs::create_dir_all(&marker_child).unwrap();
    assert_eq!(
        files
            .register_standing_watch(&new_watch("w-marker", marker_child, None))
            .err(),
        Some(IntakeError::SyncedOrCloudDirectory)
    );

    // 3. Overly broad filesystem roots must be rejected.
    #[cfg(windows)]
    let broad_roots: Vec<PathBuf> = vec![PathBuf::from(r"C:\"), PathBuf::from(r"C:\Users")];
    #[cfg(not(windows))]
    let broad_roots: Vec<PathBuf> = vec![PathBuf::from("/"), PathBuf::from("/home")];

    for (idx, root) in broad_roots.into_iter().enumerate() {
        if root.exists() {
            assert_eq!(
                files
                    .register_standing_watch(&new_watch(&format!("w-broad-{idx}"), root, None))
                    .err(),
                Some(IntakeError::Invalid)
            );
        }
    }

    // 4. Home root itself must be rejected.
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let home_path = PathBuf::from(home);
        if home_path.is_dir() {
            assert_eq!(
                files
                    .register_standing_watch(&new_watch("w-home", home_path, None))
                    .err(),
                Some(IntakeError::Invalid)
            );
        }
    }

    // 5. Relative paths, missing directories, and regular files are rejected.
    assert_eq!(
        files
            .register_standing_watch(&new_watch("w-rel", PathBuf::from("relative/dir"), None))
            .err(),
        Some(IntakeError::Invalid)
    );
    assert_eq!(
        files
            .register_standing_watch(&new_watch(
                "w-missing",
                tmp.path().join("does_not_exist"),
                None,
            ))
            .err(),
        Some(IntakeError::NotFound)
    );
    let plain_file = tmp.path().join("not_a_dir.txt");
    std::fs::write(&plain_file, b"hello").unwrap();
    assert_eq!(
        files
            .register_standing_watch(&new_watch("w-file", plain_file, None))
            .err(),
        Some(IntakeError::Invalid)
    );

    // 6. Valid local directory succeeds and rejects duplicate watch on same root.
    let ok_dir = tmp.path().join("valid_local_project");
    std::fs::create_dir_all(&ok_dir).unwrap();
    let created = files
        .register_standing_watch(&new_watch("w-ok-1", ok_dir.clone(), Some("proj-a")))
        .unwrap();
    assert_eq!(created.state, WatchState::Active);
    assert!(!created.allow_cloud_llm);
    assert_eq!(
        files
            .register_standing_watch(&new_watch("w-ok-2", ok_dir, Some("proj-a")))
            .err(),
        Some(IntakeError::Conflict)
    );
}

#[test]
fn incremental_scan_creates_v1_is_idempotent_and_versions_modifications_immutably() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    let watch_dir = tmp.path().join("site_docs");
    std::fs::create_dir_all(&private_dir).unwrap();
    std::fs::create_dir_all(watch_dir.join("sub")).unwrap();
    std::fs::create_dir_all(watch_dir.join(".hidden_dir")).unwrap();
    std::fs::create_dir_all(watch_dir.join("d1/d2/d3")).unwrap();

    let spec_path = watch_dir.join("spec.pdf");
    let nested_path = watch_dir.join("sub").join("plan.dwg");
    std::fs::write(&spec_path, b"spec-version-1-bytes").unwrap();
    std::fs::write(&nested_path, b"cad-version-1-bytes").unwrap();

    // Hidden dotfiles/dirs and temporary lock files must be skipped.
    std::fs::write(watch_dir.join(".env"), b"SECRET=1").unwrap();
    std::fs::write(watch_dir.join(".hidden_dir").join("secret.txt"), b"hidden").unwrap();
    std::fs::write(watch_dir.join("~$spec.docx"), b"office-lock").unwrap();
    std::fs::write(watch_dir.join("draft.tmp"), b"temp").unwrap();
    std::fs::write(watch_dir.join("upload.part"), b"partial").unwrap();
    // Beyond max_depth = 1 (d1=1, d2=2 -> skipped).
    std::fs::write(watch_dir.join("d1/d2/d3/too_deep.txt"), b"deep").unwrap();

    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();

    let mut req = new_watch("watch-inc", watch_dir.clone(), Some("proj-north"));
    req.max_depth = 1;
    let watch = files.register_standing_watch(&req).unwrap();
    assert_eq!(watch.state, WatchState::Active);
    assert!(!watch.allow_cloud_llm);

    // First scan -> discovers 2 regular files (V1).
    let run1 = files
        .scan_standing_watch("watch-inc", 10_000, "2026-12-27")
        .unwrap();
    assert_eq!(run1.status, WatchScanStatus::Succeeded);
    assert_eq!(run1.seen_count, 2);
    assert_eq!(run1.new_count, 2);
    assert_eq!(run1.updated_count, 0);
    assert!(run1.skipped_count >= 6);

    let report1 = files
        .watch_coverage_report("watch-inc", &["2026-12-27".into()])
        .unwrap();
    assert_eq!(report1.items_observed.len(), 2);
    let spec_item = report1
        .items_observed
        .iter()
        .find(|i| i.rel_path == "spec.pdf")
        .unwrap();
    let v1_id = spec_item.version_id.clone();
    let spec_res_id = spec_item.resource_id.clone();
    assert_eq!(spec_item.content_sha256, digest(b"spec-version-1-bytes"));

    let res = files.get_resource(&spec_res_id).unwrap().unwrap();
    assert_eq!(res.sensitivity, SensitivityClass::LocalStandard);
    assert_eq!(res.project_id.as_deref(), Some("proj-north"));
    let vers_after_1 = files.list_versions_for_resource(&spec_res_id).unwrap();
    assert_eq!(vers_after_1.len(), 1);
    assert_eq!(vers_after_1[0].id, v1_id);
    assert_eq!(vers_after_1[0].version_label.as_deref(), Some("V1"));
    assert_eq!(vers_after_1[0].parent_version_id, None);

    // Second scan with no changes -> strictly idempotent, 0 new versions.
    let run2 = files
        .scan_standing_watch("watch-inc", 20_000, "2026-12-28")
        .unwrap();
    assert_eq!(run2.status, WatchScanStatus::Succeeded);
    assert_eq!(run2.seen_count, 2);
    assert_eq!(run2.new_count, 0);
    assert_eq!(run2.updated_count, 0);
    assert_eq!(files.list_versions_for_resource(&spec_res_id).unwrap().len(), 1);

    // Third scan after modifying spec.pdf -> creates immutable V2 linked to parent V1.
    std::fs::write(&spec_path, b"spec-version-2-updated-payload").unwrap();
    let run3 = files
        .scan_standing_watch("watch-inc", 30_000, "2026-12-29")
        .unwrap();
    assert_eq!(run3.status, WatchScanStatus::Succeeded);
    assert_eq!(run3.seen_count, 2);
    assert_eq!(run3.new_count, 0);
    assert_eq!(run3.updated_count, 1);

    let vers_after_3 = files.list_versions_for_resource(&spec_res_id).unwrap();
    assert_eq!(vers_after_3.len(), 2);
    assert_eq!(vers_after_3[0].id, v1_id);
    assert_eq!(
        vers_after_3[0].content_sha256,
        digest(b"spec-version-1-bytes")
    );
    assert_eq!(vers_after_3[1].parent_version_id.as_deref(), Some(v1_id.as_str()));
    assert_eq!(vers_after_3[1].version_label.as_deref(), Some("V2"));
    assert_eq!(
        vers_after_3[1].content_sha256,
        digest(b"spec-version-2-updated-payload")
    );

    // Verify max_files_per_scan cap yields Partial status.
    let capped_dir = tmp.path().join("capped_dir");
    std::fs::create_dir_all(&capped_dir).unwrap();
    std::fs::write(capped_dir.join("a.txt"), b"a").unwrap();
    std::fs::write(capped_dir.join("b.txt"), b"b").unwrap();
    let mut cap_req = new_watch("watch-cap", capped_dir, None);
    cap_req.max_files_per_scan = 1;
    files.register_standing_watch(&cap_req).unwrap();
    let cap_run = files
        .scan_standing_watch("watch-cap", 40_000, "2026-12-29")
        .unwrap();
    assert_eq!(cap_run.status, WatchScanStatus::Partial);
    assert_eq!(cap_run.seen_count, 1);
    assert_eq!(cap_run.new_count, 1);
    assert_eq!(cap_run.skipped_count, 1);
    assert_eq!(
        cap_run.error_reason.as_deref(),
        Some("max_files_per_scan_reached")
    );
}

#[test]
fn coverage_report_reports_observed_items_covered_days_and_honest_missing_day_reasons() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    let watch_dir = tmp.path().join("weekly_drop");
    std::fs::create_dir_all(&private_dir).unwrap();
    std::fs::create_dir_all(&watch_dir).unwrap();

    let alpha_path = watch_dir.join("alpha.md");
    std::fs::write(&alpha_path, b"day1-alpha").unwrap();

    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();
    files
        .register_standing_watch(&new_watch("w-cov", watch_dir.clone(), Some("proj-cov")))
        .unwrap();

    // Day 1: active scan discovers alpha.md (V1).
    let d1 = files
        .scan_standing_watch("w-cov", 10_000, "2026-12-25")
        .unwrap();
    assert_eq!(d1.status, WatchScanStatus::Succeeded);

    // Day 2: paused -> scan records skipped_paused without reading directory.
    files.pause_watch("w-cov", 15_000).unwrap();
    std::fs::write(watch_dir.join("added_while_paused.txt"), b"paused-content").unwrap();
    let d2 = files
        .scan_standing_watch("w-cov", 20_000, "2026-12-26")
        .unwrap();
    assert_eq!(d2.status, WatchScanStatus::SkippedPaused);
    assert_eq!(d2.seen_count, 0);
    assert_eq!(d2.new_count, 0);

    // Day 3: resumed, but NO scan run recorded for 2026-12-27.
    files.resume_watch("w-cov", 25_000).unwrap();

    // Day 4: alpha.md updated + added_while_paused.txt discovered on active scan.
    std::fs::write(&alpha_path, b"day4-alpha-v2").unwrap();
    let d4 = files
        .scan_standing_watch("w-cov", 40_000, "2026-12-28")
        .unwrap();
    assert_eq!(d4.status, WatchScanStatus::Succeeded);
    assert_eq!(d4.new_count, 1);
    assert_eq!(d4.updated_count, 1);

    // Day 5: revoked -> scan records skipped_revoked without reading directory.
    files.revoke_watch("w-cov", 45_000).unwrap();
    let d5 = files
        .scan_standing_watch("w-cov", 50_000, "2026-12-29")
        .unwrap();
    assert_eq!(d5.status, WatchScanStatus::SkippedRevoked);

    let days: Vec<String> = vec![
        "2026-12-25".into(),
        "2026-12-26".into(),
        "2026-12-27".into(),
        "2026-12-28".into(),
        "2026-12-29".into(),
    ];
    let report = files.watch_coverage_report("w-cov", &days).unwrap();
    assert_eq!(report.watch_id, "w-cov");
    assert_eq!(report.state, WatchState::Revoked);
    assert_eq!(report.project_id.as_deref(), Some("proj-cov"));
    assert_eq!(
        report.covered_days,
        vec!["2026-12-25".to_string(), "2026-12-28".to_string()]
    );
    assert_eq!(
        report.missing_days,
        vec![
            MissingDayGap {
                day_key: "2026-12-26".into(),
                reason: "watch_paused".into(),
            },
            MissingDayGap {
                day_key: "2026-12-27".into(),
                reason: "not_scanned_no_run_recorded".into(),
            },
            MissingDayGap {
                day_key: "2026-12-29".into(),
                reason: "watch_revoked".into(),
            },
        ]
    );
    assert_eq!(report.items_observed.len(), 2);
    let alpha_obs = report
        .items_observed
        .iter()
        .find(|i| i.rel_path == "alpha.md")
        .unwrap();
    assert_eq!(alpha_obs.content_sha256, digest(b"day4-alpha-v2"));
    assert!(report
        .blind_spots
        .iter()
        .any(|s| s == "private_comms: default_denied"));
    assert!(report
        .blind_spots
        .iter()
        .any(|s| s.contains("unmonitored_directories")));
    assert!(report
        .blind_spots
        .iter()
        .any(|s| s.contains("symlinks") && s.contains("hidden")));

    // Querying Day 1 alone returns ONLY Day 1's V1 observation of alpha.md.
    let day1_only = files
        .watch_coverage_report("w-cov", &["2026-12-25".into()])
        .unwrap();
    assert_eq!(day1_only.items_observed.len(), 1);
    assert_eq!(day1_only.items_observed[0].rel_path, "alpha.md");
    assert_eq!(
        day1_only.items_observed[0].content_sha256,
        digest(b"day1-alpha")
    );

    // Also verify expired watch and failed scan gap reasons.
    let exp_dir = tmp.path().join("exp_dir");
    std::fs::create_dir_all(&exp_dir).unwrap();
    let mut exp_req = new_watch("w-exp", exp_dir.clone(), None);
    exp_req.expires_at = Some(5_000);
    files.register_standing_watch(&exp_req).unwrap();
    let exp_run = files
        .scan_standing_watch("w-exp", 6_000, "2026-12-29")
        .unwrap();
    assert_eq!(exp_run.status, WatchScanStatus::SkippedExpired);
    let exp_rep = files
        .watch_coverage_report("w-exp", &["2026-12-29".into()])
        .unwrap();
    assert_eq!(
        exp_rep.missing_days,
        vec![MissingDayGap {
            day_key: "2026-12-29".into(),
            reason: "watch_expired".into(),
        }]
    );

    // Failed scan when root directory is removed before scan.
    let vanish_dir = tmp.path().join("vanish_dir");
    std::fs::create_dir_all(&vanish_dir).unwrap();
    files
        .register_standing_watch(&new_watch("w-vanish", vanish_dir.clone(), None))
        .unwrap();
    std::fs::remove_dir(&vanish_dir).unwrap();
    let fail_run = files
        .scan_standing_watch("w-vanish", 7_000, "2026-12-29")
        .unwrap();
    assert_eq!(fail_run.status, WatchScanStatus::Failed);
    let fail_rep = files
        .watch_coverage_report("w-vanish", &["2026-12-29".into()])
        .unwrap();
    assert_eq!(fail_rep.missing_days.len(), 1);
    assert!(fail_rep.missing_days[0].reason.starts_with("scan_failed: "));
}

#[test]
fn revoke_is_permanent_refuses_scan_and_resume_and_keeps_source_files_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    let watch_dir = tmp.path().join("client_files");
    std::fs::create_dir_all(&private_dir).unwrap();
    std::fs::create_dir_all(&watch_dir).unwrap();

    let contract_path = watch_dir.join("contract.pdf");
    std::fs::write(&contract_path, b"important-user-source-file").unwrap();

    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();
    files
        .register_standing_watch(&new_watch("w-rev", watch_dir.clone(), Some("proj-r")))
        .unwrap();

    let r1 = files
        .scan_standing_watch("w-rev", 2_000, "2026-12-28")
        .unwrap();
    assert_eq!(r1.status, WatchScanStatus::Succeeded);
    assert_eq!(r1.new_count, 1);

    // Pause -> source file remains untouched; resume works.
    let paused = files.pause_watch("w-rev", 2_500).unwrap();
    assert_eq!(paused.state, WatchState::Paused);
    assert_eq!(
        std::fs::read(&contract_path).unwrap(),
        b"important-user-source-file"
    );
    let resumed = files.resume_watch("w-rev", 2_600).unwrap();
    assert_eq!(resumed.state, WatchState::Active);

    // Revoke -> permanent for this watch ID.
    let revoked = files.revoke_watch("w-rev", 3_000).unwrap();
    assert_eq!(revoked.state, WatchState::Revoked);

    // Resume and pause on revoked watch MUST fail with InvalidTransition.
    assert_eq!(
        files.resume_watch("w-rev", 3_100).err(),
        Some(IntakeError::InvalidTransition)
    );
    assert_eq!(
        files.pause_watch("w-rev", 3_200).err(),
        Some(IntakeError::InvalidTransition)
    );

    // Add a new file after revocation and attempt scan -> skipped_revoked, never reads dir.
    let after_revoke = watch_dir.join("after_revoke.txt");
    std::fs::write(&after_revoke, b"must-not-be-ingested").unwrap();
    let r2 = files
        .scan_standing_watch("w-rev", 4_000, "2026-12-29")
        .unwrap();
    assert_eq!(r2.status, WatchScanStatus::SkippedRevoked);
    assert_eq!(r2.seen_count, 0);
    assert_eq!(r2.new_count, 0);

    // User source files MUST remain completely intact on disk.
    assert_eq!(
        std::fs::read(&contract_path).unwrap(),
        b"important-user-source-file"
    );
    assert_eq!(
        std::fs::read(&after_revoke).unwrap(),
        b"must-not-be-ingested"
    );
}

#[test]
fn v4_upgrades_cleanly_to_v5_and_never_leaks_watched_metadata_to_kb_fts_or_sync() {
    let tmp = tempfile::tempdir().unwrap();
    let ordinary_db = tmp.path().join("ordinary.db");
    let mut app = LocalApp::open(&ordinary_db).unwrap();
    let ordinary_conn = Connection::open(&ordinary_db).unwrap();

    // Seed public spark for positive control in kb_fts & sync bundle.
    app.create_capture("text", None, "publicControlSpark #publicTag", 1)
        .unwrap();
    app.rebuild_or_sync_kb_index().unwrap();

    // Obtain owner_id via a probe DB.
    let probe_dir = tmp.path().join("probe");
    std::fs::create_dir_all(&probe_dir).unwrap();
    drop(app.open_file_intake(&probe_dir).unwrap());
    let probe_conn = Connection::open(probe_dir.join("file-intake.sqlite3")).unwrap();
    let owner: String = probe_conn
        .query_row(
            "SELECT owner_id FROM intake_schema WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(probe_conn);

    // Construct an authentic v4 file-intake.sqlite3 database.
    let s1 = include_str!("../migrations/file_intake/0001.sql").replace("\r\n", "\n");
    let s2 = include_str!("../migrations/file_intake/0002.sql").replace("\r\n", "\n");
    let s3 = include_str!("../migrations/file_intake/0003.sql").replace("\r\n", "\n");
    let s4 = include_str!("../migrations/file_intake/0004.sql").replace("\r\n", "\n");
    let c1 = digest(s1.as_bytes());
    let c2 = digest(s2.as_bytes());
    let c3 = digest(s3.as_bytes());
    let c4 = digest(s4.as_bytes());
    let v4_chain = digest(format!("v4:{c1}:{c2}:{c3}:{c4}").as_bytes());

    let v4_dir = tmp.path().join("legacy_v4");
    std::fs::create_dir_all(&v4_dir).unwrap();
    let v4_path = v4_dir.join("file-intake.sqlite3");
    let conn = Connection::open(&v4_path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    conn.execute_batch(&s1).unwrap();
    conn.execute(
        "INSERT INTO intake_schema (singleton, owner_id, checksum) VALUES (1, ?1, ?2)",
        rusqlite::params![owner, v4_chain],
    )
    .unwrap();
    conn.execute_batch(&s2).unwrap();
    conn.execute_batch(&s3).unwrap();
    conn.execute_batch(&s4).unwrap();
    for (ver, cs) in [(1_i64, &c1), (2, &c2), (3, &c3), (4, &c4)] {
        conn.execute(
            "INSERT INTO intake_migrations (version, checksum, applied_at) VALUES (?1, ?2, 10)",
            rusqlite::params![ver, cs],
        )
        .unwrap();
    }
    conn.pragma_update(None, "user_version", 4).unwrap();

    // Seed pre-existing v4 intake item so we verify zero data loss on v4 -> v5 upgrade.
    let pre_sha = digest(b"v4-preexisting-file");
    conn.execute(
        "INSERT INTO intake_items
            (id, batch_id, source_ref, file_name, content_sha256, byte_len,
             received_at, project_state, project_id)
         VALUES ('v4-item-1', 'b-v4', 'src-v4', 'v4_existing.pdf', ?1, 19, 100, 'manual', 'proj-v4')",
        [&pre_sha],
    )
    .unwrap();
    drop(conn);

    // Capture ordinary DB revision & sync bundle BEFORE v4->v5 upgrade & watch scan.
    let before_rev: i64 = ordinary_conn
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap();
    let before_sync =
        serde_json::to_string(&app.export_peer_sync_bundle("sync", "{}".into()).unwrap()).unwrap();

    // Open v4 DB -> upgrades cleanly to v5 and preserves v4-item-1.
    let mut files = app.open_file_intake(&v4_dir).unwrap();
    assert_eq!(files.schema_version().unwrap(), 5);
    assert!(
        files.get("v4-item-1").unwrap()
            == Some(IntakeItem {
                id: "v4-item-1".into(),
                batch_id: "b-v4".into(),
                source_ref: "src-v4".into(),
                file_name: "v4_existing.pdf".into(),
                content_sha256: pre_sha,
                byte_len: 19,
                received_at: 100,
                project: ProjectChoice::Manual("proj-v4".into()),
            })
    );

    // Register & scan a standing watch with canary filename & payload.
    let watch_dir = tmp.path().join("canary_watch_folder");
    std::fs::create_dir_all(&watch_dir).unwrap();
    let canary_payload = b"private-watch-canary-payload-999";
    let canary_sha = digest(canary_payload);
    std::fs::write(watch_dir.join("watchCanarySecret99.pdf"), canary_payload).unwrap();

    files
        .register_standing_watch(&new_watch("w-v5-canary", watch_dir, Some("proj-v4")))
        .unwrap();
    let scan = files
        .scan_standing_watch("w-v5-canary", 10_000, "2026-12-29")
        .unwrap();
    assert_eq!(scan.status, WatchScanStatus::Succeeded);
    assert_eq!(scan.new_count, 1);

    // Zero writes to kernel.sqlite / ordinary.db and zero leakage into kb_fts or sync bundles!
    let after_rev: i64 = ordinary_conn
        .query_row("PRAGMA data_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before_rev, after_rev);

    assert!(app.kb_search("watchCanarySecret99", 20).unwrap().is_empty());
    let fts_concat: String = ordinary_conn
        .query_row(
            "SELECT group_concat(doc_id||title||body||tags) FROM kb_fts",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(fts_concat.contains("publicControlSpark"));
    for needle in [
        "watchCanarySecret99",
        "canary_watch_folder",
        "w-v5-canary",
        &canary_sha,
    ] {
        assert!(!fts_concat.contains(needle), "watch metadata leaked to kb_fts");
    }

    let after_sync =
        serde_json::to_string(&app.export_peer_sync_bundle("sync", "{}".into()).unwrap()).unwrap();
    assert_eq!(before_sync, after_sync);
    assert!(!after_sync.contains("watchCanarySecret99"));
    assert!(!after_sync.contains(&canary_sha));
}

#[test]
fn p0_01_nested_sync_roots_and_stfolder_inside_watched_dir_are_skipped_and_never_ingested() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    let watch_dir = tmp.path().join("local_workspace");
    std::fs::create_dir_all(&private_dir).unwrap();
    std::fs::create_dir_all(watch_dir.join("OneDrive")).unwrap();
    std::fs::create_dir_all(watch_dir.join("Google Drive")).unwrap();
    std::fs::create_dir_all(watch_dir.join("team_sync").join(".stfolder")).unwrap();
    std::fs::create_dir_all(watch_dir.join("clean_sub")).unwrap();

    // Legitimate local files.
    std::fs::write(watch_dir.join("local_ok.txt"), b"local-ok-content").unwrap();
    std::fs::write(
        watch_dir.join("clean_sub").join("nested_ok.md"),
        b"clean-nested-content",
    )
    .unwrap();

    // Nested sync folders inside the watched root MUST be skipped and NEVER ingested.
    std::fs::write(
        watch_dir.join("OneDrive").join("secret_onedrive.pdf"),
        b"onedrive-secret-bytes",
    )
    .unwrap();
    std::fs::write(
        watch_dir.join("Google Drive").join("secret_gdrive.pdf"),
        b"gdrive-secret-bytes",
    )
    .unwrap();
    std::fs::write(
        watch_dir.join("team_sync").join("secret_syncthing.pdf"),
        b"syncthing-secret-bytes",
    )
    .unwrap();

    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();
    files
        .register_standing_watch(&new_watch(
            "w-nested-sync",
            watch_dir,
            Some("proj-nested-sync"),
        ))
        .unwrap();

    let run = files
        .scan_standing_watch("w-nested-sync", 10_000, "2026-12-29")
        .unwrap();
    assert_eq!(run.status, WatchScanStatus::Succeeded);
    assert_eq!(run.seen_count, 2);
    assert_eq!(run.new_count, 2);
    assert!(run.skipped_count >= 3);

    let report = files
        .watch_coverage_report("w-nested-sync", &["2026-12-29".into()])
        .unwrap();
    let rels: Vec<&str> = report
        .items_observed
        .iter()
        .map(|i| i.rel_path.as_str())
        .collect();
    assert_eq!(rels, vec!["clean_sub/nested_ok.md", "local_ok.txt"]);

    // Verify none of the nested sync files ever entered FileIntake search either.
    for forbidden in ["secret_onedrive", "secret_gdrive", "secret_syncthing"] {
        let search = files
            .search_resources(&ResourceSearchQuery {
                query: forbidden.into(),
                authorized_projects: vec!["proj-nested-sync".into()],
                limit: 10,
            })
            .unwrap();
        assert!(
            search.hits.is_empty(),
            "nested sync file {forbidden} must never be ingested"
        );
    }
}

#[test]
fn p1_01_expiration_at_exact_boundary_and_revoked_watch_excluded_from_search() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    let watch_dir = tmp.path().join("exp_and_revoke_dir");
    std::fs::create_dir_all(&private_dir).unwrap();
    std::fs::create_dir_all(&watch_dir).unwrap();
    std::fs::write(
        watch_dir.join("watched_blueprint.dwg"),
        b"watched-blueprint-bytes",
    )
    .unwrap();

    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();

    // Seed an independent manually created resource in the same project (must stay searchable!).
    files
        .create_resource(&NewResource {
            id: "manual-res-1".into(),
            project_id: Some("proj-p1".into()),
            canonical_name: "manual_blueprint.dwg".into(),
            category: "cad".into(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 100,
        })
        .unwrap();
    files
        .record_version(&NewResourceVersion {
            id: "manual-ver-1".into(),
            resource_id: "manual-res-1".into(),
            parent_version_id: None,
            version_label: Some("V1".into()),
            content_sha256: digest(b"manual-blueprint-bytes"),
            byte_len: 22,
            artifact_version_ref: None,
            created_at: 101,
        })
        .unwrap();

    // (a) Expiration boundary: expires_at = 5_000 -> now_ms = 4_000 succeeds, now_ms == 5_000 is skipped_expired!
    let mut req = new_watch("w-boundary", watch_dir.clone(), Some("proj-p1"));
    req.expires_at = Some(5_000);
    files.register_standing_watch(&req).unwrap();

    let before_exp = files
        .scan_standing_watch("w-boundary", 4_000, "2026-12-28")
        .unwrap();
    assert_eq!(before_exp.status, WatchScanStatus::Succeeded);
    assert_eq!(before_exp.new_count, 1);

    let at_exact_exp = files
        .scan_standing_watch("w-boundary", 5_000, "2026-12-29")
        .unwrap();
    assert_eq!(at_exact_exp.status, WatchScanStatus::SkippedExpired);
    assert_eq!(at_exact_exp.seen_count, 0);
    assert_eq!(at_exact_exp.error_reason.as_deref(), Some("watch_expired"));

    // (b) Before revoke: BOTH watched_blueprint and manual_blueprint appear in search.
    let before_revoke = files
        .search_resources(&ResourceSearchQuery {
            query: "blueprint".into(),
            authorized_projects: vec!["proj-p1".into()],
            limit: 10,
        })
        .unwrap();
    assert_eq!(before_revoke.hits.len(), 2);
    assert!(before_revoke
        .hits
        .iter()
        .any(|h| h.resource.canonical_name == "watched_blueprint.dwg"));

    // Revoke watch -> watched-only resource immediately disappears from search,
    // while unrelated manual resource remains searchable!
    files.revoke_watch("w-boundary", 6_000).unwrap();
    let after_revoke = files
        .search_resources(&ResourceSearchQuery {
            query: "blueprint".into(),
            authorized_projects: vec!["proj-p1".into()],
            limit: 10,
        })
        .unwrap();
    assert_eq!(after_revoke.hits.len(), 1);
    assert_eq!(after_revoke.hits[0].resource.id, "manual-res-1");
}

#[test]
fn p1_02_day2_unchanged_verification_and_partial_capped_scan_honesty() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    let watch_dir = tmp.path().join("daily_verify");
    std::fs::create_dir_all(&private_dir).unwrap();
    std::fs::create_dir_all(&watch_dir).unwrap();

    let stable_path = watch_dir.join("stable.md");
    std::fs::write(&stable_path, b"stable-day1-bytes").unwrap();

    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();
    files
        .register_standing_watch(&new_watch("w-unchanged", watch_dir.clone(), Some("proj-p2")))
        .unwrap();

    // Day 1: discover stable.md -> action = "new".
    let d1 = files
        .scan_standing_watch("w-unchanged", 10_000, "2026-12-27")
        .unwrap();
    assert_eq!(d1.status, WatchScanStatus::Succeeded);
    assert_eq!(d1.new_count, 1);

    // Day 2: re-scan unchanged -> 0 new versions, but day-2-only coverage report MUST still show
    // stable.md with action == "verified_unchanged".
    let d2 = files
        .scan_standing_watch("w-unchanged", 20_000, "2026-12-28")
        .unwrap();
    assert_eq!(d2.status, WatchScanStatus::Succeeded);
    assert_eq!(d2.seen_count, 1);
    assert_eq!(d2.new_count, 0);
    assert_eq!(d2.updated_count, 0);

    // Day 3: modify stable.md -> action = "updated".
    std::fs::write(&stable_path, b"stable-day3-modified").unwrap();
    let d3 = files
        .scan_standing_watch("w-unchanged", 30_000, "2026-12-29")
        .unwrap();
    assert_eq!(d3.status, WatchScanStatus::Succeeded);
    assert_eq!(d3.updated_count, 1);

    let rep_d1 = files
        .watch_coverage_report("w-unchanged", &["2026-12-27".into()])
        .unwrap();
    assert_eq!(rep_d1.items_observed.len(), 1);
    assert_eq!(rep_d1.items_observed[0].action, WATCH_ACTION_NEW);

    let rep_d2_only = files
        .watch_coverage_report("w-unchanged", &["2026-12-28".into()])
        .unwrap();
    assert_eq!(rep_d2_only.covered_days, vec!["2026-12-28".to_string()]);
    assert!(rep_d2_only.partial_days.is_empty());
    assert_eq!(rep_d2_only.items_observed.len(), 1);
    assert_eq!(rep_d2_only.items_observed[0].rel_path, "stable.md");
    assert_eq!(
        rep_d2_only.items_observed[0].action,
        WATCH_ACTION_VERIFIED_UNCHANGED
    );
    assert_eq!(
        rep_d2_only.items_observed[0].content_sha256,
        digest(b"stable-day1-bytes")
    );

    let rep_d3_only = files
        .watch_coverage_report("w-unchanged", &["2026-12-29".into()])
        .unwrap();
    assert_eq!(rep_d3_only.items_observed.len(), 1);
    assert_eq!(rep_d3_only.items_observed[0].action, WATCH_ACTION_UPDATED);

    // (b) Partial / capped scan honesty: max_files_per_scan = 1 on a 2-file folder MUST be
    // reported in partial_days (NOT covered_days!) with explicit file-cap blind_spots disclosure.
    let cap_dir = tmp.path().join("capped_honesty");
    std::fs::create_dir_all(&cap_dir).unwrap();
    std::fs::write(cap_dir.join("file_a.txt"), b"aaa").unwrap();
    std::fs::write(cap_dir.join("file_b.txt"), b"bbb").unwrap();
    let mut cap_req = new_watch("w-cap-honest", cap_dir, Some("proj-p2"));
    cap_req.max_files_per_scan = 1;
    files.register_standing_watch(&cap_req).unwrap();

    let cap_scan = files
        .scan_standing_watch("w-cap-honest", 40_000, "2026-12-29")
        .unwrap();
    assert_eq!(cap_scan.status, WatchScanStatus::Partial);

    let cap_rep = files
        .watch_coverage_report("w-cap-honest", &["2026-12-29".into()])
        .unwrap();
    assert!(
        cap_rep.covered_days.is_empty(),
        "capped/partial scan must NOT masquerade as full covered_days"
    );
    assert_eq!(cap_rep.partial_days, vec!["2026-12-29".to_string()]);
    assert!(cap_rep.missing_days.is_empty());
    assert_eq!(cap_rep.items_observed.len(), 1);
    assert!(cap_rep
        .blind_spots
        .iter()
        .any(|s| s.contains("max_files_per_scan_reached")));
    assert!(cap_rep
        .blind_spots
        .iter()
        .any(|s| s.contains("partial_day:2026-12-29")));
}

#[test]
fn round2_same_day_succeeded_and_partial_capped_runs_still_surface_truncation_blind_spot() {
    let tmp = tempfile::tempdir().unwrap();
    let private_dir = tmp.path().join("private");
    let dir_a = tmp.path().join("same_day_succ_then_partial");
    let dir_b = tmp.path().join("same_day_partial_then_succ");
    std::fs::create_dir_all(&private_dir).unwrap();
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(&private_dir).unwrap();

    // Case A: Same day has Succeeded run first (1 file), then 2nd file added -> Partial capped run.
    std::fs::write(dir_a.join("f1.txt"), b"one").unwrap();
    let mut req_a = new_watch("w-succ-then-part", dir_a.clone(), Some("proj-r2"));
    req_a.max_files_per_scan = 1;
    files.register_standing_watch(&req_a).unwrap();

    let a1 = files
        .scan_standing_watch("w-succ-then-part", 10_000, "2026-12-29")
        .unwrap();
    assert_eq!(a1.status, WatchScanStatus::Succeeded);

    std::fs::write(dir_a.join("f2.txt"), b"two").unwrap();
    let a2 = files
        .scan_standing_watch("w-succ-then-part", 20_000, "2026-12-29")
        .unwrap();
    assert_eq!(a2.status, WatchScanStatus::Partial);

    let rep_a = files
        .watch_coverage_report("w-succ-then-part", &["2026-12-29".into()])
        .unwrap();
    assert!(
        rep_a.covered_days.is_empty(),
        "day ending with a partial/capped run must be classified as partial_days"
    );
    assert_eq!(rep_a.partial_days, vec!["2026-12-29".to_string()]);
    assert!(rep_a
        .blind_spots
        .iter()
        .any(|s| s.contains("max_files_per_scan_reached")));
    assert!(rep_a
        .blind_spots
        .iter()
        .any(|s| s.contains("partial_day:2026-12-29")));

    // Case B: Same day has Partial capped run first (2 files), then 2nd file removed -> Succeeded run.
    // Even though a later run succeeded on the same day, the earlier truncation MUST remain surfaced in blind_spots.
    let b_f1 = dir_b.join("f1.txt");
    let b_f2 = dir_b.join("f2.txt");
    std::fs::write(&b_f1, b"one").unwrap();
    std::fs::write(&b_f2, b"two").unwrap();
    let mut req_b = new_watch("w-part-then-succ", dir_b, Some("proj-r2"));
    req_b.max_files_per_scan = 1;
    files.register_standing_watch(&req_b).unwrap();

    let b1 = files
        .scan_standing_watch("w-part-then-succ", 10_000, "2026-12-29")
        .unwrap();
    assert_eq!(b1.status, WatchScanStatus::Partial);

    std::fs::remove_file(&b_f2).unwrap();
    let b2 = files
        .scan_standing_watch("w-part-then-succ", 20_000, "2026-12-29")
        .unwrap();
    assert_eq!(b2.status, WatchScanStatus::Succeeded);

    let rep_b = files
        .watch_coverage_report("w-part-then-succ", &["2026-12-29".into()])
        .unwrap();
    assert_eq!(rep_b.covered_days, vec!["2026-12-29".to_string()]);
    assert!(rep_b
        .blind_spots
        .iter()
        .any(|s| s.contains("max_files_per_scan_reached")));
    assert!(rep_b
        .blind_spots
        .iter()
        .any(|s| s.contains("partial_day:2026-12-29")));
}
