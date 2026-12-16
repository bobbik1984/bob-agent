use super::*;
use bob_kernel::{
    direct_provider::DirectProviderProfile,
    file_intake::{IntakeItem, ProjectChoice},
    outbox::digest,
    spark_inbox::TriageDestination,
};

fn profile(name: &str) -> DirectProviderProfile {
    DirectProviderProfile {
        id: name.into(),
        provider_kind: "fake".into(),
        label: name.into(),
        base_url: String::new(),
        model_id: name.into(),
        api_key_slot: String::new(),
        api_key_configured: false,
        enabled: true,
        last_check_status: String::new(),
        last_check_reason: String::new(),
        last_checked_at: None,
        updated_at: 0,
    }
}

#[test]
fn file_intake_stays_out_of_triage_and_implementation_check_including_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&tmp.path().join("ordinary.db")).unwrap();
    let mut files = app.open_file_intake(tmp.path()).unwrap();
    let private = IntakeItem {
        id: "privateId".into(),
        batch_id: "privateBatch".into(),
        source_ref: "privateSource/privatePath".into(),
        file_name: "privateFile.pdf".into(),
        content_sha256: digest(b"private"),
        byte_len: 7,
        received_at: 12,
        project: ProjectChoice::Manual("privateProject".into()),
    };
    files.record(&private).unwrap();
    assert!(files.get(&private.id).unwrap().is_some());
    assert!(sparks_from_inbox(&app.list_inbox(Some("unsorted")).unwrap()).is_empty());
    assert!(app.list_inbox(Some("sorted")).unwrap().is_empty());

    // With only a private receipt, even the real handlers must stop before
    // provider lookup. No vault or network is needed for this test.
    let state = Arc::new(Mutex::new(NodeContext {
        app,
        runtime: ModelHubRuntime::new(tmp.path().to_owned(), Box::new(NoSecrets)),
        online: OnlineWorkState::default(),
        online_store_path: tmp.path().join("unused.json"),
        static_dir: None,
    }));
    assert_eq!(
        draft(&state, &json!({"regenerate":true})).unwrap()["status"],
        "empty"
    );
    assert_eq!(
        check_implemented(&state, &json!({"captureIds":[private.id]})).unwrap()["checked"],
        0
    );
    let mut app = Arc::into_inner(state).unwrap().into_inner().unwrap().app;
    app.create_capture("normal", None, "publicUnsorted", 14)
        .unwrap();
    app.create_capture("sorted", None, "publicSorted", 15)
        .unwrap();
    let dest = TriageDestination {
        kind: "project_todo".into(),
        ref_id: Some("publicProject".into()),
        label: Some("Public".into()),
    };
    app.set_capture_triage("sorted", Some(&dest), None, 0, 16)
        .unwrap();
    let sparks = sparks_from_inbox(&app.list_inbox(Some("unsorted")).unwrap());
    let schedules = bob_runtime::assistant::schedule_catalog_for_prompt(&app);
    let draft = triage_prompt(&sparks, &[], &schedules, 17);
    let sorted = app.list_inbox(Some("sorted")).unwrap();
    let check = implementation_prompt(&sorted, &HashMap::new());
    let (main, flash, fallback) = (profile("main"), profile("flash"), profile("fallback"));
    for (prompt, expected) in [(draft, "publicUnsorted"), (check, "publicSorted")] {
        let mut attempts = Vec::new();
        let result = try_triage_profiles([&main, &flash, &fallback], &prompt, |p, body| {
            attempts.push(p.model_id.clone());
            assert!(body.contains(expected));
            for needle in [
                "privateId",
                "privateBatch",
                "privateSource",
                "privatePath",
                "privateFile",
                "privateProject",
                &private.content_sha256,
            ] {
                assert!(
                    !body.contains(needle),
                    "private data reached a model request"
                );
            }
            if p.model_id == "fallback" {
                Ok("{}".to_owned())
            } else {
                Err("FAKE_OFFLINE")
            }
        })
        .unwrap();
        assert_eq!(result.1, "fallback");
        assert_eq!(attempts, ["main", "flash", "fallback"]);
    }
}

struct NoSecrets;
impl bob_runtime::SecretStore for NoSecrets {
    fn get(&self, _: &str) -> Result<String, &'static str> {
        panic!("unexpected secret lookup")
    }
    fn set(&self, _: &str, _: &str) -> Result<(), &'static str> {
        panic!("unexpected secret write")
    }
    fn clear(&self, _: &str) -> Result<(), &'static str> {
        panic!("unexpected secret removal")
    }
}
