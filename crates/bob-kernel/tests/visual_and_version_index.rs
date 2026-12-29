use bob_kernel::app::LocalApp;
use bob_kernel::federated_retrieval::{
    AudienceMode, DelegationMode, FederatedRetrievalPolicy, RecordClass, SensitivityLevel,
};
use bob_kernel::visual_and_version_index::{
    can_invoke_cloud_vision_extraction, normalize_commercial_duration_days,
    NegotiationClaimStatus, NegotiationTermEntry, VisualClueRecord, VisualClueSearchQuery,
    BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL, BLIND_SPOT_VISUAL_LOCAL_ONLY_CLOUD,
    BLIND_SPOT_VISUAL_RESTRICTED_CLOUD, BLIND_SPOT_VISUAL_RESTRICTED_EXTERNAL,
};

fn sha256_tag(tag: &str) -> String {
    let mut out = String::with_capacity(64);
    for b in tag.as_bytes() {
        out.push_str(&format!("{b:02x}"));
        if out.len() >= 64 {
            break;
        }
    }
    while out.len() < 64 {
        out.push('0');
    }
    out.truncate(64);
    out
}

#[test]
fn cloud_vision_gate_and_ephemeral_persistence_rules() {
    // Allowed combinations
    assert!(can_invoke_cloud_vision_extraction(
        true,
        DelegationMode::SavedArchive,
        SensitivityLevel::Public
    )
    .is_ok());
    assert!(can_invoke_cloud_vision_extraction(
        true,
        DelegationMode::StandingWatch,
        SensitivityLevel::ProjectInternal
    )
    .is_ok());

    // Blocked: local-only (allow_cloud_llm = false)
    let err_local = can_invoke_cloud_vision_extraction(
        false,
        DelegationMode::SavedArchive,
        SensitivityLevel::Public,
    )
    .unwrap_err();
    assert!(
        err_local.starts_with("CLOUD_VISION_BLOCKED:"),
        "unexpected error: {err_local}"
    );

    // Blocked: OnceEphemeral
    let err_ephem = can_invoke_cloud_vision_extraction(
        true,
        DelegationMode::OnceEphemeral,
        SensitivityLevel::Public,
    )
    .unwrap_err();
    assert!(
        err_ephem.starts_with("CLOUD_VISION_BLOCKED:"),
        "unexpected error: {err_ephem}"
    );

    // Blocked: Bottomline
    let err_bottomline = can_invoke_cloud_vision_extraction(
        true,
        DelegationMode::SavedArchive,
        SensitivityLevel::Bottomline,
    )
    .unwrap_err();
    assert!(
        err_bottomline.starts_with("CLOUD_VISION_BLOCKED:"),
        "unexpected error: {err_bottomline}"
    );

    // Blocked: PersonalPrivate
    let err_private = can_invoke_cloud_vision_extraction(
        true,
        DelegationMode::SavedArchive,
        SensitivityLevel::PersonalPrivate,
    )
    .unwrap_err();
    assert!(
        err_private.starts_with("CLOUD_VISION_BLOCKED:"),
        "unexpected error: {err_private}"
    );

    // Persistence gate: OnceEphemeral MUST NOT be persisted into visual_clue_records
    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();

    let ephemeral_clue = VisualClueRecord {
        id: "clue-ephem-1".to_string(),
        project_id: Some("proj-mall".to_string()),
        source_ref: "tmp/one-shot-photo.jpg".to_string(),
        origin_sha256: sha256_tag("ephem"),
        delegation_mode: DelegationMode::OnceEphemeral,
        sensitivity: SensitivityLevel::ProjectInternal,
        allow_cloud_llm: true,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深灰".to_string()],
        architectural_elements: vec!["门头".to_string()],
        lighting: vec!["暖光".to_string()],
        ocr_text: String::new(),
        caption_summary: "临时看图".to_string(),
        tags: vec!["ephemeral".to_string()],
        captured_at: 1000,
    };

    assert!(app.upsert_visual_clue(&ephemeral_clue).is_err());
    assert!(app.get_visual_clue("clue-ephem-1").unwrap().is_none());
}

#[test]
fn fuzzy_cjk_and_bilingual_visual_clue_search_with_pre_llm_gates() {
    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();

    // Target reference in proj-mall: dark metal facade with signage tucked under soffit
    let target_facade = VisualClueRecord {
        id: "clue-mall-soffit".to_string(),
        project_id: Some("proj-mall".to_string()),
        source_ref: "vault/mall/refs/dark_soffit_facade_01.jpg".to_string(),
        origin_sha256: sha256_tag("mall-soffit-01"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::ProjectInternal,
        allow_cloud_llm: true,
        materials: vec!["深色拉丝金属".to_string(), "氟碳铝板".to_string()],
        colors: vec!["深色".to_string(), "炭黑".to_string()],
        architectural_elements: vec![
            "门头".to_string(),
            "挑檐檐口".to_string(),
            "内藏招牌".to_string(),
        ],
        lighting: vec!["檐口暗藏洗墙暖光".to_string()],
        ocr_text: "ATELIER NOIR".to_string(),
        caption_summary: "深色金属门头，品牌招牌隐藏藏在挑檐檐口下方".to_string(),
        tags: vec!["旗舰店门头".to_string(), "商业立面参考".to_string()],
        captured_at: 2000,
    };

    // Unrelated light wood store in the same project
    let wood_facade = VisualClueRecord {
        id: "clue-mall-wood".to_string(),
        project_id: Some("proj-mall".to_string()),
        source_ref: "vault/mall/refs/bright_oak_cafe.jpg".to_string(),
        origin_sha256: sha256_tag("mall-wood-02"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::Public,
        allow_cloud_llm: true,
        materials: vec!["原木饰面".to_string(), "清玻璃".to_string()],
        colors: vec!["浅米色".to_string(), "暖白".to_string()],
        architectural_elements: vec!["落地玻璃窗".to_string(), "外摆区".to_string()],
        lighting: vec!["自然采光".to_string()],
        ocr_text: "SUNNY BAKERY".to_string(),
        caption_summary: "浅色原木风格烘焙店外摆立面".to_string(),
        tags: vec!["咖啡烘焙".to_string()],
        captured_at: 2001,
    };

    // Local-only sensitive reference in the same project (allow_cloud_llm = false)
    let local_only_facade = VisualClueRecord {
        id: "clue-mall-local-only".to_string(),
        project_id: Some("proj-mall".to_string()),
        source_ref: "vault/mall/private/unreleased_dark_metal_soffit.jpg".to_string(),
        origin_sha256: sha256_tag("mall-local-only-03"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::PersonalPrivate,
        allow_cloud_llm: false,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深色".to_string()],
        architectural_elements: vec!["门头".to_string(), "檐口".to_string(), "招牌".to_string()],
        lighting: vec!["背光".to_string()],
        ocr_text: "INTERNAL CONCEPT".to_string(),
        caption_summary: "深色金属门头招牌藏在檐口下未公开保密稿".to_string(),
        tags: vec!["保密方案".to_string()],
        captured_at: 2005,
    };

    // Same visual clues in a DIFFERENT project -> must NEVER leak into proj-mall
    let other_project_facade = VisualClueRecord {
        id: "clue-other-proj".to_string(),
        project_id: Some("proj-secret-other".to_string()),
        source_ref: "vault/other/dark_soffit.jpg".to_string(),
        origin_sha256: sha256_tag("other-proj-04"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::ProjectInternal,
        allow_cloud_llm: true,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深色".to_string()],
        architectural_elements: vec!["门头".to_string(), "檐口".to_string(), "招牌".to_string()],
        lighting: vec!["暖光".to_string()],
        ocr_text: "OTHER MALL".to_string(),
        caption_summary: "深色门头招牌藏在檐口下".to_string(),
        tags: vec!["其他项目".to_string()],
        captured_at: 2010,
    };

    // Global unassigned design reference (project_id = None)
    let unassigned_facade = VisualClueRecord {
        id: "clue-global-unassigned".to_string(),
        project_id: None,
        source_ref: "vault/global/tokyo_dark_soffit.jpg".to_string(),
        origin_sha256: sha256_tag("global-05"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::Public,
        allow_cloud_llm: true,
        materials: vec!["dark brushed metal".to_string()],
        colors: vec!["charcoal dark".to_string()],
        architectural_elements: vec!["minimalist facade".to_string(), "recessed soffit signage".to_string()],
        lighting: vec!["warm concealed led".to_string()],
        ocr_text: "GINZA FLAGSHIP".to_string(),
        caption_summary: "Dark metal storefront facade with recessed logo tucked under soffit".to_string(),
        tags: vec!["tokyo".to_string()],
        captured_at: 2002,
    };

    for rec in [
        &target_facade,
        &wood_facade,
        &local_only_facade,
        &other_project_facade,
        &unassigned_facade,
    ] {
        app.upsert_visual_clue(rec).unwrap();
    }

    // 1. Continuous CJK fuzzy query with target_is_cloud_llm = true:
    //    - Finds `clue-mall-soffit` with matched facets
    //    - Excludes `clue-other-proj` (cross-project isolation)
    //    - Excludes `clue-global-unassigned` (allow_global_unassigned = false)
    //    - Excludes `clue-mall-local-only` (allow_cloud_llm = false) AND reports blind spot!
    let res_cloud = app
        .search_visual_clues(&VisualClueSearchQuery {
            query: "深色门头招牌藏在檐口下".to_string(),
            project_id: Some("proj-mall".to_string()),
            allow_global_unassigned: false,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: true,
            limit: 10,
        })
        .unwrap();

    assert_eq!(res_cloud.hits.len(), 1, "expected only cloud-eligible proj-mall hit");
    assert_eq!(res_cloud.hits[0].record.id, "clue-mall-soffit");
    assert_eq!(res_cloud.hits[0].record_class, RecordClass::RawMaterial);
    assert!(res_cloud.hits[0].matched_facets.contains(&"colors".to_string()));
    assert!(res_cloud.hits[0].matched_facets.contains(&"materials".to_string()));
    assert!(res_cloud.hits[0]
        .matched_facets
        .contains(&"architectural_elements".to_string()));
    assert!(res_cloud
        .blind_spots
        .contains(&BLIND_SPOT_VISUAL_LOCAL_ONLY_CLOUD.to_string()));

    // 2. Local LLM query (target_is_cloud_llm = false, OwnerInternal) CAN see local-only record
    let res_local = app
        .search_visual_clues(&VisualClueSearchQuery {
            query: "深色 金属 门头 檐口".to_string(),
            project_id: Some("proj-mall".to_string()),
            allow_global_unassigned: false,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: false,
            limit: 10,
        })
        .unwrap();
    let local_ids: Vec<&str> = res_local.hits.iter().map(|h| h.record.id.as_str()).collect();
    assert!(local_ids.contains(&"clue-mall-soffit"));
    assert!(local_ids.contains(&"clue-mall-local-only"));
    assert!(!local_ids.contains(&"clue-other-proj"));
    assert!(res_local.blind_spots.is_empty());

    // 3. ExternalDraft strips PersonalPrivate even when target_is_cloud_llm = false!
    let res_external = app
        .search_visual_clues(&VisualClueSearchQuery {
            query: "深色 金属 门头 檐口".to_string(),
            project_id: Some("proj-mall".to_string()),
            allow_global_unassigned: false,
            audience: AudienceMode::ExternalDraft,
            target_is_cloud_llm: false,
            limit: 10,
        })
        .unwrap();
    let ext_ids: Vec<&str> = res_external.hits.iter().map(|h| h.record.id.as_str()).collect();
    assert!(ext_ids.contains(&"clue-mall-soffit"));
    assert!(!ext_ids.contains(&"clue-mall-local-only"));
    assert!(res_external
        .blind_spots
        .contains(&BLIND_SPOT_VISUAL_RESTRICTED_EXTERNAL.to_string()));

    // 4. English query `"dark metal facade soffit"` with allow_global_unassigned = true
    //    matches BOTH the English unassigned record AND the Chinese proj-mall record via bilingual synonyms!
    let res_en = app
        .search_visual_clues(&VisualClueSearchQuery {
            query: "dark metal facade soffit".to_string(),
            project_id: Some("proj-mall".to_string()),
            allow_global_unassigned: true,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: true,
            limit: 10,
        })
        .unwrap();
    let en_ids: Vec<&str> = res_en.hits.iter().map(|h| h.record.id.as_str()).collect();
    assert!(en_ids.contains(&"clue-global-unassigned"));
    assert!(en_ids.contains(&"clue-mall-soffit"));
    assert!(!en_ids.contains(&"clue-other-proj"));

    // 5. Adversarial FTS5 operator syntax does not fail
    let res_adv = app
        .search_visual_clues(&VisualClueSearchQuery {
            query: "深色* OR (门头): \"檐口\" -NOT ^".to_string(),
            project_id: Some("proj-mall".to_string()),
            allow_global_unassigned: false,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: true,
            limit: 10,
        })
        .unwrap();
    assert_eq!(res_adv.hits[0].record.id, "clue-mall-soffit");
}

#[test]
fn duration_normalization_covers_chinese_and_arabic_without_false_positives() {
    assert_eq!(normalize_commercial_duration_days("3个月"), Some(90.0));
    assert_eq!(normalize_commercial_duration_days("三个月"), Some(90.0));
    assert_eq!(normalize_commercial_duration_days("3 months"), Some(90.0));
    assert_eq!(normalize_commercial_duration_days("90天"), Some(90.0));
    assert_eq!(normalize_commercial_duration_days("九十天"), Some(90.0));
    assert_eq!(normalize_commercial_duration_days("90 days"), Some(90.0));
    assert_eq!(normalize_commercial_duration_days("半个月"), Some(15.0));
    assert_eq!(normalize_commercial_duration_days("半年"), Some(180.0));
    assert_eq!(normalize_commercial_duration_days("6个月"), Some(180.0));
    assert_eq!(normalize_commercial_duration_days("六个月"), Some(180.0));
    assert_eq!(normalize_commercial_duration_days("1年"), Some(365.0));
    assert_eq!(normalize_commercial_duration_days("一年"), Some(365.0));
    assert_eq!(normalize_commercial_duration_days("一个半月"), Some(45.0));
    assert_eq!(normalize_commercial_duration_days("底线最多60天"), Some(60.0));
    assert_eq!(normalize_commercial_duration_days("90天免租"), Some(90.0));
    assert_eq!(normalize_commercial_duration_days("三个月免租"), Some(90.0));

    // Must NOT misparse unit rent price "180元/平米/月" as a duration
    assert_eq!(normalize_commercial_duration_days("180元/平米/月"), None);
    assert_eq!(normalize_commercial_duration_days("无免租期"), None);
}

#[test]
fn commercial_negotiation_multiversion_timeline_cross_unit_search_and_bottomline_stripping() {
    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();

    // Step 1: Brand A initially proposes "三个月" rent-free (CounterpartyProposal)
    let v1 = app
        .record_negotiation_term(&NegotiationTermEntry {
            id: "neg-a-v1".to_string(),
            project_id: "proj-mall".to_string(),
            counterparty: "Brand A".to_string(),
            topic: "rent_free_period".to_string(),
            original_text: "品牌A首轮报价要求免租三个月".to_string(),
            original_value_text: "三个月".to_string(),
            normalized_unit: None,  // auto-normalized to "days"
            normalized_value: None, // auto-normalized to 90.0
            status: NegotiationClaimStatus::CounterpartyProposal,
            sensitivity: SensitivityLevel::ProjectInternal,
            proposed_by: "Brand A Leasing Director".to_string(),
            proposed_at: 1000,
            source_ref: "chat:wechat:2026-12-01#msg12".to_string(),
            supersedes_id: None,
        })
        .unwrap();
    assert_eq!(v1.original_value_text, "三个月");
    assert_eq!(v1.normalized_unit.as_deref(), Some("days"));
    assert_eq!(v1.normalized_value, Some(90.0));

    // Verify timeline BEFORE confirmation explicitly tags latest active as CounterpartyProposal (unconfirmed)
    let tl_initial = app
        .query_negotiation_timeline(
            "proj-mall",
            "Brand A",
            Some("rent_free_period"),
            AudienceMode::OwnerInternal,
        )
        .unwrap();
    assert_eq!(tl_initial.entries.len(), 1);
    assert_eq!(
        tl_initial.latest_active_status,
        Some(NegotiationClaimStatus::CounterpartyProposal)
    );
    assert!(!tl_initial.is_confirmed);
    assert_eq!(tl_initial.latest_record_class, Some(RecordClass::Claim));

    // Step 2: Internal team records a strict Bottomline ("底线最多60天")
    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-a-floor".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand A".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "内部测算底线最多60天，绝不能突破".to_string(),
        original_value_text: "底线最多60天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::InternalCounter,
        sensitivity: SensitivityLevel::Bottomline,
        proposed_by: "Owner GM".to_string(),
        proposed_at: 1100,
        source_ref: "internal_memo:2026-12-02#floor".to_string(),
        supersedes_id: None,
    })
    .unwrap();

    // Step 3: Brand A revises proposal to "75天", superseding v1
    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-a-v2".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand A".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "品牌A让步至75天免租期".to_string(),
        original_value_text: "75天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::CounterpartyProposal,
        sensitivity: SensitivityLevel::ProjectInternal,
        proposed_by: "Brand A Leasing Director".to_string(),
        proposed_at: 1200,
        source_ref: "email:2026-12-05#rev2".to_string(),
        supersedes_id: Some("neg-a-v1".to_string()),
    })
    .unwrap();

    // Cross-topic / cross-counterparty / cross-project supersedes MUST be rejected
    assert!(app
        .record_negotiation_term(&NegotiationTermEntry {
            id: "neg-bad-supersede".to_string(),
            project_id: "proj-mall".to_string(),
            counterparty: "Brand B".to_string(),
            topic: "rent_free_period".to_string(),
            original_text: "品牌B试图覆盖品牌A".to_string(),
            original_value_text: "60天".to_string(),
            normalized_unit: None,
            normalized_value: None,
            status: NegotiationClaimStatus::CounterpartyProposal,
            sensitivity: SensitivityLevel::ProjectInternal,
            proposed_by: "Brand B".to_string(),
            proposed_at: 1250,
            source_ref: "email:bad".to_string(),
            supersedes_id: Some("neg-a-v2".to_string()),
        })
        .is_err());

    // Step 4: Final signed agreement "60天" (ConfirmedFact), superseding v2
    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-a-v3-confirmed".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand A".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "双方正式确认免租期60天，写入意向书".to_string(),
        original_value_text: "60天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::ConfirmedFact,
        sensitivity: SensitivityLevel::ProjectInternal,
        proposed_by: "Joint LOI".to_string(),
        proposed_at: 1300,
        source_ref: "loi:brand_a_2026-12-10.pdf#p3".to_string(),
        supersedes_id: Some("neg-a-v2".to_string()),
    })
    .unwrap();

    // Duplicate ID must be rejected (immutability)
    assert!(app
        .record_negotiation_term(&NegotiationTermEntry {
            id: "neg-a-v1".to_string(),
            project_id: "proj-mall".to_string(),
            counterparty: "Brand A".to_string(),
            topic: "rent_free_period".to_string(),
            original_text: "篡改历史报价".to_string(),
            original_value_text: "10天".to_string(),
            normalized_unit: None,
            normalized_value: None,
            status: NegotiationClaimStatus::CounterpartyProposal,
            sensitivity: SensitivityLevel::ProjectInternal,
            proposed_by: "Tamper".to_string(),
            proposed_at: 1400,
            source_ref: "tamper".to_string(),
            supersedes_id: None,
        })
        .is_err());

    // Verify full OwnerInternal timeline preserves chronological order & verbatim wording
    let tl_owner = app
        .query_negotiation_timeline(
            "proj-mall",
            "Brand A",
            Some("rent_free_period"),
            AudienceMode::OwnerInternal,
        )
        .unwrap();
    assert_eq!(tl_owner.entries.len(), 4);
    assert_eq!(tl_owner.entries[0].id, "neg-a-v1");
    assert_eq!(tl_owner.entries[0].status, NegotiationClaimStatus::Superseded);
    assert_eq!(tl_owner.entries[0].original_value_text, "三个月");
    assert_eq!(
        tl_owner.entries[0].original_text,
        "品牌A首轮报价要求免租三个月"
    );
    assert_eq!(tl_owner.entries[1].id, "neg-a-floor");
    assert_eq!(tl_owner.entries[1].sensitivity, SensitivityLevel::Bottomline);
    assert_eq!(tl_owner.entries[2].id, "neg-a-v2");
    assert_eq!(tl_owner.entries[2].status, NegotiationClaimStatus::Superseded);
    assert_eq!(tl_owner.entries[3].id, "neg-a-v3-confirmed");
    assert_eq!(
        tl_owner.entries[3].status,
        NegotiationClaimStatus::ConfirmedFact
    );
    assert_eq!(
        tl_owner.latest_active_status,
        Some(NegotiationClaimStatus::ConfirmedFact)
    );
    assert!(tl_owner.is_confirmed);
    assert_eq!(
        tl_owner.latest_record_class,
        Some(RecordClass::ConfirmedFact)
    );
    assert!(tl_owner.blind_spots.is_empty());

    // Verify ExternalDraft timeline physically strips Bottomline & reports honest blind spot
    let tl_external = app
        .query_negotiation_timeline(
            "proj-mall",
            "Brand A",
            Some("rent_free_period"),
            AudienceMode::ExternalDraft,
        )
        .unwrap();
    assert_eq!(tl_external.entries.len(), 3);
    assert!(tl_external.entries.iter().all(|e| e.id != "neg-a-floor"));
    assert!(tl_external
        .entries
        .iter()
        .all(|e| e.sensitivity != SensitivityLevel::Bottomline));
    assert!(tl_external
        .blind_spots
        .contains(&BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL.to_string()));
    assert!(tl_external.is_confirmed);

    // Search "90天免租" cross-matches Brand A's verbatim "三个月" proposal via normalized_value == 90.0!
    let search_90_external = app
        .search_negotiation_terms("proj-mall", "90天免租", None, AudienceMode::ExternalDraft)
        .unwrap();
    assert!(!search_90_external.hits.is_empty());
    let top_hit = &search_90_external.hits[0];
    assert_eq!(top_hit.entry.id, "neg-a-v1");
    assert_eq!(top_hit.counterparty, "Brand A");
    assert_eq!(top_hit.original_value_text, "三个月");
    assert_eq!(top_hit.entry.normalized_value, Some(90.0));
    assert_eq!(top_hit.status, NegotiationClaimStatus::Superseded);
    assert!(!top_hit.is_confirmed);
    assert_eq!(top_hit.record_class, RecordClass::Claim);
    assert_eq!(top_hit.source_ref, "chat:wechat:2026-12-01#msg12");
    assert!(top_hit
        .match_reasons
        .contains(&"normalized_duration_exact".to_string()));

    // Confirmed 60-day entry is clearly distinguished as confirmed
    let confirmed_hit = search_90_external
        .hits
        .iter()
        .find(|h| h.entry.id == "neg-a-v3-confirmed")
        .expect("confirmed rent-free term should also match topic");
    assert_eq!(confirmed_hit.status, NegotiationClaimStatus::ConfirmedFact);
    assert!(confirmed_hit.is_confirmed);
    assert_eq!(confirmed_hit.record_class, RecordClass::ConfirmedFact);

    // ExternalDraft search MUST strip internal Bottomline and emit blind spot
    assert!(search_90_external
        .hits
        .iter()
        .all(|h| h.entry.id != "neg-a-floor"));
    assert!(search_90_external
        .blind_spots
        .contains(&BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL.to_string()));

    // min_days filter narrows to >= 80 days (returns only Brand A's 90-day "三个月" proposal)
    let search_min_days = app
        .search_negotiation_terms(
            "proj-mall",
            "90天免租",
            Some(80.0),
            AudienceMode::OwnerInternal,
        )
        .unwrap();
    assert_eq!(search_min_days.hits.len(), 1);
    assert_eq!(search_min_days.hits[0].entry.id, "neg-a-v1");
    assert_eq!(search_min_days.hits[0].original_value_text, "三个月");

    // Symmetric cross-unit check: Brand B proposes "90天", searching "三个月免租" finds it!
    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-b-v1".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand B".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "品牌B提议给90天免租".to_string(),
        original_value_text: "90天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::CounterpartyProposal,
        sensitivity: SensitivityLevel::ProjectInternal,
        proposed_by: "Brand B".to_string(),
        proposed_at: 1500,
        source_ref: "wechat:brand_b#01".to_string(),
        supersedes_id: None,
    })
    .unwrap();

    let search_3m = app
        .search_negotiation_terms(
            "proj-mall",
            "三个月免租",
            Some(85.0),
            AudienceMode::ExternalDraft,
        )
        .unwrap();
    let matched_ids: Vec<&str> = search_3m.hits.iter().map(|h| h.entry.id.as_str()).collect();
    assert!(matched_ids.contains(&"neg-a-v1"));
    assert!(matched_ids.contains(&"neg-b-v1"));
    let hit_b = search_3m
        .hits
        .iter()
        .find(|h| h.entry.id == "neg-b-v1")
        .unwrap();
    assert_eq!(hit_b.original_value_text, "90天");
    assert_eq!(hit_b.status, NegotiationClaimStatus::CounterpartyProposal);
    assert!(!hit_b.is_confirmed);
}

#[test]
fn visual_clues_and_negotiation_terms_never_leak_into_kb_fts() {
    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();

    let visual_sentinel = "ZXQ_VISUAL_SOFFIT_SENTINEL_991";
    let negotiation_sentinel = "ZXQ_NEGOTIATION_BOTTOMLINE_SENTINEL_882";

    app.upsert_visual_clue(&VisualClueRecord {
        id: "clue-isolation-1".to_string(),
        project_id: Some("proj-iso".to_string()),
        source_ref: "private/ref_iso.png".to_string(),
        origin_sha256: sha256_tag("iso-visual"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::PersonalPrivate,
        allow_cloud_llm: false,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深色".to_string()],
        architectural_elements: vec!["门头".to_string()],
        lighting: vec![],
        ocr_text: visual_sentinel.to_string(),
        caption_summary: format!("isolated visual clue {visual_sentinel}"),
        tags: vec![visual_sentinel.to_string()],
        captured_at: 3000,
    })
    .unwrap();

    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-isolation-1".to_string(),
        project_id: "proj-iso".to_string(),
        counterparty: "Brand ISO".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: format!("内部绝对底线 {negotiation_sentinel} 最多60天"),
        original_value_text: "60天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::InternalCounter,
        sensitivity: SensitivityLevel::Bottomline,
        proposed_by: "Owner".to_string(),
        proposed_at: 3001,
        source_ref: "memo:iso".to_string(),
        supersedes_id: None,
    })
    .unwrap();

    // Even after a full KB FTS rebuild, ZERO entries may leak into kb_fts or generic federated_search.
    app.rebuild_or_sync_kb_index().unwrap();

    assert!(app.kb_search(visual_sentinel, 10).unwrap().is_empty());
    assert!(app.kb_search(negotiation_sentinel, 10).unwrap().is_empty());

    let fed_visual = app
        .federated_search(visual_sentinel, &FederatedRetrievalPolicy::default(), None)
        .unwrap();
    assert!(fed_visual.hits.is_empty());

    let fed_neg = app
        .federated_search(
            negotiation_sentinel,
            &FederatedRetrievalPolicy::default(),
            None,
        )
        .unwrap();
    assert!(fed_neg.hits.is_empty());
}

#[test]
fn p0_owner_internal_cloud_query_never_returns_bottomline_or_private_visual_clues() {
    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();

    // Allowed ProjectInternal record
    app.upsert_visual_clue(&VisualClueRecord {
        id: "clue-ok".to_string(),
        project_id: Some("proj-mall".to_string()),
        source_ref: "vault/mall/ok_facade.jpg".to_string(),
        origin_sha256: sha256_tag("p0-ok"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::ProjectInternal,
        allow_cloud_llm: true,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深色".to_string()],
        architectural_elements: vec!["门头".to_string(), "檐口".to_string()],
        lighting: vec![],
        ocr_text: String::new(),
        caption_summary: "深色金属门头檐口参考".to_string(),
        tags: vec![],
        captured_at: 4000,
    })
    .unwrap();

    // Restricted Bottomline record with allow_cloud_llm = true (must STILL be blocked for cloud!)
    app.upsert_visual_clue(&VisualClueRecord {
        id: "clue-bottomline-cloud-flag".to_string(),
        project_id: Some("proj-mall".to_string()),
        source_ref: "vault/mall/bottomline_bid.jpg".to_string(),
        origin_sha256: sha256_tag("p0-bottomline"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::Bottomline,
        allow_cloud_llm: true,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深色".to_string()],
        architectural_elements: vec!["门头".to_string(), "檐口".to_string()],
        lighting: vec![],
        ocr_text: "BOTTOMLINE COST SHEET".to_string(),
        caption_summary: "深色金属门头檐口底价方案".to_string(),
        tags: vec![],
        captured_at: 4001,
    })
    .unwrap();

    // Restricted PersonalPrivate record with allow_cloud_llm = true (must STILL be blocked for cloud!)
    app.upsert_visual_clue(&VisualClueRecord {
        id: "clue-private-cloud-flag".to_string(),
        project_id: Some("proj-mall".to_string()),
        source_ref: "vault/mall/private_photo.jpg".to_string(),
        origin_sha256: sha256_tag("p0-private"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::PersonalPrivate,
        allow_cloud_llm: true,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深色".to_string()],
        architectural_elements: vec!["门头".to_string(), "檐口".to_string()],
        lighting: vec![],
        ocr_text: "PERSONAL PRIVATE".to_string(),
        caption_summary: "深色金属门头檐口私人相册".to_string(),
        tags: vec![],
        captured_at: 4002,
    })
    .unwrap();

    // OwnerInternal + target_is_cloud_llm = true MUST hard-exclude both restricted records
    let cloud_res = app
        .search_visual_clues(&VisualClueSearchQuery {
            query: "深色金属门头檐口".to_string(),
            project_id: Some("proj-mall".to_string()),
            allow_global_unassigned: false,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: true,
            limit: 10,
        })
        .unwrap();

    let cloud_ids: Vec<&str> = cloud_res.hits.iter().map(|h| h.record.id.as_str()).collect();
    assert_eq!(cloud_ids, vec!["clue-ok"]);
    assert!(cloud_res
        .blind_spots
        .contains(&BLIND_SPOT_VISUAL_RESTRICTED_CLOUD.to_string()));

    // OwnerInternal + target_is_cloud_llm = false (local model) CAN still access them
    let local_res = app
        .search_visual_clues(&VisualClueSearchQuery {
            query: "深色金属门头檐口".to_string(),
            project_id: Some("proj-mall".to_string()),
            allow_global_unassigned: false,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: false,
            limit: 10,
        })
        .unwrap();
    let local_ids: Vec<&str> = local_res.hits.iter().map(|h| h.record.id.as_str()).collect();
    assert!(local_ids.contains(&"clue-ok"));
    assert!(local_ids.contains(&"clue-bottomline-cloud-flag"));
    assert!(local_ids.contains(&"clue-private-cloud-flag"));
    assert!(local_res.blind_spots.is_empty());
}

#[test]
fn p1_cross_project_inserts_do_not_alter_project_a_visual_scores() {
    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();

    app.upsert_visual_clue(&VisualClueRecord {
        id: "proj-a-1".to_string(),
        project_id: Some("proj-a".to_string()),
        source_ref: "a/1.jpg".to_string(),
        origin_sha256: sha256_tag("pa-1"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::ProjectInternal,
        allow_cloud_llm: true,
        materials: vec!["深色金属".to_string()],
        colors: vec!["深色".to_string()],
        architectural_elements: vec!["门头".to_string(), "檐口".to_string()],
        lighting: vec!["暖光".to_string()],
        ocr_text: String::new(),
        caption_summary: "深色金属门头檐口招牌".to_string(),
        tags: vec!["旗舰店".to_string()],
        captured_at: 5000,
    })
    .unwrap();

    app.upsert_visual_clue(&VisualClueRecord {
        id: "proj-a-2".to_string(),
        project_id: Some("proj-a".to_string()),
        source_ref: "a/2.jpg".to_string(),
        origin_sha256: sha256_tag("pa-2"),
        delegation_mode: DelegationMode::SavedArchive,
        sensitivity: SensitivityLevel::ProjectInternal,
        allow_cloud_llm: true,
        materials: vec!["拉丝铝板".to_string()],
        colors: vec!["深灰".to_string()],
        architectural_elements: vec!["檐口".to_string()],
        lighting: vec![],
        ocr_text: String::new(),
        caption_summary: "简约檐口立面".to_string(),
        tags: vec![],
        captured_at: 5001,
    })
    .unwrap();

    let query = VisualClueSearchQuery {
        query: "深色 金属 门头 檐口".to_string(),
        project_id: Some("proj-a".to_string()),
        allow_global_unassigned: false,
        audience: AudienceMode::OwnerInternal,
        target_is_cloud_llm: true,
        limit: 10,
    };

    let before = app.search_visual_clues(&query).unwrap();
    let before_sig: Vec<(String, u64)> = before
        .hits
        .iter()
        .map(|h| (h.record.id.clone(), h.score.to_bits()))
        .collect();
    assert_eq!(before_sig.len(), 2);

    // Insert 20 heavily matching records into Project B
    for i in 0..20 {
        app.upsert_visual_clue(&VisualClueRecord {
            id: format!("proj-b-{i}"),
            project_id: Some("proj-b".to_string()),
            source_ref: format!("b/{i}.jpg"),
            origin_sha256: sha256_tag(&format!("pb-{i}")),
            delegation_mode: DelegationMode::SavedArchive,
            sensitivity: SensitivityLevel::ProjectInternal,
            allow_cloud_llm: true,
            materials: vec!["深色金属".to_string(), "深色金属".to_string()],
            colors: vec!["深色".to_string()],
            architectural_elements: vec!["门头".to_string(), "檐口".to_string(), "招牌".to_string()],
            lighting: vec!["暖光".to_string()],
            ocr_text: "深色金属门头檐口".to_string(),
            caption_summary: format!("项目B第{i}张深色金属门头檐口招牌参考"),
            tags: vec!["深色".to_string(), "门头".to_string()],
            captured_at: 6000 + i,
        })
        .unwrap();
    }

    let after = app.search_visual_clues(&query).unwrap();
    let after_sig: Vec<(String, u64)> = after
        .hits
        .iter()
        .map(|h| (h.record.id.clone(), h.score.to_bits()))
        .collect();

    assert_eq!(
        before_sig, after_sig,
        "Project A hit ordering and bit-for-bit scores MUST NOT change when Project B changes"
    );
}

#[test]
fn p1_and_p2_calendar_dates_compound_durations_prose_safety_and_supersession_hardening() {
    // 1. Calendar dates MUST return None (never 2026 * 365 = 739,490 days!)
    assert_eq!(normalize_commercial_duration_days("2026年12月31日"), None);
    assert_eq!(normalize_commercial_duration_days("2026年12月31号"), None);
    assert_eq!(normalize_commercial_duration_days("2026年12月"), None);
    assert_eq!(normalize_commercial_duration_days("2026年"), None);
    assert_eq!(normalize_commercial_duration_days("12月31日"), None);
    assert_eq!(
        normalize_commercial_duration_days("二〇二六年十二月三十一日"),
        None
    );
    assert_eq!(normalize_commercial_duration_days("十二月三十一日"), None);

    // 2. Compound durations sum components accurately
    assert_eq!(normalize_commercial_duration_days("1年6个月"), Some(545.0));
    assert_eq!(
        normalize_commercial_duration_days("一年六个月"),
        Some(545.0)
    );
    assert_eq!(normalize_commercial_duration_days("一年半"), Some(547.5));
    assert_eq!(normalize_commercial_duration_days("2个月15天"), Some(75.0));
    assert_eq!(
        normalize_commercial_duration_days("两个月零十五天"),
        Some(75.0)
    );
    assert_eq!(
        normalize_commercial_duration_days("1 year 3 months"),
        Some(455.0)
    );
    assert_eq!(
        normalize_commercial_duration_days("1 year and 3 months"),
        Some(455.0)
    );

    let dir = tempfile::tempdir().unwrap();
    let app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();

    // 3. Prose dates/durations inside `original_text` MUST NOT corrupt `normalized_value`
    //    when `original_value_text` is not a duration (e.g. a rent rate).
    let rent_rate = app
        .record_negotiation_term(&NegotiationTermEntry {
            id: "neg-rent-prose".to_string(),
            project_id: "proj-mall".to_string(),
            counterparty: "Brand C".to_string(),
            topic: "rent_rate".to_string(),
            original_text: "2026年12月31日前签约有效，租期3年，首年租金180元/平米/月".to_string(),
            original_value_text: "180元/平米/月".to_string(),
            normalized_unit: None,
            normalized_value: None,
            status: NegotiationClaimStatus::CounterpartyProposal,
            sensitivity: SensitivityLevel::ProjectInternal,
            proposed_by: "Brand C".to_string(),
            proposed_at: 2000,
            source_ref: "email:brand_c#01".to_string(),
            supersedes_id: None,
        })
        .unwrap();
    assert_eq!(rent_rate.normalized_unit, None);
    assert_eq!(rent_rate.normalized_value, None);

    // 4. Duplicate supersession & superseding a Withdrawn entry MUST be rejected
    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-c-v1".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand C".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "首轮免租1年6个月".to_string(),
        original_value_text: "1年6个月".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::CounterpartyProposal,
        sensitivity: SensitivityLevel::ProjectInternal,
        proposed_by: "Brand C".to_string(),
        proposed_at: 2100,
        source_ref: "email:brand_c#02".to_string(),
        supersedes_id: None,
    })
    .unwrap();

    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-c-v2".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand C".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "二轮调整为2个月15天".to_string(),
        original_value_text: "2个月15天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::CounterpartyProposal,
        sensitivity: SensitivityLevel::ProjectInternal,
        proposed_by: "Brand C".to_string(),
        proposed_at: 2200,
        source_ref: "email:brand_c#03".to_string(),
        supersedes_id: Some("neg-c-v1".to_string()),
    })
    .unwrap();

    // Branching supersession of already-Superseded `neg-c-v1` MUST fail!
    assert!(app
        .record_negotiation_term(&NegotiationTermEntry {
            id: "neg-c-v2-branch".to_string(),
            project_id: "proj-mall".to_string(),
            counterparty: "Brand C".to_string(),
            topic: "rent_free_period".to_string(),
            original_text: "试图分叉覆盖已过期的v1".to_string(),
            original_value_text: "60天".to_string(),
            normalized_unit: None,
            normalized_value: None,
            status: NegotiationClaimStatus::CounterpartyProposal,
            sensitivity: SensitivityLevel::ProjectInternal,
            proposed_by: "Brand C".to_string(),
            proposed_at: 2250,
            source_ref: "email:brand_c#branch".to_string(),
            supersedes_id: Some("neg-c-v1".to_string()),
        })
        .is_err());

    // Superseding a Withdrawn predecessor MUST also fail!
    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-c-withdrawn".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand C".to_string(),
        topic: "fitout_allowance".to_string(),
        original_text: "撤回的装修补贴提议".to_string(),
        original_value_text: "30天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::Withdrawn,
        sensitivity: SensitivityLevel::ProjectInternal,
        proposed_by: "Brand C".to_string(),
        proposed_at: 2300,
        source_ref: "email:brand_c#withdrawn".to_string(),
        supersedes_id: None,
    })
    .unwrap();
    assert!(app
        .record_negotiation_term(&NegotiationTermEntry {
            id: "neg-c-after-withdrawn".to_string(),
            project_id: "proj-mall".to_string(),
            counterparty: "Brand C".to_string(),
            topic: "fitout_allowance".to_string(),
            original_text: "试图覆盖已撤回条款".to_string(),
            original_value_text: "15天".to_string(),
            normalized_unit: None,
            normalized_value: None,
            status: NegotiationClaimStatus::CounterpartyProposal,
            sensitivity: SensitivityLevel::ProjectInternal,
            proposed_by: "Brand C".to_string(),
            proposed_at: 2350,
            source_ref: "email:brand_c#after-withdrawn".to_string(),
            supersedes_id: Some("neg-c-withdrawn".to_string()),
        })
        .is_err());

    // 5. ExternalDraft MUST redact `supersedes_id` when it points to a stripped Bottomline entry!
    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-d-secret-floor".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand D".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "内部绝密底线45天免租".to_string(),
        original_value_text: "45天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::InternalCounter,
        sensitivity: SensitivityLevel::Bottomline,
        proposed_by: "Owner GM".to_string(),
        proposed_at: 2400,
        source_ref: "memo:secret_floor".to_string(),
        supersedes_id: None,
    })
    .unwrap();

    app.record_negotiation_term(&NegotiationTermEntry {
        id: "neg-d-external-offer".to_string(),
        project_id: "proj-mall".to_string(),
        counterparty: "Brand D".to_string(),
        topic: "rent_free_period".to_string(),
        original_text: "对外正式确认免租45天".to_string(),
        original_value_text: "45天".to_string(),
        normalized_unit: None,
        normalized_value: None,
        status: NegotiationClaimStatus::ConfirmedFact,
        sensitivity: SensitivityLevel::ProjectInternal,
        proposed_by: "Leasing Team".to_string(),
        proposed_at: 2500,
        source_ref: "loi:brand_d".to_string(),
        supersedes_id: Some("neg-d-secret-floor".to_string()),
    })
    .unwrap();

    // OwnerInternal still sees the predecessor and its link
    let tl_owner = app
        .query_negotiation_timeline(
            "proj-mall",
            "Brand D",
            Some("rent_free_period"),
            AudienceMode::OwnerInternal,
        )
        .unwrap();
    assert_eq!(tl_owner.entries.len(), 2);
    assert_eq!(
        tl_owner.entries[1].supersedes_id.as_deref(),
        Some("neg-d-secret-floor")
    );

    // ExternalDraft strips `neg-d-secret-floor` AND redacts `supersedes_id` on `neg-d-external-offer`
    let tl_ext = app
        .query_negotiation_timeline(
            "proj-mall",
            "Brand D",
            Some("rent_free_period"),
            AudienceMode::ExternalDraft,
        )
        .unwrap();
    assert_eq!(tl_ext.entries.len(), 1);
    assert_eq!(tl_ext.entries[0].id, "neg-d-external-offer");
    assert_eq!(tl_ext.entries[0].supersedes_id, None);
    assert_eq!(
        tl_ext.latest_active.as_ref().and_then(|e| e.supersedes_id.as_deref()),
        None
    );
    assert!(tl_ext
        .blind_spots
        .contains(&BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL.to_string()));

    // Same redaction in `search_negotiation_terms` under ExternalDraft
    let search_ext = app
        .search_negotiation_terms("proj-mall", "45天免租", None, AudienceMode::ExternalDraft)
        .unwrap();
    let hit_d = search_ext
        .hits
        .iter()
        .find(|h| h.entry.id == "neg-d-external-offer")
        .expect("external offer should be found");
    assert_eq!(hit_d.entry.supersedes_id, None);
    assert!(search_ext
        .hits
        .iter()
        .all(|h| h.entry.id != "neg-d-secret-floor"));
    assert!(search_ext
        .blind_spots
        .contains(&BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL.to_string()));
}
