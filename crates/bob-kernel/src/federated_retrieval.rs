//! Multi-domain read-only federated retrieval with Pre-LLM authorization filtering
//! (`BOB-D-022` + `BOB-D-025` + `GENOME §07.4`).
//!
//! Preserves physical storage isolation:
//! - `WP-U1` (`file-intake.sqlite3`) metadata is NEVER inserted into generic `kb_fts`.
//! - `FileIntake` is queried read-only ONLY when explicitly passed AND authorized
//!   AND `target_is_cloud_llm == false`.
//! - `ExternalDraft` hard-filters `Bottomline` and `PersonalPrivate` items before
//!   returning results (and before recording `assistant_memory_readers`).
//! - Unchecked or blocked domains are always honestly reported in `blind_spots`.

use crate::app::LocalApp;
use crate::assistant_context::{assistant_memories_rows_in_conn, record_memory_readers_in_conn};
use crate::file_intake::{FileIntake, ResourceSearchQuery, SensitivityClass};
use crate::kb_search::{
    extract_entity_tags, resolve_effective_project_id_in_conn, KbSearchScope,
};
use crate::outbox::Result;
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalDomain {
    PersonalMemory,
    PrivateFileIntake,
    ProjectKnowledge,
    PersonalOps,
    AuthorizedSource,
}

impl RetrievalDomain {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PersonalMemory => "personal_memory",
            Self::PrivateFileIntake => "private_file_intake",
            Self::ProjectKnowledge => "project_knowledge",
            Self::PersonalOps => "personal_ops",
            Self::AuthorizedSource => "authorized_source",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordClass {
    RawMaterial,
    Claim,
    ConfirmedFact,
    Memory,
    Task,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitivityLevel {
    Public,
    ProjectInternal,
    Bottomline,
    PersonalPrivate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudienceMode {
    OwnerInternal,
    ExternalDraft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationMode {
    OnceEphemeral,
    SavedArchive,
    StandingWatch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FederatedRetrievalPolicy {
    pub conversation_id: Option<String>,
    pub project_id: Option<String>,
    pub audience: AudienceMode,
    pub target_is_cloud_llm: bool,
    pub allow_private_files: bool,
    pub authorized_file_projects: Vec<String>,
    pub include_domains: Vec<RetrievalDomain>,
    pub max_per_domain: usize,
    /// Whether truly unassigned global/personal KB records are included.
    /// Records with dangling or conflicting ownership are ALWAYS denied.
    #[serde(default = "default_true")]
    pub allow_global_unassigned: bool,
}

impl Default for FederatedRetrievalPolicy {
    fn default() -> Self {
        Self {
            conversation_id: None,
            project_id: None,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: true,
            allow_private_files: false,
            authorized_file_projects: Vec::new(),
            include_domains: vec![
                RetrievalDomain::PersonalMemory,
                RetrievalDomain::ProjectKnowledge,
                RetrievalDomain::PersonalOps,
            ],
            max_per_domain: 10,
            allow_global_unassigned: true,
        }
    }
}

impl FederatedRetrievalPolicy {
    /// Fail-closed default policy for a cloud-backed conversation.
    pub fn for_conversation(conversation_id: impl Into<String>, project_id: Option<String>) -> Self {
        Self {
            conversation_id: Some(conversation_id.into()),
            project_id,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceAttribution {
    pub domain: RetrievalDomain,
    pub doc_id: String,
    pub doc_kind: String,
    pub source_ref: Option<String>,
    pub project_id: Option<String>,
    pub record_class: RecordClass,
    pub sensitivity: SensitivityLevel,
    pub version: Option<i64>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FederatedHit {
    pub title: String,
    pub snippet: String,
    pub score: f64,
    pub attribution: SourceAttribution,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FederatedRetrievalResult {
    pub hits: Vec<FederatedHit>,
    pub checked_domains: Vec<String>,
    pub blind_spots: Vec<String>,
    pub policy_summary: Value,
}

const BOTTOMLINE_MARKERS: &[&str] = &[
    "bottomline",
    "bottom-line",
    "bottom_line",
    "confidential",
    "secret",
    "topsecret",
    "底线",
    "谈判底线",
    "机密",
    "绝密",
    "保密",
];

const PRIVATE_MARKERS: &[&str] = &[
    "private",
    "personal_private",
    "personal-private",
    "pii",
    "隐私",
    "私人",
    "个人隐私",
    "私密",
];

const PUBLIC_MARKERS: &[&str] = &["public", "公开", "对外"];

fn normalize_tag(raw: &str) -> String {
    raw.trim().trim_start_matches('#').to_lowercase()
}

fn is_bottomline_tag(tag: &str) -> bool {
    let norm = normalize_tag(tag);
    BOTTOMLINE_MARKERS.iter().any(|m| norm == *m)
}

fn is_private_tag(tag: &str) -> bool {
    let norm = normalize_tag(tag);
    PRIVATE_MARKERS.iter().any(|m| norm == *m)
}

fn is_public_tag(tag: &str) -> bool {
    let norm = normalize_tag(tag);
    PUBLIC_MARKERS.iter().any(|m| norm == *m)
}

/// Classifies sensitivity from explicit tags, `#markers` in title/body/topic,
/// and base record sensitivity. Restrictive classification always wins.
pub fn classify_sensitivity(
    title: &str,
    full_body: &str,
    explicit_tags: &[String],
    base: SensitivityLevel,
) -> SensitivityLevel {
    let combined = format!("{title} {full_body}");
    let (inline_tags, _) = extract_entity_tags(&combined);
    let mut all_tags: Vec<String> = Vec::with_capacity(explicit_tags.len() + inline_tags.len());
    for t in explicit_tags {
        all_tags.push(t.clone());
    }
    for t in inline_tags {
        all_tags.push(t);
    }

    if all_tags.iter().any(|t| is_bottomline_tag(t)) || base == SensitivityLevel::Bottomline {
        return SensitivityLevel::Bottomline;
    }
    if all_tags.iter().any(|t| is_private_tag(t)) || base == SensitivityLevel::PersonalPrivate {
        return SensitivityLevel::PersonalPrivate;
    }
    if all_tags.iter().any(|t| is_public_tag(t)) {
        return SensitivityLevel::Public;
    }
    base
}

pub(crate) fn classify_memory_sensitivity(topic: &str, body: &str) -> SensitivityLevel {
    let topic_tags: Vec<String> = topic
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .collect();
    classify_sensitivity(topic, body, &topic_tags, SensitivityLevel::ProjectInternal)
}

pub(crate) fn is_blocked_for_audience(audience: AudienceMode, sensitivity: SensitivityLevel) -> bool {
    match audience {
        AudienceMode::OwnerInternal => false,
        AudienceMode::ExternalDraft => matches!(
            sensitivity,
            SensitivityLevel::Bottomline | SensitivityLevel::PersonalPrivate
        ),
    }
}

fn domain_requested(policy: &FederatedRetrievalPolicy, domain: RetrievalDomain) -> bool {
    if policy.include_domains.is_empty() {
        // PrivateFileIntake is explicit opt-in ONLY and is never implicitly enabled
        // when include_domains is empty.
        matches!(
            domain,
            RetrievalDomain::PersonalMemory
                | RetrievalDomain::ProjectKnowledge
                | RetrievalDomain::PersonalOps
        )
    } else {
        policy.include_domains.contains(&domain)
    }
}

fn bounded_snippet(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = chars[..max_chars].iter().collect();
        format!("{prefix}...")
    }
}

impl LocalApp {
    /// Unified read-only federated retrieval enforcing `BOB-D-022`, `BOB-D-025`, and `GENOME §07.4`.
    pub fn federated_search(
        &self,
        query: &str,
        policy: &FederatedRetrievalPolicy,
        private_intake: Option<&FileIntake>,
    ) -> Result<FederatedRetrievalResult> {
        let trimmed_query = query.trim();
        let max_per_domain = policy.max_per_domain.clamp(1, 100);

        // Authoritative project ownership resolution: caller-supplied policy.project_id
        // MUST NOT override the conversation's actual DB project_id.
        let effective_project_id = resolve_effective_project_id_in_conn(
            &self.store.db,
            policy.conversation_id.as_deref(),
            policy.project_id.as_deref(),
        )?;

        let mut hits: Vec<FederatedHit> = Vec::new();
        let mut checked_domains: Vec<String> = Vec::new();
        let mut blind_spots: Vec<String> = Vec::new();
        let mut redacted_for_audience: usize = 0;

        // 1. PersonalMemory domain (assistant_context) — atomic read + reader registration
        // inside BEGIN IMMEDIATE so concurrent forget/supersede cannot interleave.
        if domain_requested(policy, RetrievalDomain::PersonalMemory) {
            checked_domains.push(RetrievalDomain::PersonalMemory.as_str().to_string());
            if !trimmed_query.is_empty() {
                self.ensure_assistant_context()?;
                let tx = rusqlite::Transaction::new_unchecked(
                    &self.store.db,
                    TransactionBehavior::Immediate,
                )?;
                let rows = assistant_memories_rows_in_conn(
                    &tx,
                    policy.conversation_id.as_deref(),
                    effective_project_id.as_deref(),
                    trimmed_query,
                    policy.allow_global_unassigned,
                )?;
                let lower_q = trimmed_query.to_lowercase();
                let mut mem_hits: Vec<FederatedHit> = Vec::new();
                let mut kept_mem_ids: Vec<String> = Vec::new();

                for row in rows {
                    let haystack = format!("{} {}", row.topic, row.body);
                    let matches_query =
                        row.relevance > 0 || haystack.to_lowercase().contains(&lower_q);
                    if !matches_query {
                        continue;
                    }
                    let sensitivity = classify_memory_sensitivity(&row.topic, &row.body);
                    if is_blocked_for_audience(policy.audience, sensitivity) {
                        redacted_for_audience += 1;
                        continue;
                    }
                    let project_id = if row.scope == "project" && !row.scope_id.is_empty() {
                        Some(row.scope_id.clone())
                    } else {
                        row.source_project.clone()
                    };
                    let title = if row.topic.trim().is_empty() {
                        "Memory".to_string()
                    } else {
                        row.topic.clone()
                    };
                    let score = (row.relevance as f64).max(1.0);
                    kept_mem_ids.push(row.id.clone());
                    mem_hits.push(FederatedHit {
                        title,
                        snippet: bounded_snippet(&row.body, 160),
                        score,
                        attribution: SourceAttribution {
                            domain: RetrievalDomain::PersonalMemory,
                            doc_id: row.id,
                            doc_kind: "memory".to_string(),
                            source_ref: row.source_message_id,
                            project_id,
                            record_class: RecordClass::Memory,
                            sensitivity,
                            version: Some(row.version),
                            updated_at: row.updated_at,
                        },
                    });
                    if mem_hits.len() >= max_per_domain {
                        break;
                    }
                }
                if let Some(cid) = policy.conversation_id.as_deref() {
                    record_memory_readers_in_conn(&tx, cid, &kept_mem_ids)?;
                }
                tx.commit()?;
                hits.extend(mem_hits);
            }
        } else {
            blind_spots.push("personal_memory: excluded_by_policy".to_string());
        }

        // 2. ProjectKnowledge domain (scoped notes, decisions, captures)
        if domain_requested(policy, RetrievalDomain::ProjectKnowledge) {
            checked_domains.push(RetrievalDomain::ProjectKnowledge.as_str().to_string());
            if !trimmed_query.is_empty() {
                let kb_scope = KbSearchScope {
                    conversation_id: policy.conversation_id.clone(),
                    project_id: effective_project_id.clone(),
                    authorized_projects: Vec::new(),
                    allowed_kinds: vec![
                        "note".to_string(),
                        "decision".to_string(),
                        "capture".to_string(),
                    ],
                    allow_global_unassigned: policy.allow_global_unassigned,
                };
                // Fetch all authorized candidates before applying audience filtering & max_per_domain
                // so redacted items cannot crowd out valid hits.
                let scoped = self.kb_search_scoped_detailed(trimmed_query, &kb_scope, None)?;
                let mut count = 0usize;
                for item in scoped {
                    let sensitivity = classify_sensitivity(
                        &item.hit.title,
                        &item.full_body,
                        &item.hit.tags,
                        SensitivityLevel::ProjectInternal,
                    );
                    if is_blocked_for_audience(policy.audience, sensitivity) {
                        redacted_for_audience += 1;
                        continue;
                    }
                    let record_class = match item.hit.doc_kind.as_str() {
                        "decision" => {
                            if item.status.as_deref() == Some("accepted") {
                                RecordClass::ConfirmedFact
                            } else {
                                RecordClass::Claim
                            }
                        }
                        "capture" => RecordClass::RawMaterial,
                        _ => RecordClass::Claim,
                    };
                    hits.push(FederatedHit {
                        title: item.hit.title,
                        snippet: item.hit.snippet,
                        score: item.hit.score,
                        attribution: SourceAttribution {
                            domain: RetrievalDomain::ProjectKnowledge,
                            doc_id: item.hit.doc_id,
                            doc_kind: item.hit.doc_kind,
                            source_ref: item.hit.provenance_id,
                            project_id: item.project_id,
                            record_class,
                            sensitivity,
                            version: item.version,
                            updated_at: item.hit.updated_at,
                        },
                    });
                    count += 1;
                    if count >= max_per_domain {
                        break;
                    }
                }
            }
        } else {
            blind_spots.push("project_knowledge: excluded_by_policy".to_string());
        }

        // 3. PersonalOps domain (scoped schedule_items)
        if domain_requested(policy, RetrievalDomain::PersonalOps) {
            checked_domains.push(RetrievalDomain::PersonalOps.as_str().to_string());
            if !trimmed_query.is_empty() {
                let kb_scope = KbSearchScope {
                    conversation_id: policy.conversation_id.clone(),
                    project_id: effective_project_id.clone(),
                    authorized_projects: Vec::new(),
                    allowed_kinds: vec!["schedule".to_string()],
                    allow_global_unassigned: policy.allow_global_unassigned,
                };
                let scoped = self.kb_search_scoped_detailed(trimmed_query, &kb_scope, None)?;
                let mut count = 0usize;
                for item in scoped {
                    let sensitivity = classify_sensitivity(
                        &item.hit.title,
                        &item.full_body,
                        &item.hit.tags,
                        SensitivityLevel::ProjectInternal,
                    );
                    if is_blocked_for_audience(policy.audience, sensitivity) {
                        redacted_for_audience += 1;
                        continue;
                    }
                    hits.push(FederatedHit {
                        title: item.hit.title,
                        snippet: item.hit.snippet,
                        score: item.hit.score,
                        attribution: SourceAttribution {
                            domain: RetrievalDomain::PersonalOps,
                            doc_id: item.hit.doc_id,
                            doc_kind: item.hit.doc_kind,
                            source_ref: item.hit.provenance_id,
                            project_id: item.project_id,
                            record_class: RecordClass::Task,
                            sensitivity,
                            version: item.version,
                            updated_at: item.hit.updated_at,
                        },
                    });
                    count += 1;
                    if count >= max_per_domain {
                        break;
                    }
                }
            }
        } else {
            blind_spots.push("personal_ops: excluded_by_policy".to_string());
        }

        // 4. PrivateFileIntake domain (strict BOB-D-022 isolation)
        // Explicit opt-in ONLY: requires BOTH allow_private_files AND explicit inclusion in
        // include_domains (never implicitly enabled when include_domains is empty).
        let explicitly_requested_private_files = policy
            .include_domains
            .contains(&RetrievalDomain::PrivateFileIntake);
        if policy.include_domains.is_empty() {
            blind_spots.push("private_file_intake: not_requested_in_domains".to_string());
        } else if !explicitly_requested_private_files {
            blind_spots.push("private_file_intake: excluded_by_policy".to_string());
        } else if !policy.allow_private_files {
            blind_spots.push("private_file_intake: not_authorized".to_string());
        } else if policy.target_is_cloud_llm {
            blind_spots.push("private_file_intake: blocked_for_cloud_llm".to_string());
        } else if policy.authorized_file_projects.is_empty() {
            blind_spots.push("private_file_intake: not_authorized".to_string());
        } else if let Some(intake) = private_intake {
            // Intersect with active project when conversation is bound to a specific project
            // so cross-project private file leakage cannot occur.
            let effective_file_projects: Vec<String> = match effective_project_id.as_deref() {
                Some(active_proj) => policy
                    .authorized_file_projects
                    .iter()
                    .filter(|p| p.as_str() == active_proj)
                    .cloned()
                    .collect(),
                None => policy.authorized_file_projects.clone(),
            };
            if effective_file_projects.is_empty() {
                blind_spots.push("private_file_intake: not_authorized".to_string());
            } else {
                checked_domains.push(RetrievalDomain::PrivateFileIntake.as_str().to_string());
                if !trimmed_query.is_empty() {
                    let fetch_limit = (max_per_domain * 4).clamp(20, 100);
                    let resp = intake
                        .search_resources(&ResourceSearchQuery {
                            query: trimmed_query.to_string(),
                            authorized_projects: effective_file_projects,
                            limit: fetch_limit,
                        })
                        .ok();
                    if let Some(resp) = resp {
                        let mut count = 0usize;
                        for file_hit in resp.hits {
                            let base_sensitivity = match file_hit.resource.sensitivity {
                                SensitivityClass::LocalRestricted
                                | SensitivityClass::Unclassified => {
                                    SensitivityLevel::PersonalPrivate
                                }
                                SensitivityClass::LocalStandard
                                | SensitivityClass::ConfirmedTable => {
                                    SensitivityLevel::ProjectInternal
                                }
                            };
                            let ver_label = file_hit
                                .version
                                .version_label
                                .as_deref()
                                .unwrap_or("unlabeled");
                            let sensitivity = classify_sensitivity(
                                &file_hit.resource.canonical_name,
                                &format!("{} {}", file_hit.resource.category, ver_label),
                                &[],
                                base_sensitivity,
                            );
                            if is_blocked_for_audience(policy.audience, sensitivity) {
                                redacted_for_audience += 1;
                                continue;
                            }
                            let snippet = format!(
                                "category={} version={} sources={}",
                                file_hit.resource.category, ver_label, file_hit.intake_count
                            );
                            let updated_at = file_hit
                                .resource
                                .updated_at
                                .max(file_hit.version.created_at);
                            hits.push(FederatedHit {
                                title: file_hit.resource.canonical_name,
                                snippet,
                                score: file_hit.score as f64,
                                attribution: SourceAttribution {
                                    domain: RetrievalDomain::PrivateFileIntake,
                                    doc_id: file_hit.resource.id.clone(),
                                    doc_kind: "file_resource".to_string(),
                                    source_ref: Some(format!(
                                        "file_intake:{}:{}",
                                        file_hit.resource.id, file_hit.version.id
                                    )),
                                    project_id: file_hit.resource.project_id,
                                    record_class: RecordClass::RawMaterial,
                                    sensitivity,
                                    version: Some(file_hit.resource.revision),
                                    updated_at,
                                },
                            });
                            count += 1;
                            if count >= max_per_domain {
                                break;
                            }
                        }
                    } else {
                        blind_spots.push("private_file_intake: query_unavailable".to_string());
                    }
                }
            }
        } else {
            blind_spots.push("private_file_intake: handle_not_provided".to_string());
        }

        // 5. AuthorizedSource domain (external connectors not attached in local kernel)
        if domain_requested(policy, RetrievalDomain::AuthorizedSource) {
            blind_spots.push("authorized_source: no_connected_sources".to_string());
        } else {
            blind_spots.push("authorized_source: excluded_by_policy".to_string());
        }

        // 6. Private communications are default-denied per GENOME §07.4
        blind_spots.push("private_comms: default_denied".to_string());

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.attribution.updated_at.cmp(&a.attribution.updated_at))
                .then_with(|| a.attribution.doc_id.cmp(&b.attribution.doc_id))
        });

        let policy_summary = json!({
            "conversation_id": policy.conversation_id,
            "effective_project_id": effective_project_id,
            "audience": policy.audience,
            "target_is_cloud_llm": policy.target_is_cloud_llm,
            "allow_private_files": policy.allow_private_files,
            "authorized_file_projects_count": policy.authorized_file_projects.len(),
            "max_per_domain": max_per_domain,
            "redacted_for_audience": redacted_for_audience,
        });

        Ok(FederatedRetrievalResult {
            hits,
            checked_domains,
            blind_spots,
            policy_summary,
        })
    }
}
