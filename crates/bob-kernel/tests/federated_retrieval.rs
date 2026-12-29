use bob_kernel::app::LocalApp;
use bob_kernel::federated_retrieval::{
    AudienceMode, FederatedRetrievalPolicy, RecordClass, RetrievalDomain, SensitivityLevel,
};
use bob_kernel::file_intake::{NewResource, NewResourceVersion, SensitivityClass};
use bob_kernel::kb_search::KbSearchScope;
use bob_kernel::spark_inbox::TriageDestination;
use serde_json::json;

fn sha256_hex(tag: &str) -> String {
    let mut out = String::with_capacity(64);
    for b in tag.as_bytes() {
        out.push_str(&format!("{b:02x}"));
        if out.len() >= 64 {
            break;
        }
    }
    while out.len() < 64 {
        out.push('a');
    }
    out.truncate(64);
    out
}

#[test]
fn cross_project_isolation_blocks_other_projects_for_all_kb_doc_kinds() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    let proj_b = app.create_project("proj-b", "Project Beta", 101).unwrap();

    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 102)
        .unwrap();
    app.import_conversation("conv-b", Some(&proj_b.id), "Conv B", 103)
        .unwrap();
    let conv_personal = app.default_session().unwrap();

    app.accept("req-a", "msg-a", "conv-a", "Alpha work".into(), 104)
        .unwrap();
    app.accept("req-b", "msg-b", "conv-b", "Beta work".into(), 105)
        .unwrap();
    app.accept("req-p", "msg-p", &conv_personal, "Personal work".into(), 106)
        .unwrap();

    // Notes: direct project_id AND inherited via conversation_id
    app.upsert_note(
        "note-a-direct",
        Some(&proj_a.id),
        None,
        "Alpha Direct Note",
        "CommonTerm alpha direct note body",
        &[],
        110,
    )
    .unwrap();
    app.upsert_note(
        "note-b-direct",
        Some(&proj_b.id),
        None,
        "Beta Direct Note",
        "CommonTerm beta direct secret",
        &[],
        111,
    )
    .unwrap();
    app.upsert_note(
        "note-b-via-conv",
        None,
        Some("conv-b"),
        "Beta Conv Note",
        "CommonTerm beta note inherited from conversation",
        &[],
        112,
    )
    .unwrap();
    app.upsert_note(
        "note-personal",
        None,
        Some(&conv_personal),
        "Personal Unscoped Note",
        "CommonTerm personal note body",
        &[],
        113,
    )
    .unwrap();

    // Decisions: accepted (ConfirmedFact) vs proposed (Claim)
    app.record_decision(
        "dec-a",
        &proj_a.id,
        None,
        "msg-a",
        "CommonTerm alpha accepted architecture",
        "{}",
        "accepted",
        None,
    )
    .unwrap();
    app.record_decision(
        "dec-a-prop",
        &proj_a.id,
        None,
        "msg-a",
        "CommonTerm alpha proposed option",
        "{}",
        "proposed",
        None,
    )
    .unwrap();
    app.record_decision(
        "dec-b",
        &proj_b.id,
        None,
        "msg-b",
        "CommonTerm beta private decision",
        "{}",
        "accepted",
        None,
    )
    .unwrap();

    // Captures: one bound via source message conversation, one triaged to Project B
    app.create_capture("cap-a", Some("msg-a"), "CommonTerm alpha capture", 120)
        .unwrap();
    app.create_capture("cap-b", Some("msg-b"), "CommonTerm beta capture", 121)
        .unwrap();
    app.create_capture(
        "cap-b-triaged",
        None,
        "CommonTerm beta triaged spark",
        122,
    )
    .unwrap();
    app.set_capture_triage(
        "cap-b-triaged",
        Some(&TriageDestination {
            kind: "project_todo".to_string(),
            ref_id: Some(proj_b.id.clone()),
            label: Some("Project Beta / todo.md".to_string()),
        }),
        None,
        0,
        123,
    )
    .unwrap();

    // Schedules: direct project_id AND inherited via task_id
    app.create_schedule_item_with_kind(
        "sched-a",
        Some(&proj_a.id),
        None,
        "CommonTerm alpha review",
        "event",
        5000,
        Some(6000),
        None,
        "Alpha schedule notes",
        130,
    )
    .unwrap();
    app.create_schedule_item_with_kind(
        "sched-b",
        Some(&proj_b.id),
        None,
        "CommonTerm beta review",
        "event",
        5000,
        Some(6000),
        None,
        "Beta schedule notes",
        131,
    )
    .unwrap();
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO tasks(id,project_id,source_message_id,title,status,constraints_json,version,created_at,updated_at)
             VALUES('task-b',?1,'msg-b','Beta Task','running','{}',1,132,132)",
            [&proj_b.id],
        )
        .unwrap();
    }
    app.create_schedule_item_with_kind(
        "sched-b-via-task",
        None,
        Some("task-b"),
        "CommonTerm beta task reminder",
        "todo",
        5000,
        None,
        None,
        "Inherited from beta task",
        133,
    )
    .unwrap();

    // 1. Project A scoped kb_search must see Project A + personal unscoped, NEVER Project B
    let scope_a = KbSearchScope {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        ..Default::default()
    };
    let scoped_a_hits = app.kb_search_scoped("CommonTerm", &scope_a, 50).unwrap();
    let ids_a: Vec<&str> = scoped_a_hits.iter().map(|h| h.doc_id.as_str()).collect();
    assert!(ids_a.contains(&"note-a-direct"));
    assert!(ids_a.contains(&"dec-a"));
    assert!(ids_a.contains(&"dec-a-prop"));
    assert!(ids_a.contains(&"cap-a"));
    assert!(ids_a.contains(&"sched-a"));
    assert!(ids_a.contains(&"note-personal"));
    assert!(!ids_a.contains(&"note-b-direct"));
    assert!(!ids_a.contains(&"note-b-via-conv"));
    assert!(!ids_a.contains(&"dec-b"));
    assert!(!ids_a.contains(&"cap-b"));
    assert!(!ids_a.contains(&"cap-b-triaged"));
    assert!(!ids_a.contains(&"sched-b"));
    assert!(!ids_a.contains(&"sched-b-via-task"));

    // 2. Project A federated_search also enforces strict isolation & distinguishes ConfirmedFact vs Claim
    let policy_a = FederatedRetrievalPolicy::for_conversation("conv-a", Some(proj_a.id.clone()));
    let fed_a = app.federated_search("CommonTerm", &policy_a, None).unwrap();
    let fed_ids_a: Vec<&str> = fed_a
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert!(fed_ids_a.contains(&"note-a-direct"));
    assert!(fed_ids_a.contains(&"dec-a"));
    assert!(fed_ids_a.contains(&"cap-a"));
    assert!(fed_ids_a.contains(&"sched-a"));
    assert!(!fed_ids_a.iter().any(|id| id.contains("-b")));

    let dec_a_hit = fed_a
        .hits
        .iter()
        .find(|h| h.attribution.doc_id == "dec-a")
        .unwrap();
    assert_eq!(dec_a_hit.attribution.record_class, RecordClass::ConfirmedFact);
    let dec_prop_hit = fed_a
        .hits
        .iter()
        .find(|h| h.attribution.doc_id == "dec-a-prop")
        .unwrap();
    assert_eq!(dec_prop_hit.attribution.record_class, RecordClass::Claim);

    // 3. Non-project conversation excludes ALL private project-scoped docs unless authorized
    let policy_personal = FederatedRetrievalPolicy::for_conversation(&conv_personal, None);
    let fed_p = app
        .federated_search("CommonTerm", &policy_personal, None)
        .unwrap();
    let fed_ids_p: Vec<&str> = fed_p
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert_eq!(fed_ids_p, vec!["note-personal"]);

    // 4. Non-project kb_search_scoped with explicit authorized_projects=["proj-a"] allows A only
    let scope_p_auth = KbSearchScope {
        conversation_id: Some(conv_personal),
        project_id: None,
        authorized_projects: vec![proj_a.id.clone()],
        allowed_kinds: Vec::new(),
        allow_global_unassigned: true,
    };
    let auth_hits = app
        .kb_search_scoped("CommonTerm", &scope_p_auth, 50)
        .unwrap();
    let auth_ids: Vec<&str> = auth_hits.iter().map(|h| h.doc_id.as_str()).collect();
    assert!(auth_ids.contains(&"note-a-direct"));
    assert!(auth_ids.contains(&"note-personal"));
    assert!(!auth_ids.iter().any(|id| id.contains("-b")));
}

#[test]
fn bob_d022_private_file_intake_is_isolated_from_kb_fts_and_cloud_llm() {
    let dir = tempfile::tempdir().unwrap();
    let intake_dir = tempfile::tempdir().unwrap();

    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();
    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    let proj_b = app.create_project("proj-b", "Project Beta", 101).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 102)
        .unwrap();

    let mut intake = app.open_file_intake(intake_dir.path()).unwrap();
    intake
        .create_resource(&NewResource {
            id: "res-a".to_string(),
            project_id: Some(proj_a.id.clone()),
            canonical_name: "FileVaultCanary2026_Alpha_V2.pdf".to_string(),
            category: "doc".to_string(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 200,
        })
        .unwrap();
    intake
        .record_version(&NewResourceVersion {
            id: "ver-a-1".to_string(),
            resource_id: "res-a".to_string(),
            parent_version_id: None,
            version_label: Some("V2".to_string()),
            content_sha256: sha256_hex("alpha-v2"),
            byte_len: 1024,
            artifact_version_ref: None,
            created_at: 201,
        })
        .unwrap();

    intake
        .create_resource(&NewResource {
            id: "res-b".to_string(),
            project_id: Some(proj_b.id.clone()),
            canonical_name: "FileVaultCanary2026_Beta_V1.pdf".to_string(),
            category: "doc".to_string(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 202,
        })
        .unwrap();
    intake
        .record_version(&NewResourceVersion {
            id: "ver-b-1".to_string(),
            resource_id: "res-b".to_string(),
            parent_version_id: None,
            version_label: Some("V1".to_string()),
            content_sha256: sha256_hex("beta-v1"),
            byte_len: 2048,
            artifact_version_ref: None,
            created_at: 203,
        })
        .unwrap();

    // 1. Private file metadata NEVER appears in generic kb_fts
    assert!(app.kb_search("FileVaultCanary2026", 20).unwrap().is_empty());

    // 2. Cloud LLM target MUST block FileIntake even when allow_private_files=true
    let cloud_policy = FederatedRetrievalPolicy {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        audience: AudienceMode::OwnerInternal,
        target_is_cloud_llm: true,
        allow_private_files: true,
        authorized_file_projects: vec![proj_a.id.clone()],
        include_domains: vec![
            RetrievalDomain::ProjectKnowledge,
            RetrievalDomain::PrivateFileIntake,
        ],
        max_per_domain: 10,
        allow_global_unassigned: true,
    };
    let cloud_res = app
        .federated_search("FileVaultCanary2026", &cloud_policy, Some(&intake))
        .unwrap();
    assert!(cloud_res.hits.is_empty());
    assert!(cloud_res
        .blind_spots
        .contains(&"private_file_intake: blocked_for_cloud_llm".to_string()));
    assert!(cloud_res
        .blind_spots
        .contains(&"private_comms: default_denied".to_string()));
    assert!(!cloud_res
        .checked_domains
        .contains(&"private_file_intake".to_string()));

    // 3. Local target with empty authorized_file_projects MUST block FileIntake
    let unauth_policy = FederatedRetrievalPolicy {
        target_is_cloud_llm: false,
        authorized_file_projects: Vec::new(),
        ..cloud_policy.clone()
    };
    let unauth_res = app
        .federated_search("FileVaultCanary2026", &unauth_policy, Some(&intake))
        .unwrap();
    assert!(unauth_res.hits.is_empty());
    assert!(unauth_res
        .blind_spots
        .contains(&"private_file_intake: not_authorized".to_string()));

    // 4. Local target + allow_private_files + authorized project succeeds and isolates proj-b
    let local_policy = FederatedRetrievalPolicy {
        target_is_cloud_llm: false,
        authorized_file_projects: vec![proj_a.id.clone(), proj_b.id.clone()],
        ..cloud_policy
    };
    let local_res = app
        .federated_search("FileVaultCanary2026", &local_policy, Some(&intake))
        .unwrap();
    assert!(local_res
        .checked_domains
        .contains(&"private_file_intake".to_string()));
    assert_eq!(local_res.hits.len(), 1);
    assert_eq!(local_res.hits[0].attribution.doc_id, "res-a");
    assert_eq!(
        local_res.hits[0].attribution.domain,
        RetrievalDomain::PrivateFileIntake
    );
    assert_eq!(
        local_res.hits[0].attribution.record_class,
        RecordClass::RawMaterial
    );
    assert_eq!(
        local_res.hits[0].attribution.project_id.as_deref(),
        Some("proj-a")
    );

    // 5. kb_fts STILL contains zero private file entries after federated search
    assert!(app.kb_search("FileVaultCanary2026", 20).unwrap().is_empty());
}

#[test]
fn external_draft_strips_bottomline_and_private_items_pre_llm() {
    let dir = tempfile::tempdir().unwrap();
    let intake_dir = tempfile::tempdir().unwrap();

    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();
    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 101)
        .unwrap();
    app.accept("req-1", "msg-1", "conv-a", "Save project facts".into(), 102)
        .unwrap();

    // Normal shareable note
    app.upsert_note(
        "note-ok",
        Some(&proj_a.id),
        Some("conv-a"),
        "Proposal Summary",
        "NegotiationTerm standard timeline is 4 weeks",
        &["proposal".to_string()],
        110,
    )
    .unwrap();

    // Long note whose #bottomline tag appears beyond snippet truncation (>300 chars)
    let long_padding = "details ".repeat(60);
    app.upsert_note(
        "note-bottomline-long",
        Some(&proj_a.id),
        Some("conv-a"),
        "Internal Pricing",
        &format!("NegotiationTerm floor price is 80k {long_padding} #bottomline"),
        &[],
        111,
    )
    .unwrap();

    // Note marked via tags_json as confidential/private
    app.upsert_note(
        "note-private-tag",
        Some(&proj_a.id),
        Some("conv-a"),
        "Personal Contact",
        "NegotiationTerm home phone number",
        &["private".to_string()],
        112,
    )
    .unwrap();

    // Memories: one normal, one #bottomline, one #private
    app.assistant_memory_save(
        "conv-a",
        "req-1",
        &json!({
            "body": "NegotiationTerm client prefers PDF slides",
            "topic": "format",
            "scope": "project"
        }),
        120,
    )
    .unwrap();
    let bl_mem = app
        .assistant_memory_save(
            "conv-a",
            "req-1",
            &json!({
                "body": "NegotiationTerm never go below 75k #bottomline",
                "topic": "pricing",
                "scope": "project"
            }),
            121,
        )
        .unwrap();
    let priv_mem = app
        .assistant_memory_save(
            "conv-a",
            "req-1",
            &json!({
                "body": "NegotiationTerm family vacation dates #private",
                "topic": "personal",
                "scope": "conversation"
            }),
            122,
        )
        .unwrap();

    // Private file: one LocalRestricted, one LocalStandard
    let mut intake = app.open_file_intake(intake_dir.path()).unwrap();
    intake
        .create_resource(&NewResource {
            id: "file-restricted".to_string(),
            project_id: Some(proj_a.id.clone()),
            canonical_name: "NegotiationTerm_Salary_Confidential.xlsx".to_string(),
            category: "private".to_string(),
            sensitivity: SensitivityClass::LocalRestricted,
            created_at: 130,
        })
        .unwrap();
    intake
        .record_version(&NewResourceVersion {
            id: "file-restricted-v1".to_string(),
            resource_id: "file-restricted".to_string(),
            parent_version_id: None,
            version_label: Some("V1".to_string()),
            content_sha256: sha256_hex("restricted"),
            byte_len: 512,
            artifact_version_ref: None,
            created_at: 131,
        })
        .unwrap();
    intake
        .create_resource(&NewResource {
            id: "file-standard".to_string(),
            project_id: Some(proj_a.id.clone()),
            canonical_name: "NegotiationTerm_Brochure.pdf".to_string(),
            category: "doc".to_string(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 132,
        })
        .unwrap();
    intake
        .record_version(&NewResourceVersion {
            id: "file-standard-v1".to_string(),
            resource_id: "file-standard".to_string(),
            parent_version_id: None,
            version_label: Some("V1".to_string()),
            content_sha256: sha256_hex("standard"),
            byte_len: 512,
            artifact_version_ref: None,
            created_at: 133,
        })
        .unwrap();

    // Run ExternalDraft federated search BEFORE any OwnerInternal search
    let ext_policy = FederatedRetrievalPolicy {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        audience: AudienceMode::ExternalDraft,
        target_is_cloud_llm: false,
        allow_private_files: true,
        authorized_file_projects: vec![proj_a.id.clone()],
        include_domains: vec![
            RetrievalDomain::PersonalMemory,
            RetrievalDomain::ProjectKnowledge,
            RetrievalDomain::PrivateFileIntake,
        ],
        max_per_domain: 10,
        allow_global_unassigned: true,
    };
    let ext_res = app
        .federated_search("NegotiationTerm", &ext_policy, Some(&intake))
        .unwrap();
    let ext_ids: Vec<&str> = ext_res
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();

    assert!(ext_ids.contains(&"note-ok"));
    assert!(ext_ids.contains(&"file-standard"));
    assert!(!ext_ids.contains(&"note-bottomline-long"));
    assert!(!ext_ids.contains(&"note-private-tag"));
    assert!(!ext_ids.contains(&"file-restricted"));
    assert!(!ext_ids.contains(&bl_mem["id"].as_str().unwrap()));
    assert!(!ext_ids.contains(&priv_mem["id"].as_str().unwrap()));
    assert!(ext_res
        .hits
        .iter()
        .all(|h| !matches!(
            h.attribution.sensitivity,
            SensitivityLevel::Bottomline | SensitivityLevel::PersonalPrivate
        )));
    assert!(ext_res.policy_summary["redacted_for_audience"].as_u64().unwrap() >= 5);

    // Stripped memories MUST NOT have been recorded in assistant_memory_readers
    let readers = app
        .assistant_memory_readers_for_conversation("conv-a")
        .unwrap();
    assert!(!readers.contains(&bl_mem["id"].as_str().unwrap().to_string()));
    assert!(!readers.contains(&priv_mem["id"].as_str().unwrap().to_string()));

    // OwnerInternal still sees them
    let owner_policy = FederatedRetrievalPolicy {
        audience: AudienceMode::OwnerInternal,
        ..ext_policy
    };
    let owner_res = app
        .federated_search("NegotiationTerm", &owner_policy, Some(&intake))
        .unwrap();
    let owner_ids: Vec<&str> = owner_res
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert!(owner_ids.contains(&"note-bottomline-long"));
    assert!(owner_ids.contains(&"note-private-tag"));
    assert!(owner_ids.contains(&"file-restricted"));
    assert!(owner_ids.contains(&bl_mem["id"].as_str().unwrap()));
    assert!(owner_ids.contains(&priv_mem["id"].as_str().unwrap()));
}

#[test]
fn top_k_memory_readers_narrowing_preserves_barriers_without_false_invalidation() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let conv_owner = app.default_session().unwrap();
    app.import_conversation("conv-reader", None, "Reader Chat", 100)
        .unwrap();
    app.accept(
        "owner-seed",
        "owner-seed",
        &conv_owner,
        "Remember all 25 global facts.".into(),
        101,
    )
    .unwrap();
    app.accept(
        "reader-msg",
        "reader-msg",
        "conv-reader",
        "Earlier conversation note mentioning UniqueRecallZeta.".into(),
        102,
    )
    .unwrap();

    let mut beta_ids = Vec::new();
    for i in 0..20 {
        let saved = app
            .assistant_memory_save(
                &conv_owner,
                "owner-seed",
                &json!({
                    "body": format!("BetaTopic unrelated memory number {i}"),
                    "topic": format!("beta-{i}"),
                    "scope": "global"
                }),
                200 + i,
            )
            .unwrap();
        beta_ids.push(saved["id"].as_str().unwrap().to_string());
    }
    let mut alpha_ids = Vec::new();
    for i in 0..5 {
        let saved = app
            .assistant_memory_save(
                &conv_owner,
                "owner-seed",
                &json!({
                    "body": format!("AlphaTarget priority constraint number {i}"),
                    "topic": format!("alpha-{i}"),
                    "scope": "global"
                }),
                300 + i,
            )
            .unwrap();
        alpha_ids.push(saved["id"].as_str().unwrap().to_string());
    }

    // Request Top-5 bounded memories for conv-reader matching "AlphaTarget"
    let returned = app
        .assistant_memories_bounded("conv-reader", "AlphaTarget", 5)
        .unwrap();
    assert_eq!(returned.len(), 5);
    let returned_ids: Vec<String> = returned
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect();
    for aid in &alpha_ids {
        assert!(returned_ids.contains(aid));
    }

    // ONLY the 5 returned memories are recorded in assistant_memory_readers
    let recorded_readers = app
        .assistant_memory_readers_for_conversation("conv-reader")
        .unwrap();
    assert_eq!(recorded_readers.len(), 5);
    for aid in &alpha_ids {
        assert!(recorded_readers.contains(aid));
    }
    for bid in &beta_ids {
        assert!(!recorded_readers.contains(bid));
    }

    // Forgetting an UNRETURNED memory (beta_ids[0]) MUST NOT falsely wipe conv-reader recall!
    app.accept(
        "owner-forget-beta",
        "owner-forget-beta",
        &conv_owner,
        "Forget beta 0".into(),
        400,
    )
    .unwrap();
    app.assistant_memory_forget(&conv_owner, "owner-forget-beta", &beta_ids[0], 1)
        .unwrap();
    assert_eq!(app.assistant_recall_boundary("conv-reader").unwrap(), 0);
    assert_eq!(
        app.assistant_history_search("conv-reader", "UniqueRecallZeta")
            .unwrap()
            .len(),
        1
    );

    // Forgetting a RETURNED memory (alpha_ids[0]) MUST still install assistant_context_barriers!
    app.accept(
        "owner-forget-alpha",
        "owner-forget-alpha",
        &conv_owner,
        "Forget alpha 0".into(),
        401,
    )
    .unwrap();
    app.assistant_memory_forget(&conv_owner, "owner-forget-alpha", &alpha_ids[0], 1)
        .unwrap();
    assert!(app.assistant_recall_boundary("conv-reader").unwrap() > 0);
    assert!(app
        .assistant_history_search("conv-reader", "UniqueRecallZeta")
        .unwrap()
        .is_empty());
}

#[test]
fn p0_2_project_assigned_capture_and_unresolved_ownership_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    let proj_b = app.create_project("proj-b", "Project Beta", 101).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 102)
        .unwrap();
    app.import_conversation("conv-b", Some(&proj_b.id), "Conv B", 103)
        .unwrap();
    let conv_personal = app.default_session().unwrap();

    // 1. Capture assigned to Project B via capture_with_project (companion note `note-<id>` + tag `capture:<id>`)
    app.capture_with_project(
        "cap-proj-b",
        None,
        "CaptureCanary2026 confidential beta budget",
        Some(&proj_b.id),
        None,
        110,
    )
    .unwrap();

    // 2. Capture linked to Project B via custom companion note tagged `capture:<id>`
    app.create_capture(
        "cap-tag-b",
        None,
        "CaptureCanary2026 tagged beta roadmap",
        111,
    )
    .unwrap();
    app.upsert_note(
        "custom-companion-b",
        Some(&proj_b.id),
        None,
        "Companion Beta",
        "Unrelated note text",
        &["capture:cap-tag-b".to_string()],
        112,
    )
    .unwrap();

    // 3. Capture with unresolved/dangling triage link (points to missing note)
    app.create_capture(
        "cap-dangling",
        None,
        "CaptureCanary2026 dangling triage target",
        113,
    )
    .unwrap();
    app.set_capture_triage(
        "cap-dangling",
        Some(&TriageDestination {
            kind: "note".to_string(),
            ref_id: Some("note-does-not-exist".to_string()),
            label: Some("Deleted Note".to_string()),
        }),
        None,
        0,
        114,
    )
    .unwrap();

    // 4. Truly unassigned personal note
    app.upsert_note(
        "note-global-personal",
        None,
        None,
        "Personal Scratchpad",
        "CaptureCanary2026 global personal note",
        &[],
        115,
    )
    .unwrap();

    // Project A must NEVER see Project B's captures or dangling capture
    let scope_a = KbSearchScope {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        ..Default::default()
    };
    let hits_a = app.kb_search_scoped("CaptureCanary2026", &scope_a, 50).unwrap();
    let ids_a: Vec<&str> = hits_a.iter().map(|h| h.doc_id.as_str()).collect();
    assert!(!ids_a.contains(&"cap-proj-b"));
    assert!(!ids_a.contains(&"note-cap-proj-b"));
    assert!(!ids_a.contains(&"cap-tag-b"));
    assert!(!ids_a.contains(&"cap-dangling"));
    assert!(ids_a.contains(&"note-global-personal"));

    // Project A with allow_global_unassigned = false hides unassigned personal notes too
    let strict_a = KbSearchScope {
        allow_global_unassigned: false,
        ..scope_a
    };
    assert!(app
        .kb_search_scoped("CaptureCanary2026", &strict_a, 50)
        .unwrap()
        .is_empty());

    // Federated search in Project A also blocks all Project B captures and dangling capture
    let fed_a = app
        .federated_search(
            "CaptureCanary2026",
            &FederatedRetrievalPolicy::for_conversation("conv-a", Some(proj_a.id.clone())),
            None,
        )
        .unwrap();
    let fed_ids_a: Vec<&str> = fed_a.hits.iter().map(|h| h.attribution.doc_id.as_str()).collect();
    assert!(!fed_ids_a.contains(&"cap-proj-b"));
    assert!(!fed_ids_a.contains(&"note-cap-proj-b"));
    assert!(!fed_ids_a.contains(&"cap-tag-b"));
    assert!(!fed_ids_a.contains(&"cap-dangling"));

    // Personal conversation must NOT see Project B captures or dangling capture
    let fed_p = app
        .federated_search(
            "CaptureCanary2026",
            &FederatedRetrievalPolicy::for_conversation(&conv_personal, None),
            None,
        )
        .unwrap();
    let fed_ids_p: Vec<&str> = fed_p.hits.iter().map(|h| h.attribution.doc_id.as_str()).collect();
    assert_eq!(fed_ids_p, vec!["note-global-personal"]);

    // Project B sees its own captures, but STILL NOT the dangling capture
    let fed_b = app
        .federated_search(
            "CaptureCanary2026",
            &FederatedRetrievalPolicy::for_conversation("conv-b", Some(proj_b.id.clone())),
            None,
        )
        .unwrap();
    let fed_ids_b: Vec<&str> = fed_b.hits.iter().map(|h| h.attribution.doc_id.as_str()).collect();
    assert!(fed_ids_b.contains(&"cap-proj-b"));
    assert!(fed_ids_b.contains(&"cap-tag-b"));
    assert!(!fed_ids_b.contains(&"cap-dangling"));
}

#[test]
fn p0_2_cjk_fallback_escapes_wildcards_and_prevents_crowding() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    let proj_b = app.create_project("proj-b", "Project Beta", 101).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 102)
        .unwrap();
    app.import_conversation("conv-b", Some(&proj_b.id), "Conv B", 103)
        .unwrap();

    // Insert Project A note with older timestamp
    app.upsert_note(
        "note-a-cjk",
        Some(&proj_a.id),
        Some("conv-a"),
        "甲方项目进度",
        "项目进度汇报：A方案已完成验证",
        &[],
        200,
    )
    .unwrap();

    // Insert 120 Project B notes with newer timestamps containing the same CJK substring
    for i in 0..120 {
        app.upsert_note(
            &format!("note-b-crowd-{i}"),
            Some(&proj_b.id),
            Some("conv-b"),
            &format!("乙方项目进度-{i}"),
            "项目进度汇报：乙方大量数据尝试挤占候选池",
            &[],
            500 + i as i64,
        )
        .unwrap();
    }

    // Scoped search in Project A with small limit MUST still find Project A's CJK hit
    let scope_a = KbSearchScope {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        ..Default::default()
    };
    let hits = app.kb_search_scoped("项目进度", &scope_a, 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_id, "note-a-cjk");

    // LIKE wildcard escaping: '%' and '_' must match literally, not every row
    app.upsert_note(
        "note-a-wildcard",
        Some(&proj_a.id),
        Some("conv-a"),
        "促销规则",
        "折扣50%_内部特价",
        &[],
        900,
    )
    .unwrap();
    app.upsert_note(
        "note-a-plain",
        Some(&proj_a.id),
        Some("conv-a"),
        "普通文档",
        "没有任何特殊符号的文本",
        &[],
        901,
    )
    .unwrap();

    let pct_hits = app.kb_search_scoped("%", &scope_a, 10).unwrap();
    assert_eq!(
        pct_hits.iter().map(|h| h.doc_id.as_str()).collect::<Vec<_>>(),
        vec!["note-a-wildcard"]
    );
    let under_hits = app.kb_search_scoped("_", &scope_a, 10).unwrap();
    assert_eq!(
        under_hits.iter().map(|h| h.doc_id.as_str()).collect::<Vec<_>>(),
        vec!["note-a-wildcard"]
    );
}

#[test]
fn p0_4_external_draft_strips_decision_with_bottomline_only_in_rationale_json() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 101)
        .unwrap();
    app.accept("req-a", "msg-a", "conv-a", "Decision seed".into(), 102)
        .unwrap();

    // Decision whose body looks benign, while #bottomline appears ONLY inside rationale_json
    app.record_decision(
        "dec-rationale-bottomline",
        &proj_a.id,
        None,
        "msg-a",
        "QuoteStrategy standard commercial quote 120k",
        r#"{"internal_floor":"QuoteStrategy never drop below 75k #bottomline"}"#,
        "accepted",
        None,
    )
    .unwrap();

    // Clean decision with no sensitive marker
    app.record_decision(
        "dec-clean",
        &proj_a.id,
        None,
        "msg-a",
        "QuoteStrategy standard milestone schedule",
        r#"{"reason":"aligned with client"}"#,
        "accepted",
        None,
    )
    .unwrap();

    let mut ext_policy = FederatedRetrievalPolicy::for_conversation("conv-a", Some(proj_a.id.clone()));
    ext_policy.audience = AudienceMode::ExternalDraft;

    let ext_res = app.federated_search("QuoteStrategy", &ext_policy, None).unwrap();
    let ext_ids: Vec<&str> = ext_res
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert!(ext_ids.contains(&"dec-clean"));
    assert!(!ext_ids.contains(&"dec-rationale-bottomline"));
    assert!(ext_res.policy_summary["redacted_for_audience"].as_u64().unwrap() >= 1);

    // OwnerInternal still sees both
    let owner_policy = FederatedRetrievalPolicy::for_conversation("conv-a", Some(proj_a.id.clone()));
    let owner_res = app.federated_search("QuoteStrategy", &owner_policy, None).unwrap();
    let owner_ids: Vec<&str> = owner_res
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert!(owner_ids.contains(&"dec-clean"));
    assert!(owner_ids.contains(&"dec-rationale-bottomline"));
}

#[test]
fn p1_1_conflicting_project_id_rejected_and_include_domains_blocks_private_files() {
    let dir = tempfile::tempdir().unwrap();
    let intake_dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    let proj_b = app.create_project("proj-b", "Project Beta", 101).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 102)
        .unwrap();
    let conv_personal = app.default_session().unwrap();

    let mut intake = app.open_file_intake(intake_dir.path()).unwrap();
    intake
        .create_resource(&NewResource {
            id: "res-a".to_string(),
            project_id: Some(proj_a.id.clone()),
            canonical_name: "PolicyConflictCanary_Alpha.pdf".to_string(),
            category: "doc".to_string(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 200,
        })
        .unwrap();
    intake
        .record_version(&NewResourceVersion {
            id: "ver-a-1".to_string(),
            resource_id: "res-a".to_string(),
            parent_version_id: None,
            version_label: Some("V1".to_string()),
            content_sha256: sha256_hex("alpha-conflict"),
            byte_len: 512,
            artifact_version_ref: None,
            created_at: 201,
        })
        .unwrap();
    intake
        .create_resource(&NewResource {
            id: "res-b".to_string(),
            project_id: Some(proj_b.id.clone()),
            canonical_name: "PolicyConflictCanary_Beta.pdf".to_string(),
            category: "doc".to_string(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 202,
        })
        .unwrap();
    intake
        .record_version(&NewResourceVersion {
            id: "ver-b-1".to_string(),
            resource_id: "res-b".to_string(),
            parent_version_id: None,
            version_label: Some("V1".to_string()),
            content_sha256: sha256_hex("beta-conflict"),
            byte_len: 512,
            artifact_version_ref: None,
            created_at: 203,
        })
        .unwrap();

    // 1. Conflicting policy.project_id (conv-a belongs to proj-a, caller passes proj-b) MUST fail
    let conflict_policy = FederatedRetrievalPolicy {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_b.id.clone()),
        audience: AudienceMode::OwnerInternal,
        target_is_cloud_llm: false,
        allow_private_files: true,
        authorized_file_projects: vec![proj_b.id.clone()],
        include_domains: vec![
            RetrievalDomain::ProjectKnowledge,
            RetrievalDomain::PrivateFileIntake,
        ],
        max_per_domain: 10,
        allow_global_unassigned: true,
    };
    assert!(app
        .federated_search("PolicyConflictCanary", &conflict_policy, Some(&intake))
        .is_err());

    let conflict_scope = KbSearchScope {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_b.id.clone()),
        ..Default::default()
    };
    assert!(app
        .kb_search_scoped("PolicyConflictCanary", &conflict_scope, 10)
        .is_err());

    // 2. Non-project conversation cannot be escalated by passing project_id: Some(proj-b)
    let escalate_policy = FederatedRetrievalPolicy {
        conversation_id: Some(conv_personal),
        project_id: Some(proj_b.id.clone()),
        ..conflict_policy.clone()
    };
    assert!(app
        .federated_search("PolicyConflictCanary", &escalate_policy, Some(&intake))
        .is_err());

    // 3. include_domains omitting PrivateFileIntake MUST block FileIntake even when allow_private_files = true
    let domain_excluded_policy = FederatedRetrievalPolicy {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        audience: AudienceMode::OwnerInternal,
        target_is_cloud_llm: false,
        allow_private_files: true,
        authorized_file_projects: vec![proj_a.id.clone()],
        include_domains: vec![RetrievalDomain::ProjectKnowledge],
        max_per_domain: 10,
        allow_global_unassigned: true,
    };
    let excluded_res = app
        .federated_search("PolicyConflictCanary", &domain_excluded_policy, Some(&intake))
        .unwrap();
    assert!(excluded_res.hits.is_empty());
    assert!(!excluded_res
        .checked_domains
        .contains(&"private_file_intake".to_string()));
    assert!(excluded_res
        .blind_spots
        .contains(&"private_file_intake: excluded_by_policy".to_string()));
}

#[test]
fn p1_2_atomic_memory_reader_registration_prevents_forget_race() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let conv_owner = app.default_session().unwrap();
    app.import_conversation("conv-reader", None, "Reader", 100)
        .unwrap();
    app.accept("seed-req", "seed-msg", &conv_owner, "Seed atomic memory".into(), 101)
        .unwrap();
    app.accept(
        "reader-msg",
        "reader-msg",
        "conv-reader",
        "Earlier recall containing AtomicRaceCanary".into(),
        102,
    )
    .unwrap();

    let saved = app
        .assistant_memory_save(
            &conv_owner,
            "seed-req",
            &json!({
                "body": "AtomicRaceToken must never survive forget",
                "topic": "atomic-race",
                "scope": "global"
            }),
            103,
        )
        .unwrap();
    let mem_id = saved["id"].as_str().unwrap().to_string();

    // 1. Hold a BEGIN IMMEDIATE write transaction on a second SQLite connection to prove
    //    that memory selection + reader registration acquires BEGIN IMMEDIATE and cannot
    //    interleave with a concurrent forget/supersede writer.
    {
        let conn2 = rusqlite::Connection::open(&db_path).unwrap();
        conn2.execute_batch("BEGIN IMMEDIATE;").unwrap();
        assert!(
            app.federated_search(
                "AtomicRaceToken",
                &FederatedRetrievalPolicy::for_conversation("conv-reader", None),
                None,
            )
            .is_err(),
            "federated_search PersonalMemory must acquire BEGIN IMMEDIATE and serialize with writers"
        );
        assert!(
            app.assistant_memories_bounded("conv-reader", "AtomicRaceToken", 5)
                .is_err(),
            "assistant_memories_bounded must acquire BEGIN IMMEDIATE and serialize with writers"
        );
        assert!(
            app.assistant_context("conv-reader", "AtomicRaceToken").is_err(),
            "assistant_context must acquire BEGIN IMMEDIATE and serialize with writers"
        );
        let scope = KbSearchScope {
            conversation_id: Some("conv-reader".to_string()),
            ..Default::default()
        };
        assert!(
            app.kb_search_scoped("AtomicRaceToken", &scope, 5).is_err(),
            "kb_search_scoped with memory kinds must acquire BEGIN IMMEDIATE and serialize with writers"
        );
        conn2.execute_batch("ROLLBACK;").unwrap();
    }

    // 2. Once no writer holds BEGIN IMMEDIATE, federated_search atomically selects & registers reader
    let fed = app
        .federated_search(
            "AtomicRaceToken",
            &FederatedRetrievalPolicy::for_conversation("conv-reader", None),
            None,
        )
        .unwrap();
    assert_eq!(fed.hits.len(), 1);
    assert_eq!(fed.hits[0].attribution.doc_id, mem_id);
    assert_eq!(
        app.assistant_memory_readers_for_conversation("conv-reader")
            .unwrap(),
        vec![mem_id.clone()]
    );

    // 3. Reopening the app and executing forget observes the atomically registered reader
    //    and installs assistant_context_barriers on conv-reader.
    drop(app);
    let mut app = LocalApp::open(&db_path).unwrap();
    app.accept("forget-req", "forget-msg", &conv_owner, "Forget atomic memory".into(), 200)
        .unwrap();
    app.assistant_memory_forget(&conv_owner, "forget-req", &mem_id, 1)
        .unwrap();

    assert!(app.assistant_recall_boundary("conv-reader").unwrap() > 0);
    assert!(app
        .assistant_history_search("conv-reader", "AtomicRaceCanary")
        .unwrap()
        .is_empty());

    // 4. Subsequent kb_search_scoped / assistant_memories_bounded on forgotten memory returns nothing
    let scope = KbSearchScope {
        conversation_id: Some("conv-reader".to_string()),
        ..Default::default()
    };
    assert!(app
        .kb_search_scoped("AtomicRaceToken", &scope, 10)
        .unwrap()
        .is_empty());
    assert!(app
        .assistant_memories_bounded("conv-reader", "AtomicRaceToken", 10)
        .unwrap()
        .is_empty());
}

#[test]
fn r2_p0_2_deleted_companion_note_preserves_project_capture_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    let proj_b = app.create_project("proj-b", "Project Beta", 101).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 102)
        .unwrap();
    app.import_conversation("conv-b", Some(&proj_b.id), "Conv B", 103)
        .unwrap();
    let conv_personal = app.default_session().unwrap();

    // Create project-assigned capture via capture_with_project, then delete its companion note
    app.capture_with_project(
        "cap-del-note",
        None,
        "DeletedCompanionCanary alpha confidential plan",
        Some(&proj_a.id),
        None,
        110,
    )
    .unwrap();
    app.delete_note("note-cap-del-note", 111).unwrap();

    // Project B MUST NOT retrieve the capture via kb_search_scoped or federated_search
    let scope_b = KbSearchScope {
        conversation_id: Some("conv-b".to_string()),
        project_id: Some(proj_b.id.clone()),
        ..Default::default()
    };
    assert!(app
        .kb_search_scoped("DeletedCompanionCanary", &scope_b, 20)
        .unwrap()
        .is_empty());
    let fed_b = app
        .federated_search(
            "DeletedCompanionCanary",
            &FederatedRetrievalPolicy::for_conversation("conv-b", Some(proj_b.id.clone())),
            None,
        )
        .unwrap();
    assert!(fed_b.hits.is_empty());

    // Unassigned personal search MUST NOT retrieve the capture either
    let scope_p = KbSearchScope {
        conversation_id: Some(conv_personal.clone()),
        project_id: None,
        ..Default::default()
    };
    assert!(app
        .kb_search_scoped("DeletedCompanionCanary", &scope_p, 20)
        .unwrap()
        .is_empty());
    let fed_p = app
        .federated_search(
            "DeletedCompanionCanary",
            &FederatedRetrievalPolicy::for_conversation(&conv_personal, None),
            None,
        )
        .unwrap();
    assert!(fed_p.hits.is_empty());

    // Project A STILL owns and can retrieve the capture
    let fed_a = app
        .federated_search(
            "DeletedCompanionCanary",
            &FederatedRetrievalPolicy::for_conversation("conv-a", Some(proj_a.id.clone())),
            None,
        )
        .unwrap();
    let ids_a: Vec<&str> = fed_a
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert_eq!(ids_a, vec!["cap-del-note"]);
}

#[test]
fn r2_p0_4_companion_note_private_or_bottomline_strips_duplicate_capture_in_external_draft() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 101)
        .unwrap();

    // 1. Capture + companion note, later edited to mark the companion note #private
    app.capture_with_project(
        "cap-priv",
        None,
        "CompanionSensCanary private family schedule",
        Some(&proj_a.id),
        None,
        110,
    )
    .unwrap();
    app.upsert_note(
        "note-cap-priv",
        Some(&proj_a.id),
        None,
        "Private Schedule",
        "CompanionSensCanary private family schedule #private",
        &["capture:cap-priv".to_string()],
        111,
    )
    .unwrap();

    // 2. Capture + companion note, later tagged "bottomline" in tags_json only
    app.capture_with_project(
        "cap-bl",
        None,
        "CompanionSensCanary vendor floor 75k",
        Some(&proj_a.id),
        None,
        112,
    )
    .unwrap();
    app.upsert_note(
        "note-cap-bl",
        Some(&proj_a.id),
        None,
        "Vendor Pricing",
        "CompanionSensCanary vendor floor 75k",
        &["capture:cap-bl".to_string(), "bottomline".to_string()],
        113,
    )
    .unwrap();

    // 3. Clean capture + companion note for control
    app.capture_with_project(
        "cap-ok",
        None,
        "CompanionSensCanary public brochure outline",
        Some(&proj_a.id),
        None,
        114,
    )
    .unwrap();

    // ExternalDraft MUST strip BOTH the marked companion notes AND their duplicate captures
    let mut ext_policy =
        FederatedRetrievalPolicy::for_conversation("conv-a", Some(proj_a.id.clone()));
    ext_policy.audience = AudienceMode::ExternalDraft;
    let ext_res = app
        .federated_search("CompanionSensCanary", &ext_policy, None)
        .unwrap();
    let ext_ids: Vec<&str> = ext_res
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert!(ext_ids.contains(&"cap-ok"));
    assert!(ext_ids.contains(&"note-cap-ok"));
    assert!(!ext_ids.contains(&"cap-priv"));
    assert!(!ext_ids.contains(&"note-cap-priv"));
    assert!(!ext_ids.contains(&"cap-bl"));
    assert!(!ext_ids.contains(&"note-cap-bl"));
    assert!(ext_res.policy_summary["redacted_for_audience"].as_u64().unwrap() >= 4);

    // OwnerInternal still sees all of them
    let owner_policy =
        FederatedRetrievalPolicy::for_conversation("conv-a", Some(proj_a.id.clone()));
    let owner_res = app
        .federated_search("CompanionSensCanary", &owner_policy, None)
        .unwrap();
    let owner_ids: Vec<&str> = owner_res
        .hits
        .iter()
        .map(|h| h.attribution.doc_id.as_str())
        .collect();
    assert!(owner_ids.contains(&"cap-priv"));
    assert!(owner_ids.contains(&"note-cap-priv"));
    assert!(owner_ids.contains(&"cap-bl"));
    assert!(owner_ids.contains(&"note-cap-bl"));
}

#[test]
fn r2_p1_1_empty_include_domains_never_implicitly_enables_private_files() {
    let dir = tempfile::tempdir().unwrap();
    let intake_dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("kernel.sqlite");
    let mut app = LocalApp::open(&db_path).unwrap();

    let proj_a = app.create_project("proj-a", "Project Alpha", 100).unwrap();
    app.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 101)
        .unwrap();

    let mut intake = app.open_file_intake(intake_dir.path()).unwrap();
    intake
        .create_resource(&NewResource {
            id: "res-explicit-only".to_string(),
            project_id: Some(proj_a.id.clone()),
            canonical_name: "EmptyDomainsCanary_Alpha.pdf".to_string(),
            category: "doc".to_string(),
            sensitivity: SensitivityClass::LocalStandard,
            created_at: 200,
        })
        .unwrap();
    intake
        .record_version(&NewResourceVersion {
            id: "ver-explicit-only-1".to_string(),
            resource_id: "res-explicit-only".to_string(),
            parent_version_id: None,
            version_label: Some("V1".to_string()),
            content_sha256: sha256_hex("empty-domains"),
            byte_len: 512,
            artifact_version_ref: None,
            created_at: 201,
        })
        .unwrap();

    // include_domains = [] + allow_private_files = true + target_is_cloud_llm = false
    // MUST NOT implicitly enable PrivateFileIntake.
    let policy = FederatedRetrievalPolicy {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        audience: AudienceMode::OwnerInternal,
        target_is_cloud_llm: false,
        allow_private_files: true,
        authorized_file_projects: vec![proj_a.id.clone()],
        include_domains: Vec::new(),
        max_per_domain: 10,
        allow_global_unassigned: true,
    };
    let res = app
        .federated_search("EmptyDomainsCanary", &policy, Some(&intake))
        .unwrap();
    assert!(res.hits.is_empty());
    assert!(!res
        .checked_domains
        .contains(&"private_file_intake".to_string()));
    assert!(res
        .blind_spots
        .contains(&"private_file_intake: not_requested_in_domains".to_string()));
}

#[test]
fn r3_p0_2_replicated_companion_note_delete_preserves_project_capture_isolation() {
    use bob_kernel::pairing::{PairingInvitation, ProvenPairingPeer};
    let pin = sha256_hex("r3-pin");
    let pin_str = pin.as_str();

    let replica_dir = tempfile::tempdir().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let mut replica = LocalApp::open(&replica_dir.path().join("replica.sqlite")).unwrap();
    let mut home = LocalApp::open(&home_dir.path().join("home.sqlite")).unwrap();

    let home_id = home.device_id().to_owned();
    let replica_id = replica.device_id().to_owned();
    let replica_session = replica.default_session().unwrap();
    home.issue_pairing_invitation(
        &PairingInvitation {
            id: "inv-r3".into(),
            home_device_id: home_id.clone(),
            home_epoch: 1,
            home_identity_sha256: pin_str.into(),
            expires_at: 50_000,
        },
        &[7u8; 32],
        10,
    )
    .unwrap();
    home.propose_pairing_peer(
        "inv-r3",
        &[7u8; 32],
        &ProvenPairingPeer {
            device_id: replica_id.clone(),
            identity_sha256: pin_str.into(),
            public_key_ref: "replica-pub".into(),
        },
        20,
    )
    .unwrap();
    home.confirm_pairing_peer("inv-r3", &replica_id, pin_str, &replica_session, 60_000, true, 30)
        .unwrap();
    replica.bind_confirmed_home(&home_id, 1, pin_str, 35).unwrap();
    let ctx = home
        .authenticate_home_session(&home_id, 1, pin_str, &replica_session, 130)
        .unwrap();

    let proj_a = replica.create_project("proj-a", "Project Alpha", 100).unwrap();
    home.create_project("proj-a", "Project Alpha", 100).unwrap();
    let proj_b = home.create_project("proj-b", "Project Beta", 101).unwrap();
    home.import_conversation("conv-a", Some(&proj_a.id), "Conv A", 102)
        .unwrap();
    home.import_conversation("conv-b", Some(&proj_b.id), "Conv B", 103)
        .unwrap();

    // Replica creates a project-scoped capture + companion note, then deletes the note.
    replica
        .capture_with_project(
            "cap-rep-del",
            None,
            "ReplicatedDeleteCanary alpha confidential lease",
            Some(&proj_a.id),
            None,
            200,
        )
        .unwrap();
    replica.delete_note("note-cap-rep-del", 210).unwrap();

    // Replicate all pending personal ops from replica to home (capture upsert, note upsert, note delete).
    let entries = replica.pending_personal_op_syncs().unwrap();
    assert!(entries.len() >= 3);
    for entry in &entries {
        assert!(
            home.host_receive_replica_personal_op(&ctx, entry, 220)
                .unwrap()
                .accepted
        );
    }

    // Home Project B MUST NOT see the replicated Project A capture after companion note deletion.
    let policy_b = FederatedRetrievalPolicy {
        conversation_id: Some("conv-b".to_string()),
        project_id: Some(proj_b.id.clone()),
        audience: AudienceMode::OwnerInternal,
        target_is_cloud_llm: false,
        allow_private_files: false,
        authorized_file_projects: Vec::new(),
        include_domains: vec![RetrievalDomain::ProjectKnowledge],
        max_per_domain: 10,
        allow_global_unassigned: true,
    };
    let res_b = home
        .federated_search("ReplicatedDeleteCanary", &policy_b, None)
        .unwrap();
    assert!(
        res_b.hits.is_empty(),
        "Project B must not retrieve replicated Project A capture after companion note deletion"
    );

    // Home Project A MUST still see its own capture.
    let policy_a = FederatedRetrievalPolicy {
        conversation_id: Some("conv-a".to_string()),
        project_id: Some(proj_a.id.clone()),
        audience: AudienceMode::OwnerInternal,
        target_is_cloud_llm: false,
        allow_private_files: false,
        authorized_file_projects: Vec::new(),
        include_domains: vec![RetrievalDomain::ProjectKnowledge],
        max_per_domain: 10,
        allow_global_unassigned: true,
    };
    let res_a = home
        .federated_search("ReplicatedDeleteCanary", &policy_a, None)
        .unwrap();
    assert!(res_a
        .hits
        .iter()
        .any(|h| h.attribution.doc_id == "cap-rep-del"));
}
