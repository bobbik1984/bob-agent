//! Dedicated private Chinese multi-token search, Tier-0 local classifier,
//! crash-restart action reconciliation, and conflict-safe undo (`WP-U1-C`).

use super::fs_ops::{
    acquire_active_action, atomic_rename_open_handle_no_replace, canonical_local_uri,
    hash_open_file_cancellable, hash_verified_open_file, inspect_open_file, is_action_active,
    kernel_staging_file_name, local_path_from_uri, open_exclusive_for_rename,
    remove_verified_owned_file, validate_local_managed_dir, ActionExecutionIntent,
};
use super::types::{valid_opt_str, valid_str};
use super::{
    ActionIntent, ActionJournalEntry, ActionProgressUpdate, ActionStage, DecisionKind, FileIntake,
    IntakeError, NewActionPlan, ProjectChoice, ReplicaAdapter, ReplicaAvailability, ReplicaKind,
    ResourceRecord, ResourceVersion, Result, SensitivityClass, VerifyMethod, VersionReplica,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

const SENSITIVE_KEYWORDS: &[&str] = &[
    "租金",
    "合同",
    "报价",
    "人员",
    "通讯录",
    "财务",
    "个人信息",
    "薪酬",
    "台账",
    "身份证",
    "保密",
    "内部",
    "密码",
    "密钥",
    "投标",
    "secret",
    "password",
    "customer",
    "salary",
    "passport",
    "credential",
    "private_key",
];

const STRICT_SENSITIVE_EXTS: &[&str] = &["env", "key", "pem", "p12", "ppk", "kdbx"];
const TABLE_EXTS: &[&str] = &["xlsx", "xlsm", "xlsb", "xls", "csv", "tsv"];
const CAD_EXTS: &[&str] = &["dwg", "dxf", "dwt", "dws", "dgn", "ctb", "stb", "shx"];
const PACKAGE_EXTS: &[&str] = &["zip", "7z", "rar", "tar", "gz", "iso"];
const MODEL_EXTS: &[&str] = &["blend", "skp", "max", "3dm", "glb", "fbx", "obj", "gltf"];
const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "heic", "tif", "tiff", "avif", "bmp",
];
const DOC_EXTS: &[&str] = &["pdf", "doc", "docx", "ppt", "pptx", "txt", "md"];

/// Private classifier input. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone)]
pub struct LocalClassifyInput {
    pub file_name: String,
    pub content_sha256: Option<String>,
    pub byte_len: u64,
    /// `(keyword, project_id)` pairs configured by the local user.
    pub project_presets: Vec<(String, String)>,
}

/// Private classifier output. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalClassifyResult {
    pub project: ProjectChoice,
    pub category: String,
    pub sensitivity: SensitivityClass,
    pub version_label: Option<String>,
    pub exact_duplicate_version_ids: Vec<String>,
    pub same_name_different_content: bool,
    pub matched_keywords: Vec<String>,
    pub reason_code: &'static str,
}

/// Private search query. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone)]
pub struct ResourceSearchQuery {
    pub query: String,
    pub authorized_projects: Vec<String>,
    pub limit: usize,
}

/// Private search hit. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct ResourceSearchHit {
    pub resource: ResourceRecord,
    pub version: ResourceVersion,
    pub best_replica: Option<VersionReplica>,
    pub unavailable_reason: Option<&'static str>,
    pub archive_action_id: Option<String>,
    pub intake_count: usize,
    pub intake_sources: Vec<String>,
    pub score: i64,
}

/// Private summary of an undoable committed archive action. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct UndoableArchiveSummary {
    pub action_id: String,
    pub intent: ActionIntent,
    pub canonical_name: String,
    pub project_id: Option<String>,
    pub target_uri: String,
    pub updated_at: i64,
}

/// Private search response. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct ResourceSearchResponse {
    pub hits: Vec<ResourceSearchHit>,
    pub total_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileReport {
    pub failed_uncommitted: usize,
    pub backfilled_committed: usize,
    pub conflict_paused: usize,
}

/// Private undo request. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone)]
pub struct UndoArchiveRequest {
    pub undo_action_id: String,
    pub batch_id: String,
    pub target_action_id: String,
    pub decision_id: String,
    pub return_pending_decision_id: Option<String>,
    pub restore_to_alternate_path: Option<PathBuf>,
    pub timestamp: i64,
}

/// Private undo outcome. Intentionally omits `Debug` and `Serialize`.
#[derive(Clone)]
pub struct UndoArchiveOutcome {
    pub undo_journal: ActionJournalEntry,
    pub revoked_replica: Option<VersionReplica>,
    pub restored_uri: Option<String>,
}

fn file_extension_lower(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((_, ext)) => ext.trim().to_ascii_lowercase(),
        None => String::new(),
    }
}

fn is_valid_chinese_numeral(ch: char) -> bool {
    ch.is_ascii_digit()
        || matches!(
            ch,
            '零' | '一'
                | '二'
                | '三'
                | '四'
                | '五'
                | '六'
                | '七'
                | '八'
                | '九'
                | '十'
                | '百'
                | '两'
        )
}

pub fn extract_version_label(name: &str) -> Option<String> {
    let stem = match name.rsplit_once('.') {
        Some((s, ext)) if !ext.is_empty() && !ext.chars().all(|c| c.is_ascii_digit()) => s,
        _ => name,
    };
    let lower = stem.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if (b == b'r' || b == b'v') && (idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric()) {
            let mut end = idx + 1;
            let major_digits = bytes[end..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if major_digits > 0 {
                end += major_digits;
                while end + 1 < bytes.len() && bytes[end] == b'.' && bytes[end + 1].is_ascii_digit()
                {
                    end += 1;
                    let minor_digits = bytes[end..]
                        .iter()
                        .take_while(|c| c.is_ascii_digit())
                        .count();
                    end += minor_digits;
                }
                if end == bytes.len() || (!bytes[end].is_ascii_alphanumeric() && bytes[end] != b'.')
                {
                    let prefix = if b == b'r' { 'R' } else { 'V' };
                    let num = &stem[idx + 1..end];
                    return Some(format!("{prefix}{num}"));
                }
            }
        }
    }
    if let Some(pos) = stem.find('第') {
        let after = &stem[pos..];
        if let Some(ban_pos) = after.find('版') {
            let mid = &after['第'.len_utf8()..ban_pos];
            if !mid.is_empty() && mid.chars().all(is_valid_chinese_numeral) {
                let label = &after[..ban_pos + '版'.len_utf8()];
                if label.chars().count() <= 8 {
                    return Some(label.to_string());
                }
            }
        }
    }
    None
}

fn is_version_token(tok: &str) -> bool {
    let bytes = tok.as_bytes();
    if bytes.len() >= 2 && (bytes[0] == b'r' || bytes[0] == b'v') {
        let rest = &bytes[1..];
        let mut saw_digit = false;
        let mut prev_dot = false;
        for &c in rest {
            if c.is_ascii_digit() {
                saw_digit = true;
                prev_dot = false;
            } else if c == b'.' && saw_digit && !prev_dot {
                prev_dot = true;
            } else {
                return false;
            }
        }
        return saw_digit && !prev_dot;
    }
    tok.starts_with('第') && tok.ends_with('版')
}

fn contains_bounded_token(haystack: &str, tok: &str) -> bool {
    if tok.is_empty() {
        return false;
    }
    let hbytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(tok) {
        let abs = start + rel;
        let left_ok = abs == 0 || !hbytes[abs - 1].is_ascii_alphanumeric();
        let end = abs + tok.len();
        let right_ok = end == hbytes.len()
            || (!hbytes[end].is_ascii_alphanumeric()
                && !(hbytes[end] == b'.'
                    && end + 1 < hbytes.len()
                    && hbytes[end + 1].is_ascii_digit()));
        if left_ok && right_ok {
            return true;
        }
        let next_step = haystack[abs..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        start = abs + next_step;
    }
    false
}

pub(super) fn refresh_search_doc_tx(
    tx: &Transaction<'_>,
    resource_id: &str,
    project_aliases: Option<&str>,
    updated_at: i64,
) -> Result<()> {
    let Some(res) = FileIntake::read_resource(tx, resource_id)? else {
        return Err(IntakeError::NotFound);
    };
    let prev_aliases: Option<String> = tx
        .query_row(
            "SELECT project_aliases FROM file_search_docs WHERE resource_id=?1",
            [resource_id],
            |r| r.get(0),
        )
        .optional()?;
    let eff_aliases = project_aliases
        .map(|s| s.to_string())
        .or(prev_aliases)
        .unwrap_or_default();

    let version_labels: String = tx.query_row(
        "SELECT COALESCE(group_concat(version_label, ' '), '')
         FROM resource_versions
         WHERE resource_id=?1 AND version_label IS NOT NULL",
        [resource_id],
        |r| r.get(0),
    )?;
    let source_names: String = tx.query_row(
        "SELECT COALESCE(group_concat(ii.file_name, ' '), '')
         FROM intake_decisions d
         INNER JOIN intake_items ii ON ii.id = d.intake_item_id
         WHERE d.resource_id=?1",
        [resource_id],
        |r| r.get(0),
    )?;

    tx.execute(
        "INSERT INTO file_search_docs
            (resource_id, project_id, project_aliases, canonical_name, category,
             version_labels, source_names, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(resource_id) DO UPDATE SET
            project_id = excluded.project_id,
            project_aliases = excluded.project_aliases,
            canonical_name = excluded.canonical_name,
            category = excluded.category,
            version_labels = excluded.version_labels,
            source_names = excluded.source_names,
            updated_at = excluded.updated_at",
        params![
            res.id,
            res.project_id,
            eff_aliases,
            res.canonical_name,
            res.category,
            version_labels,
            source_names,
            updated_at,
        ],
    )?;
    Ok(())
}

impl FileIntake {
    pub fn set_resource_project_aliases(
        &mut self,
        resource_id: &str,
        aliases: &str,
        updated_at: i64,
    ) -> Result<()> {
        if !valid_str(resource_id) || aliases.contains('\0') || updated_at < 0 {
            return Err(IntakeError::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        refresh_search_doc_tx(&tx, resource_id, Some(aliases.trim()), updated_at)?;
        tx.commit()?;
        Ok(())
    }

    pub fn classify_local_candidate(
        &self,
        input: &LocalClassifyInput,
    ) -> Result<LocalClassifyResult> {
        if !valid_str(&input.file_name) {
            return Err(IntakeError::Invalid);
        }
        let lower_name = input.file_name.to_lowercase();
        let ext = file_extension_lower(&input.file_name);

        let is_strict_sensitive = STRICT_SENSITIVE_EXTS.contains(&ext.as_str())
            || SENSITIVE_KEYWORDS.iter().any(|kw| lower_name.contains(kw));
        let sensitivity = if is_strict_sensitive {
            SensitivityClass::LocalRestricted
        } else if TABLE_EXTS.contains(&ext.as_str()) {
            SensitivityClass::ConfirmedTable
        } else {
            SensitivityClass::LocalStandard
        };

        let mut matched_projects = BTreeSet::new();
        let mut matched_keywords = Vec::new();
        let mut user_rule_hits: Vec<(String, String)> = Vec::new();

        for rule in self.list_user_triage_rules()? {
            let kw_low = rule.keyword.to_lowercase();
            if !kw_low.is_empty() && lower_name.contains(&kw_low) {
                matched_projects.insert(rule.project_id.clone());
                matched_keywords.push(rule.keyword);
                user_rule_hits.push((rule.project_id, rule.category));
            }
        }
        for (kw, proj_id) in &input.project_presets {
            let kw_low = kw.trim().to_lowercase();
            if !kw_low.is_empty() && valid_str(proj_id) && lower_name.contains(&kw_low) {
                matched_projects.insert(proj_id.clone());
                if !matched_keywords.iter().any(|k| k.eq_ignore_ascii_case(kw)) {
                    matched_keywords.push(kw.clone());
                }
            }
        }

        let project = match matched_projects.len() {
            0 => ProjectChoice::Unassigned,
            1 => ProjectChoice::Manual(matched_projects.into_iter().next().unwrap_or_default()),
            _ => ProjectChoice::Conflict,
        };

        // Two-stage category derivation: apply project-scoped rules first on unique
        // project attribution; suppress project-derived categories on Conflict.
        let rule_category: Option<String> = match &project {
            ProjectChoice::Manual(pid) => {
                let mut proj_cat = None;
                for rule in self.list_project_triage_rules(pid)? {
                    let kw_low = rule.keyword.to_lowercase();
                    if !kw_low.is_empty() && lower_name.contains(&kw_low) {
                        if !matched_keywords
                            .iter()
                            .any(|k| k.eq_ignore_ascii_case(&rule.keyword))
                        {
                            matched_keywords.push(rule.keyword);
                        }
                        if proj_cat.is_none() {
                            proj_cat = Some(rule.category);
                        }
                    }
                }
                proj_cat.or_else(|| {
                    user_rule_hits
                        .into_iter()
                        .find(|(p, _)| p == pid)
                        .map(|(_, c)| c)
                })
            }
            ProjectChoice::Conflict | ProjectChoice::Unassigned => None,
        };

        let (category, reason_code) = if sensitivity == SensitivityClass::LocalRestricted {
            ("private".to_string(), "SENSITIVE_LOCAL_ONLY")
        } else if matches!(project, ProjectChoice::Conflict) {
            ("other".to_string(), "PROJECT_CONFLICT_REVIEW")
        } else if CAD_EXTS.contains(&ext.as_str()) {
            ("cad".to_string(), "CAD_KEEP_LOCAL")
        } else if PACKAGE_EXTS.contains(&ext.as_str()) {
            ("package".to_string(), "ARCHIVE_KEEP_UNPACKED")
        } else if MODEL_EXTS.contains(&ext.as_str()) {
            ("3d_model".to_string(), "MODEL_3D_ASSET")
        } else if let Some(cat) = rule_category {
            (cat, "LEARNED_RULE_MATCH")
        } else if lower_name.contains("审图")
            || lower_name.contains("门头")
            || lower_name.contains("效果")
            || lower_name.contains("批注")
            || lower_name.contains("render")
        {
            ("review".to_string(), "REVIEW_VISUAL_ASSET")
        } else if IMAGE_EXTS.contains(&ext.as_str()) {
            ("image".to_string(), "IMAGE_ASSET")
        } else if DOC_EXTS.contains(&ext.as_str()) {
            ("doc".to_string(), "PROJECT_DOCUMENT")
        } else if sensitivity == SensitivityClass::ConfirmedTable {
            ("table".to_string(), "TABLE_CONFIRM_REQUIRED")
        } else {
            ("other".to_string(), "UNCLASSIFIED_LOCAL")
        };

        let version_label = extract_version_label(&input.file_name);

        let mut exact_duplicate_version_ids = Vec::new();
        let mut same_name_different_content = false;
        if let ProjectChoice::Manual(ref pid) = project {
            if let Some(ref sha) = input.content_sha256 {
                let hits = self.find_versions_by_sha_in_project(pid, sha)?;
                exact_duplicate_version_ids = hits.into_iter().map(|v| v.id).collect();
                let mut stmt = self.db.prepare(
                    "SELECT rv.content_sha256
                     FROM resource_versions rv
                     INNER JOIN resources r ON r.id = rv.resource_id
                     WHERE r.project_id=?1 AND lower(r.canonical_name)=lower(?2)",
                )?;
                let mut rows = stmt.query(params![pid, input.file_name])?;
                while let Some(row) = rows.next()? {
                    let existing_sha: String = row.get(0)?;
                    if existing_sha != *sha {
                        same_name_different_content = true;
                        break;
                    }
                }
            }
        }

        Ok(LocalClassifyResult {
            project,
            category,
            sensitivity,
            version_label,
            exact_duplicate_version_ids,
            same_name_different_content,
            matched_keywords,
            reason_code,
        })
    }

    pub fn search_resources(&self, query: &ResourceSearchQuery) -> Result<ResourceSearchResponse> {
        let tokens: Vec<String> = query
            .query
            .split_whitespace()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.is_empty() || query.authorized_projects.is_empty() {
            return Ok(ResourceSearchResponse {
                hits: Vec::new(),
                total_count: 0,
            });
        }
        let mut allowed: Vec<String> = Vec::new();
        for p in &query.authorized_projects {
            if valid_str(p) && !allowed.contains(p) {
                allowed.push(p.clone());
            }
        }
        if allowed.is_empty() {
            return Ok(ResourceSearchResponse {
                hits: Vec::new(),
                total_count: 0,
            });
        }

        let placeholders: String = (1..=allowed.len())
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT r.id, r.owner_instance, r.revision, r.project_id, r.canonical_name, r.category,
                    r.sensitivity, r.created_at, r.updated_at,
                    rv.id, rv.resource_id, rv.parent_version_id, rv.version_label, rv.content_sha256,
                    rv.byte_len, rv.artifact_version_ref, rv.created_at,
                    COALESCE(fsd.project_aliases, '')
             FROM resources r
             INNER JOIN resource_versions rv ON rv.resource_id = r.id
             LEFT JOIN file_search_docs fsd ON fsd.resource_id = r.id
             WHERE r.project_id IN ({placeholders})
               AND NOT (
                   EXISTS (
                       SELECT 1
                       FROM watch_observations wo
                       INNER JOIN standing_watches sw ON sw.id = wo.watch_id
                       WHERE wo.resource_id = r.id AND sw.state = 'revoked'
                   )
                   AND NOT EXISTS (
                       SELECT 1
                       FROM watch_observations wo
                       INNER JOIN standing_watches sw ON sw.id = wo.watch_id
                       WHERE wo.resource_id = r.id AND sw.state <> 'revoked'
                   )
                   AND NOT EXISTS (
                       SELECT 1
                       FROM intake_decisions d
                       WHERE d.resource_id = r.id
                   )
                   AND NOT EXISTS (
                       SELECT 1
                       FROM version_replicas rep
                       INNER JOIN resource_versions rv2 ON rv2.id = rep.version_id
                       WHERE rv2.resource_id = r.id AND rep.availability <> 'revoked'
                   )
               )
             ORDER BY rv.created_at DESC, rv.id ASC"
        );
        let mut stmt = self.db.prepare(&sql)?;
        let params_refs: Vec<&dyn rusqlite::ToSql> =
            allowed.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        let rows = stmt.query_map(params_refs.as_slice(), |row| {
            let res = FileIntake::decode_resource(row)?;
            let _sensitivity_check = row.get::<_, String>(6)?;
            let ver = ResourceVersion {
                id: row.get(9)?,
                resource_id: row.get(10)?,
                parent_version_id: row.get(11)?,
                version_label: row.get(12)?,
                content_sha256: row.get(13)?,
                byte_len: row.get(14)?,
                artifact_version_ref: row.get(15)?,
                created_at: row.get(16)?,
            };
            let aliases: String = row.get(17)?;
            Ok((res, ver, aliases))
        })?;

        let mut source_cache: HashMap<String, Vec<String>> = HashMap::new();
        let mut all_hits: Vec<ResourceSearchHit> = Vec::new();
        for item in rows {
            let (resource, version, aliases) = item?;
            let sources = if let Some(cached) = source_cache.get(&version.id) {
                cached.clone()
            } else {
                let loaded = Self::read_version_sources(&self.db, &version.id)?;
                source_cache.insert(version.id.clone(), loaded.clone());
                loaded
            };

            let project_field = resource
                .project_id
                .as_deref()
                .unwrap_or_default()
                .to_lowercase();
            let aliases_field = aliases.to_lowercase();
            let canon_field = resource.canonical_name.to_lowercase();
            let cat_field = resource.category.to_lowercase();
            let ver_label_field = version
                .version_label
                .as_deref()
                .unwrap_or_default()
                .to_lowercase();
            let sources_field = sources.join(" ").to_lowercase();

            let mut matched_all = true;
            let mut score: i64 = 0;
            for tok in &tokens {
                let version_tok = is_version_token(tok);
                let tok_score = if project_field == *tok
                    || aliases_field.split_whitespace().any(|w| w == *tok)
                    || ver_label_field == *tok
                    || cat_field == *tok
                {
                    100
                } else if version_tok {
                    if contains_bounded_token(&canon_field, tok) {
                        60
                    } else if contains_bounded_token(&sources_field, tok) {
                        20
                    } else {
                        matched_all = false;
                        break;
                    }
                } else if canon_field.contains(tok)
                    || cat_field.contains(tok)
                    || project_field.contains(tok)
                    || aliases_field.contains(tok)
                    || ver_label_field.contains(tok)
                {
                    60
                } else if sources_field.contains(tok) {
                    20
                } else {
                    matched_all = false;
                    break;
                };
                score += tok_score;
            }
            if !matched_all {
                continue;
            }

            let replicas = self.list_replicas_for_version(&version.id)?;
            let available_replica = replicas
                .iter()
                .find(|r| {
                    r.availability == ReplicaAvailability::Available
                        && r.replica_kind == ReplicaKind::Exact
                })
                .or_else(|| {
                    replicas
                        .iter()
                        .find(|r| r.availability == ReplicaAvailability::Available)
                })
                .cloned();
            let unavailable_reason = if available_replica.is_some() {
                None
            } else if let Some(first) = replicas.first() {
                Some(match first.availability {
                    ReplicaAvailability::Revoked => "REPLICA_REVOKED",
                    ReplicaAvailability::Missing => "REPLICA_MISSING",
                    ReplicaAvailability::Conflict => "REPLICA_CONFLICT",
                    ReplicaAvailability::Pending => "REPLICA_PENDING",
                    ReplicaAvailability::Available => "REPLICA_UNAVAILABLE",
                })
            } else {
                Some("NO_REPLICA")
            };
            let best_replica = available_replica.or_else(|| replicas.into_iter().next());
            let archive_action_id = if let Some(ref rep) = best_replica {
                if rep.availability != ReplicaAvailability::Revoked {
                    self.find_undoable_action_for_replica(&rep.id)?
                } else {
                    None
                }
            } else {
                None
            };

            all_hits.push(ResourceSearchHit {
                resource,
                version,
                best_replica,
                unavailable_reason,
                archive_action_id,
                intake_count: sources.len(),
                intake_sources: sources,
                score,
            });
        }

        all_hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| b.version.created_at.cmp(&a.version.created_at))
                .then_with(|| a.version.id.cmp(&b.version.id))
        });

        let total_count = all_hits.len();
        let limit = if query.limit == 0 {
            total_count
        } else {
            query.limit.min(total_count)
        };
        all_hits.truncate(limit);
        Ok(ResourceSearchResponse {
            hits: all_hits,
            total_count,
        })
    }

    fn read_version_sources(db: &Connection, version_id: &str) -> Result<Vec<String>> {
        let mut stmt = db.prepare(
            "SELECT ii.source_ref || ' (' || ii.file_name || ')'
             FROM intake_decisions d
             INNER JOIN intake_items ii ON ii.id = d.intake_item_id
             WHERE d.version_id = ?1 AND d.decision_kind IN ('bind_version', 'filed')
             ORDER BY d.decided_at ASC, d.seq ASC",
        )?;
        let list: Vec<String> = stmt
            .query_map([version_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(list)
    }

    fn find_undoable_action_for_replica(&self, replica_id: &str) -> Result<Option<String>> {
        self.db
            .query_row(
                "SELECT aj.id
                 FROM action_journal aj
                 INNER JOIN version_replicas vr ON vr.id = aj.replica_id
                 WHERE aj.replica_id = ?1
                   AND aj.intent IN ('copy_archive', 'fast_move_archive')
                   AND aj.stage = 'committed'
                   AND vr.availability != 'revoked'
                   AND NOT EXISTS (
                       SELECT 1 FROM action_journal comp
                       WHERE comp.compensates_action_id = aj.id
                         AND comp.stage NOT IN ('failed', 'cancelled', 'conflict_paused')
                   )
                 ORDER BY aj.updated_at DESC, aj.id DESC
                 LIMIT 1",
                [replica_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_recent_undoable_actions(
        &self,
        authorized_projects: &[String],
        limit: usize,
    ) -> Result<Vec<UndoableArchiveSummary>> {
        let mut allowed: Vec<String> = Vec::new();
        for p in authorized_projects {
            if valid_str(p) && !allowed.contains(p) {
                allowed.push(p.clone());
            }
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let project_filter = if allowed.is_empty() {
            "r.project_id IS NULL".to_string()
        } else {
            let placeholders: String = (1..=allowed.len())
                .map(|idx| format!("?{idx}"))
                .collect::<Vec<_>>()
                .join(",");
            format!("(r.project_id IS NULL OR r.project_id IN ({placeholders}))")
        };
        let limit_param = allowed.len() + 1;
        let sql = format!(
            "SELECT aj.id, aj.intent, r.canonical_name, r.project_id, aj.target_uri, aj.updated_at
             FROM action_journal aj
             INNER JOIN resources r ON r.id = aj.resource_id
             INNER JOIN version_replicas vr ON vr.id = aj.replica_id
             WHERE {project_filter}
               AND aj.intent IN ('copy_archive', 'fast_move_archive')
               AND aj.stage = 'committed'
               AND vr.availability != 'revoked'
               AND NOT EXISTS (
                   SELECT 1 FROM action_journal comp
                   WHERE comp.compensates_action_id = aj.id
                     AND comp.stage NOT IN ('failed', 'cancelled', 'conflict_paused')
               )
             ORDER BY aj.updated_at DESC, aj.id DESC
             LIMIT ?{limit_param}"
        );
        let mut stmt = self.db.prepare(&sql)?;
        let mut bind_vals: Vec<rusqlite::types::Value> = allowed
            .into_iter()
            .map(rusqlite::types::Value::Text)
            .collect();
        bind_vals.push(rusqlite::types::Value::Integer(
            i64::try_from(limit).unwrap_or(i64::MAX),
        ));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_vals), |r| {
                let intent = ActionIntent::parse(&r.get::<_, String>(1)?)?;
                Ok(UndoableArchiveSummary {
                    action_id: r.get(0)?,
                    intent,
                    canonical_name: r.get(2)?,
                    project_id: r.get(3)?,
                    target_uri: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn find_duplicate_projects_for_candidate(
        &self,
        file_name: &str,
        sha256: &str,
        authorized_projects: &[String],
    ) -> Result<(Vec<String>, Vec<String>)> {
        let mut exact_projects = BTreeSet::new();
        let mut same_name_projects = BTreeSet::new();
        let mut allowed: Vec<String> = Vec::new();
        for p in authorized_projects {
            if valid_str(p) && !allowed.contains(p) {
                allowed.push(p.clone());
            }
        }
        if allowed.is_empty() || !valid_str(file_name) || !valid_str(sha256) {
            return Ok((Vec::new(), Vec::new()));
        }
        let placeholders: String = (2..=allowed.len() + 1)
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(",");
        let exact_sql = format!(
            "SELECT DISTINCT r.project_id
             FROM resource_versions rv
             INNER JOIN resources r ON r.id = rv.resource_id
             WHERE rv.content_sha256 = ?1 AND r.project_id IN ({placeholders})"
        );
        let mut bind_exact: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(sha256.to_string())];
        bind_exact.extend(allowed.iter().cloned().map(rusqlite::types::Value::Text));
        let mut exact_stmt = self.db.prepare(&exact_sql)?;
        let exact_rows = exact_stmt.query_map(rusqlite::params_from_iter(bind_exact), |r| {
            r.get::<_, String>(0)
        })?;
        for row in exact_rows {
            exact_projects.insert(row?);
        }

        let name_placeholders: String = (3..=allowed.len() + 2)
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(",");
        let name_sql = format!(
            "SELECT DISTINCT r.project_id
             FROM resource_versions rv
             INNER JOIN resources r ON r.id = rv.resource_id
             WHERE lower(r.canonical_name) = lower(?1)
               AND rv.content_sha256 != ?2
               AND r.project_id IN ({name_placeholders})"
        );
        let mut bind_name: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Text(file_name.to_string()),
            rusqlite::types::Value::Text(sha256.to_string()),
        ];
        bind_name.extend(allowed.into_iter().map(rusqlite::types::Value::Text));
        let mut name_stmt = self.db.prepare(&name_sql)?;
        let name_rows = name_stmt.query_map(rusqlite::params_from_iter(bind_name), |r| {
            r.get::<_, String>(0)
        })?;
        for row in name_rows {
            same_name_projects.insert(row?);
        }

        Ok((
            exact_projects.into_iter().collect(),
            same_name_projects.into_iter().collect(),
        ))
    }

    fn path_absent(path: &Path) -> bool {
        matches!(
            fs::symlink_metadata(path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound
        )
    }

    fn pause_reconcile(
        &mut self,
        action_id: &str,
        code: &str,
        ts: i64,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        self.advance_action(&ActionProgressUpdate {
            id: action_id.to_string(),
            stage: ActionStage::ConflictPaused,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: Some(code.to_string()),
            updated_at: ts,
        })?;
        report.conflict_paused += 1;
        Ok(())
    }

    fn fail_reconcile(
        &mut self,
        action_id: &str,
        code: &str,
        ts: i64,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        self.advance_action(&ActionProgressUpdate {
            id: action_id.to_string(),
            stage: ActionStage::Failed,
            staging_uri: None,
            final_sha256: None,
            bytes_copied: None,
            resource_id: None,
            version_id: None,
            replica_id: None,
            failure_code: Some(code.to_string()),
            updated_at: ts,
        })?;
        report.failed_uncommitted += 1;
        Ok(())
    }

    pub fn reconcile_incomplete_actions(&mut self, timestamp: i64) -> Result<ReconcileReport> {
        if timestamp < 0 {
            return Err(IntakeError::Invalid);
        }
        let mut report = ReconcileReport {
            failed_uncommitted: 0,
            backfilled_committed: 0,
            conflict_paused: 0,
        };
        for entry in self.list_incomplete_actions()? {
            if is_action_active(&entry.id) {
                continue;
            }
            let ts = timestamp.max(entry.updated_at);
            match entry.stage {
                ActionStage::Planned => {
                    // Never delete an unproven Planned path.
                    self.fail_reconcile(&entry.id, "CRASHED_BEFORE_STAGING", ts, &mut report)?;
                }
                ActionStage::Staging | ActionStage::Verifying => {
                    if entry.intent != ActionIntent::CopyArchive {
                        self.fail_reconcile(
                            &entry.id,
                            "INTERRUPTED_BEFORE_COMMIT",
                            ts,
                            &mut report,
                        )?;
                        continue;
                    }
                    let Some(suri) = entry.staging_uri.as_deref() else {
                        self.fail_reconcile(
                            &entry.id,
                            "INTERRUPTED_BEFORE_COMMIT",
                            ts,
                            &mut report,
                        )?;
                        continue;
                    };
                    let Ok(spath) = local_path_from_uri(suri) else {
                        self.pause_reconcile(
                            &entry.id,
                            "STAGING_OWNERSHIP_UNVERIFIED",
                            ts,
                            &mut report,
                        )?;
                        continue;
                    };
                    if Self::path_absent(&spath) {
                        self.fail_reconcile(
                            &entry.id,
                            "INTERRUPTED_BEFORE_COMMIT",
                            ts,
                            &mut report,
                        )?;
                        continue;
                    }
                    let intent_opt = self.read_execution_intent(&entry.id)?;
                    let Some(intent) = intent_opt else {
                        self.pause_reconcile(
                            &entry.id,
                            "STAGING_OWNERSHIP_UNVERIFIED",
                            ts,
                            &mut report,
                        )?;
                        continue;
                    };
                    let owned_ok = match (
                        intent.approved_staging_root.as_deref(),
                        intent.staging_file_name.as_deref(),
                        intent.staging_identity.as_deref(),
                        spath.parent(),
                        spath.file_name().and_then(|n| n.to_str()),
                    ) {
                        (
                            Some(root_uri),
                            Some(exp_name),
                            Some(exp_id),
                            Some(actual_parent),
                            Some(actual_name),
                        ) => {
                            let expected_name_ok = actual_name == exp_name
                                && kernel_staging_file_name(&entry.id).ok().as_deref()
                                    == Some(exp_name);
                            let root_match = local_path_from_uri(root_uri)
                                .and_then(|rp| {
                                    validate_local_managed_dir(&rp)?;
                                    let cr =
                                        fs::canonicalize(&rp).map_err(|_| IntakeError::Storage)?;
                                    let cp = fs::canonicalize(actual_parent)
                                        .map_err(|_| IntakeError::Storage)?;
                                    Ok(cr == cp)
                                })
                                .unwrap_or(false);
                            expected_name_ok
                                && root_match
                                && remove_verified_owned_file(&spath, exp_id).is_ok()
                        }
                        _ => false,
                    };
                    if owned_ok {
                        self.fail_reconcile(
                            &entry.id,
                            "INTERRUPTED_BEFORE_COMMIT",
                            ts,
                            &mut report,
                        )?;
                    } else {
                        self.pause_reconcile(
                            &entry.id,
                            "STAGING_OWNERSHIP_UNVERIFIED",
                            ts,
                            &mut report,
                        )?;
                    }
                }
                ActionStage::Committing => {
                    let res = match entry.intent {
                        ActionIntent::CopyArchive | ActionIntent::FastMoveArchive => {
                            self.reconcile_forward_committing(&entry, ts, &mut report)
                        }
                        ActionIntent::UndoMoveArchive => {
                            self.reconcile_undo_move_committing(&entry, ts, &mut report)
                        }
                        ActionIntent::UndoCopyArchive => {
                            self.reconcile_undo_copy_committing(&entry, ts, &mut report)
                        }
                    };
                    if let Err(IntakeError::Conflict) = res {
                        self.pause_reconcile(&entry.id, "REPLAY_CONFLICT", ts, &mut report)?;
                    } else {
                        res?;
                    }
                }
                ActionStage::ConflictPaused => {
                    report.conflict_paused += 1;
                }
                ActionStage::Committed | ActionStage::Cancelled | ActionStage::Failed => {}
            }
        }
        Ok(report)
    }

    fn reconcile_forward_committing(
        &mut self,
        entry: &ActionJournalEntry,
        ts: i64,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let Some(intent) = self.read_execution_intent(&entry.id)? else {
            return self.pause_reconcile(&entry.id, "MISSING_ARCHIVE_INTENT", ts, report);
        };
        let expected_identity = if entry.intent == ActionIntent::CopyArchive {
            intent.staging_identity.as_deref()
        } else {
            entry.source_identity.as_deref()
        };
        let (
            Some(res_id),
            Some(ver_id),
            Some(rep_id),
            Some(dec_id),
            Some(canon_name),
            Some(category),
            Some(sensitivity),
            Some(exp_id),
            Some(exp_sha),
            Some(exp_len),
        ) = (
            intent.intended_resource_id.as_deref(),
            intent.intended_version_id.as_deref(),
            intent.intended_replica_id.as_deref(),
            intent.intended_decision_id.as_deref(),
            intent.intended_canonical_name.as_deref(),
            intent.intended_category.as_deref(),
            intent.intended_sensitivity,
            expected_identity,
            entry.final_sha256.as_deref(),
            entry.expected_byte_len,
        )
        else {
            return self.pause_reconcile(&entry.id, "MISSING_ARCHIVE_INTENT", ts, report);
        };

        let origin_uri = if entry.intent == ActionIntent::CopyArchive {
            match entry.staging_uri.as_deref() {
                Some(u) => u,
                None => return self.pause_reconcile(&entry.id, "MISSING_ORIGIN_URI", ts, report),
            }
        } else {
            entry.source_ref.as_str()
        };
        let Ok(origin_path) = local_path_from_uri(origin_uri) else {
            return self.pause_reconcile(&entry.id, "INVALID_ORIGIN_URI", ts, report);
        };
        let Ok(target_path) = local_path_from_uri(&entry.target_uri) else {
            return self.pause_reconcile(&entry.id, "INVALID_TARGET_URI", ts, report);
        };

        let origin_absent = Self::path_absent(&origin_path);
        let target_absent = Self::path_absent(&target_path);

        if !origin_absent && !target_absent {
            return self.pause_reconcile(&entry.id, "AMBIGUOUS_DUAL_STATE", ts, report);
        }
        if target_absent && !origin_absent {
            return self.pause_reconcile(&entry.id, "UNCOMMITTED_ORIGIN_INTACT", ts, report);
        }
        if target_absent && origin_absent {
            return self.pause_reconcile(&entry.id, "MISSING_BOTH_ENDPOINTS", ts, report);
        }

        // Target exists and origin is absent: prove installed target identity & digest.
        let Ok((actual_sha, target_snap)) =
            hash_verified_open_file(&target_path, Some(exp_id), true, None)
        else {
            return self.pause_reconcile(&entry.id, "TARGET_MISMATCH", ts, report);
        };
        if actual_sha != exp_sha || i64::try_from(target_snap.byte_len).ok() != Some(exp_len) {
            return self.pause_reconcile(&entry.id, "TARGET_MISMATCH", ts, report);
        }
        if entry.intent == ActionIntent::FastMoveArchive {
            let Some(exp_mtime) = intent.source_mtime_token else {
                return self.pause_reconcile(&entry.id, "MISSING_ARCHIVE_INTENT", ts, report);
            };
            if (target_snap.mtime_token as i64) != exp_mtime {
                return self.pause_reconcile(&entry.id, "TARGET_MISMATCH", ts, report);
            }
        }

        let verify_method = if entry.intent == ActionIntent::CopyArchive {
            VerifyMethod::RehashFull
        } else {
            VerifyMethod::StreamSha256
        };
        self.set_target_identity(&entry.id, &target_snap.identity)?;
        let _ = self.finalize_archived_metadata(
            &entry.id,
            entry.intake_item_id.as_deref(),
            res_id,
            ver_id,
            rep_id,
            dec_id,
            intent.intended_project_id.clone(),
            canon_name,
            category,
            sensitivity,
            intent.intended_parent_version_id.clone(),
            intent.intended_version_label.clone(),
            intent.intended_artifact_version_ref.clone(),
            exp_sha,
            exp_len,
            ReplicaAdapter::LocalFs,
            &entry.target_uri,
            verify_method,
            ts,
        )?;
        report.backfilled_committed += 1;
        Ok(())
    }

    fn reconcile_undo_move_committing(
        &mut self,
        entry: &ActionJournalEntry,
        ts: i64,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let Some(intent) = self.read_execution_intent(&entry.id)? else {
            return self.pause_reconcile(&entry.id, "MISSING_UNDO_INTENT", ts, report);
        };
        let (Some(dec_id), Some(target_act_id)) = (
            intent.undo_decision_id.as_deref(),
            entry.compensates_action_id.as_deref(),
        ) else {
            return self.pause_reconcile(&entry.id, "MISSING_UNDO_INTENT", ts, report);
        };
        let Some(target_act) = self.get_action(target_act_id)? else {
            return self.pause_reconcile(&entry.id, "MISSING_TARGET_ACTION", ts, report);
        };

        let Ok(archived_path) = local_path_from_uri(&entry.source_ref) else {
            return self.pause_reconcile(&entry.id, "INVALID_ORIGIN_URI", ts, report);
        };
        let Ok(restored_path) = local_path_from_uri(&entry.target_uri) else {
            return self.pause_reconcile(&entry.id, "INVALID_TARGET_URI", ts, report);
        };
        if !Self::path_absent(&archived_path) || Self::path_absent(&restored_path) {
            return self.pause_reconcile(&entry.id, "UNDO_INTERRUPTED_CONFLICT", ts, report);
        }

        let (Some(exp_id), Some(exp_mtime_i64)) =
            (entry.source_identity.as_deref(), intent.source_mtime_token)
        else {
            return self.pause_reconcile(&entry.id, "UNDO_MISSING_MTIME", ts, report);
        };
        let Ok(exp_mtime) = u64::try_from(exp_mtime_i64) else {
            return self.pause_reconcile(&entry.id, "UNDO_MISSING_MTIME", ts, report);
        };
        let Ok((actual_sha, snap)) =
            hash_verified_open_file(&restored_path, Some(exp_id), true, None)
        else {
            return self.pause_reconcile(&entry.id, "UNDO_INTERRUPTED_CONFLICT", ts, report);
        };
        if Some(&actual_sha) != entry.final_sha256.as_ref()
            || entry
                .expected_byte_len
                .is_some_and(|exp| exp != snap.byte_len as i64)
            || snap.mtime_token != exp_mtime
        {
            return self.pause_reconcile(&entry.id, "UNDO_INTERRUPTED_CONFLICT", ts, report);
        }

        self.finalize_undo_tx(
            &entry.id,
            &target_act,
            dec_id,
            intent.undo_return_decision_id.as_deref(),
            ts,
            Some(entry.target_uri.clone()),
        )?;
        report.backfilled_committed += 1;
        Ok(())
    }

    fn reconcile_undo_copy_committing(
        &mut self,
        entry: &ActionJournalEntry,
        ts: i64,
        report: &mut ReconcileReport,
    ) -> Result<()> {
        let Some(intent) = self.read_execution_intent(&entry.id)? else {
            return self.pause_reconcile(&entry.id, "MISSING_UNDO_INTENT", ts, report);
        };
        let (Some(dec_id), Some(target_act_id)) = (
            intent.undo_decision_id.as_deref(),
            entry.compensates_action_id.as_deref(),
        ) else {
            return self.pause_reconcile(&entry.id, "MISSING_UNDO_INTENT", ts, report);
        };
        let Some(target_act) = self.get_action(target_act_id)? else {
            return self.pause_reconcile(&entry.id, "MISSING_TARGET_ACTION", ts, report);
        };

        self.finalize_undo_tx(
            &entry.id,
            &target_act,
            dec_id,
            intent.undo_return_decision_id.as_deref(),
            ts,
            None,
        )?;
        report.backfilled_committed += 1;
        Ok(())
    }

    fn insert_decision_idempotent_tx(
        tx: &Transaction<'_>,
        id: &str,
        intake_item_id: &str,
        kind: DecisionKind,
        resource_id: Option<&str>,
        version_id: Option<&str>,
        replica_id: Option<&str>,
        journal_id: &str,
        decided_at: i64,
    ) -> Result<()> {
        super::ensure_exists(tx, "intake_items", intake_item_id)?;
        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM intake_decisions WHERE intake_item_id=?1",
            [intake_item_id],
            |r| r.get(0),
        )?;
        let inserted = tx.execute(
            "INSERT INTO intake_decisions
                (id, intake_item_id, seq, decision_kind, project_id, resource_id,
                 version_id, replica_id, journal_id, decided_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO NOTHING",
            params![
                id,
                intake_item_id,
                next_seq,
                kind.as_str(),
                resource_id,
                version_id,
                replica_id,
                journal_id,
                decided_at,
            ],
        )?;
        if inserted != 1 {
            let existing = Self::read_decision(tx, id)?.ok_or(IntakeError::Storage)?;
            if existing.intake_item_id != intake_item_id
                || existing.decision_kind != kind
                || existing.resource_id.as_deref() != resource_id
                || existing.version_id.as_deref() != version_id
                || existing.replica_id.as_deref() != replica_id
                || existing.journal_id.as_deref() != Some(journal_id)
            {
                return Err(IntakeError::Conflict);
            }
        }
        Ok(())
    }

    fn finalize_undo_tx(
        &mut self,
        undo_action_id: &str,
        target_act: &ActionJournalEntry,
        decision_id: &str,
        return_pending_decision_id: Option<&str>,
        timestamp: i64,
        restored_uri: Option<String>,
    ) -> Result<UndoArchiveOutcome> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing_undo = Self::read_action(&tx, undo_action_id)?.ok_or(IntakeError::NotFound)?;
        let dup_committed_comp: i64 = tx.query_row(
            "SELECT COUNT(*) FROM action_journal
             WHERE compensates_action_id = ?1 AND id != ?2 AND stage = 'committed'",
            params![target_act.id, undo_action_id],
            |r| r.get(0),
        )?;
        if dup_committed_comp > 0 {
            return Err(IntakeError::Conflict);
        }

        let revoked_replica = if let Some(ref rep_id) = target_act.replica_id {
            let existing = Self::read_replica(&tx, rep_id)?.ok_or(IntakeError::NotFound)?;
            if existing_undo.stage != ActionStage::Committed
                && existing.availability == ReplicaAvailability::Revoked
            {
                return Err(IntakeError::Conflict);
            }
            if existing.availability != ReplicaAvailability::Revoked {
                tx.execute(
                    "UPDATE version_replicas
                     SET availability = 'revoked', updated_at = ?2
                     WHERE id = ?1",
                    params![rep_id, timestamp],
                )?;
            }
            Some(Self::read_replica(&tx, rep_id)?.ok_or(IntakeError::Storage)?)
        } else {
            None
        };

        if let Some(ref item_id) = target_act.intake_item_id {
            Self::insert_decision_idempotent_tx(
                &tx,
                decision_id,
                item_id,
                DecisionKind::Undone,
                target_act.resource_id.as_deref(),
                target_act.version_id.as_deref(),
                target_act.replica_id.as_deref(),
                undo_action_id,
                timestamp,
            )?;
            if let Some(pend_id) = return_pending_decision_id {
                Self::insert_decision_idempotent_tx(
                    &tx,
                    pend_id,
                    item_id,
                    DecisionKind::ReturnedPending,
                    target_act.resource_id.as_deref(),
                    target_act.version_id.as_deref(),
                    target_act.replica_id.as_deref(),
                    undo_action_id,
                    timestamp,
                )?;
            }
        }

        if let Some(ref res_id) = target_act.resource_id {
            refresh_search_doc_tx(&tx, res_id, None, timestamp)?;
        }

        let existing_undo = Self::read_action(&tx, undo_action_id)?.ok_or(IntakeError::NotFound)?;
        if existing_undo.stage != ActionStage::Committed {
            if !existing_undo
                .intent
                .can_transition(existing_undo.stage, ActionStage::Committed)
            {
                return Err(IntakeError::InvalidTransition);
            }
            tx.execute(
                "UPDATE action_journal SET stage='committed', updated_at=?2 WHERE id=?1",
                params![undo_action_id, timestamp],
            )?;
        }

        let undo_journal = Self::read_action(&tx, undo_action_id)?.ok_or(IntakeError::Storage)?;
        tx.commit()?;
        Ok(UndoArchiveOutcome {
            undo_journal,
            revoked_replica,
            restored_uri,
        })
    }

    pub fn undo_archive_action(&mut self, req: &UndoArchiveRequest) -> Result<UndoArchiveOutcome> {
        let _active_guard = acquire_active_action(&req.undo_action_id)?;

        if !valid_str(&req.undo_action_id)
            || !valid_str(&req.batch_id)
            || !valid_str(&req.target_action_id)
            || !valid_str(&req.decision_id)
            || !valid_opt_str(&req.return_pending_decision_id)
            || req.timestamp < 0
        {
            return Err(IntakeError::Invalid);
        }
        if req.return_pending_decision_id.as_deref() == Some(req.decision_id.as_str()) {
            return Err(IntakeError::Conflict);
        }
        if self.get_action(&req.undo_action_id)?.is_some()
            || Self::read_decision(&self.db, &req.decision_id)?.is_some()
            || req
                .return_pending_decision_id
                .as_deref()
                .map(|id| Self::read_decision(&self.db, id))
                .transpose()?
                .flatten()
                .is_some()
        {
            return Err(IntakeError::Conflict);
        }
        let target_act = self
            .get_action(&req.target_action_id)?
            .ok_or(IntakeError::NotFound)?;
        if target_act.stage != ActionStage::Committed {
            return Err(IntakeError::InvalidTransition);
        }
        let existing_comp_count: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM action_journal
             WHERE compensates_action_id=?1 AND stage NOT IN ('failed', 'cancelled', 'conflict_paused')",
            [&target_act.id],
            |r| r.get(0),
        )?;
        if existing_comp_count > 0 {
            return Err(IntakeError::Conflict);
        }
        if let Some(ref rep_id) = target_act.replica_id {
            if let Some(rep) = Self::read_replica(&self.db, rep_id)? {
                if rep.availability == ReplicaAvailability::Revoked {
                    return Err(IntakeError::Conflict);
                }
            }
        }
        let undo_intent = match target_act.intent {
            ActionIntent::CopyArchive => ActionIntent::UndoCopyArchive,
            ActionIntent::FastMoveArchive => ActionIntent::UndoMoveArchive,
            ActionIntent::UndoCopyArchive | ActionIntent::UndoMoveArchive => {
                return Err(IntakeError::InvalidTransition);
            }
        };

        let target_intent_meta = self.read_execution_intent(&target_act.id)?;
        let expected_archived_identity = target_intent_meta
            .as_ref()
            .and_then(|i| i.target_identity.clone())
            .or_else(|| target_act.source_identity.clone());

        let target_uri = target_act.target_uri.clone();
        let restore_uri = match undo_intent {
            ActionIntent::UndoCopyArchive => target_act.source_ref.clone(),
            ActionIntent::UndoMoveArchive => match &req.restore_to_alternate_path {
                Some(alt) => canonical_local_uri(alt)?,
                None => target_act.source_ref.clone(),
            },
            _ => unreachable!(),
        };

        self.plan_action(&NewActionPlan {
            id: req.undo_action_id.clone(),
            batch_id: req.batch_id.clone(),
            intake_item_id: target_act.intake_item_id.clone(),
            intent: undo_intent,
            source_ref: target_uri.clone(),
            source_identity: expected_archived_identity.clone(),
            expected_byte_len: target_act.expected_byte_len,
            staging_uri: None,
            target_uri: restore_uri.clone(),
            resource_id: target_act.resource_id.clone(),
            version_id: target_act.version_id.clone(),
            replica_id: target_act.replica_id.clone(),
            compensates_action_id: Some(target_act.id.clone()),
            created_at: req.timestamp,
        })?;

        self.save_execution_intent(&ActionExecutionIntent {
            action_id: req.undo_action_id.clone(),
            approved_staging_root: None,
            staging_file_name: None,
            staging_identity: None,
            source_mtime_token: None,
            target_identity: None,
            intended_resource_id: None,
            intended_version_id: None,
            intended_replica_id: None,
            intended_decision_id: None,
            intended_project_id: None,
            intended_canonical_name: None,
            intended_category: None,
            intended_sensitivity: None,
            intended_parent_version_id: None,
            intended_version_label: None,
            intended_artifact_version_ref: None,
            undo_target_replica_id: target_act.replica_id.clone(),
            undo_target_version_id: target_act.version_id.clone(),
            undo_target_resource_id: target_act.resource_id.clone(),
            undo_decision_id: Some(req.decision_id.clone()),
            undo_return_decision_id: req.return_pending_decision_id.clone(),
        })?;

        let mut restored_uri: Option<String> = None;
        if undo_intent == ActionIntent::UndoMoveArchive {
            let archived_path = local_path_from_uri(&target_uri)?;
            let archived_parent = archived_path.parent().ok_or(IntakeError::Invalid)?;
            let restore_path = local_path_from_uri(&restore_uri)?;
            let restore_parent = restore_path.parent().ok_or(IntakeError::Invalid)?;
            if validate_local_managed_dir(restore_parent).is_err() {
                let _ = self.advance_action(&ActionProgressUpdate {
                    id: req.undo_action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("RESTORE_DIR_INVALID".into()),
                    updated_at: req.timestamp,
                });
                return Err(IntakeError::Storage);
            }

            let mut archived_file = match open_exclusive_for_rename(&archived_path) {
                Ok(f) => f,
                Err(IntakeError::NotFound) => {
                    let _ = self.advance_action(&ActionProgressUpdate {
                        id: req.undo_action_id.clone(),
                        stage: ActionStage::ConflictPaused,
                        staging_uri: None,
                        final_sha256: None,
                        bytes_copied: None,
                        resource_id: None,
                        version_id: None,
                        replica_id: None,
                        failure_code: Some("ARCHIVED_FILE_MISSING".into()),
                        updated_at: req.timestamp,
                    });
                    return Err(IntakeError::SourceChanged);
                }
                Err(_) => {
                    let _ = self.advance_action(&ActionProgressUpdate {
                        id: req.undo_action_id.clone(),
                        stage: ActionStage::ConflictPaused,
                        staging_uri: None,
                        final_sha256: None,
                        bytes_copied: None,
                        resource_id: None,
                        version_id: None,
                        replica_id: None,
                        failure_code: Some("ARCHIVED_IDENTITY_OR_LINK_INVALID".into()),
                        updated_at: req.timestamp,
                    });
                    return Err(IntakeError::SourceChanged);
                }
            };

            let archived_snap = match inspect_open_file(&archived_file, archived_parent) {
                Ok(s)
                    if s.nlink == 1
                        && expected_archived_identity
                            .as_deref()
                            .is_none_or(|exp| exp == s.identity) =>
                {
                    s
                }
                _ => {
                    drop(archived_file);
                    let _ = self.advance_action(&ActionProgressUpdate {
                        id: req.undo_action_id.clone(),
                        stage: ActionStage::ConflictPaused,
                        staging_uri: None,
                        final_sha256: None,
                        bytes_copied: None,
                        resource_id: None,
                        version_id: None,
                        replica_id: None,
                        failure_code: Some("ARCHIVED_IDENTITY_OR_LINK_INVALID".into()),
                        updated_at: req.timestamp,
                    });
                    return Err(IntakeError::SourceChanged);
                }
            };

            let (actual_sha, read_len) = match hash_open_file_cancellable(&mut archived_file, None)
            {
                Ok(pair) => pair,
                Err(_) => {
                    drop(archived_file);
                    let _ = self.advance_action(&ActionProgressUpdate {
                        id: req.undo_action_id.clone(),
                        stage: ActionStage::ConflictPaused,
                        staging_uri: None,
                        final_sha256: None,
                        bytes_copied: None,
                        resource_id: None,
                        version_id: None,
                        replica_id: None,
                        failure_code: Some("ARCHIVED_IDENTITY_OR_LINK_INVALID".into()),
                        updated_at: req.timestamp,
                    });
                    return Err(IntakeError::SourceChanged);
                }
            };
            let post_hash_snap = inspect_open_file(&archived_file, archived_parent);
            if post_hash_snap.as_ref() != Ok(&archived_snap)
                || read_len != archived_snap.byte_len
                || Some(&actual_sha) != target_act.final_sha256.as_ref()
                || target_act
                    .expected_byte_len
                    .is_some_and(|exp| exp != archived_snap.byte_len as i64)
            {
                drop(archived_file);
                let _ = self.advance_action(&ActionProgressUpdate {
                    id: req.undo_action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("TARGET_MODIFIED_CANNOT_RESTORE_OLD_BYTES".into()),
                    updated_at: req.timestamp,
                });
                return Err(IntakeError::SourceChanged);
            }
            if fs::symlink_metadata(&restore_path).is_ok() {
                drop(archived_file);
                let _ = self.advance_action(&ActionProgressUpdate {
                    id: req.undo_action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("RESTORE_PATH_OCCUPIED".into()),
                    updated_at: req.timestamp,
                });
                return Err(IntakeError::TargetExists);
            }

            let mtime_i64 =
                i64::try_from(archived_snap.mtime_token).map_err(|_| IntakeError::Invalid)?;
            self.set_source_mtime_token(&req.undo_action_id, mtime_i64)?;

            self.advance_action(&ActionProgressUpdate {
                id: req.undo_action_id.clone(),
                stage: ActionStage::Verifying,
                staging_uri: None,
                final_sha256: Some(actual_sha.clone()),
                bytes_copied: target_act.expected_byte_len,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: req.timestamp,
            })?;

            validate_local_managed_dir(restore_parent)?;
            let pre_commit_snap = inspect_open_file(&archived_file, archived_parent);
            if pre_commit_snap.as_ref() != Ok(&archived_snap) {
                drop(archived_file);
                let _ = self.advance_action(&ActionProgressUpdate {
                    id: req.undo_action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("TARGET_MODIFIED_CANNOT_RESTORE_OLD_BYTES".into()),
                    updated_at: req.timestamp,
                });
                return Err(IntakeError::SourceChanged);
            }

            self.advance_action(&ActionProgressUpdate {
                id: req.undo_action_id.clone(),
                stage: ActionStage::Committing,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: req.timestamp,
            })?;

            let restore_res =
                atomic_rename_open_handle_no_replace(&archived_file, &archived_path, &restore_path);
            drop(archived_file);
            match restore_res {
                Ok(()) => {}
                Err(IntakeError::TargetExists) => {
                    let _ = self.advance_action(&ActionProgressUpdate {
                        id: req.undo_action_id.clone(),
                        stage: ActionStage::ConflictPaused,
                        staging_uri: None,
                        final_sha256: None,
                        bytes_copied: None,
                        resource_id: None,
                        version_id: None,
                        replica_id: None,
                        failure_code: Some("RESTORE_PATH_OCCUPIED".into()),
                        updated_at: req.timestamp,
                    });
                    return Err(IntakeError::TargetExists);
                }
                Err(err) => {
                    let _ = self.advance_action(&ActionProgressUpdate {
                        id: req.undo_action_id.clone(),
                        stage: ActionStage::ConflictPaused,
                        staging_uri: None,
                        final_sha256: None,
                        bytes_copied: None,
                        resource_id: None,
                        version_id: None,
                        replica_id: None,
                        failure_code: Some("RESTORE_MOVE_FAILED".into()),
                        updated_at: req.timestamp,
                    });
                    return Err(err);
                }
            }

            let Ok((restored_sha, post_restore)) =
                hash_verified_open_file(&restore_path, Some(&archived_snap.identity), true, None)
            else {
                let _ = self.advance_action(&ActionProgressUpdate {
                    id: req.undo_action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("RESTORED_IDENTITY_MISMATCH".into()),
                    updated_at: req.timestamp,
                });
                return Err(IntakeError::SourceChanged);
            };
            if restored_sha != actual_sha
                || post_restore.byte_len != archived_snap.byte_len
                || post_restore.mtime_token != archived_snap.mtime_token
            {
                let _ = self.advance_action(&ActionProgressUpdate {
                    id: req.undo_action_id.clone(),
                    stage: ActionStage::ConflictPaused,
                    staging_uri: None,
                    final_sha256: None,
                    bytes_copied: None,
                    resource_id: None,
                    version_id: None,
                    replica_id: None,
                    failure_code: Some("RESTORED_IDENTITY_MISMATCH".into()),
                    updated_at: req.timestamp,
                });
                return Err(IntakeError::SourceChanged);
            }
            restored_uri = Some(restore_uri);
        } else {
            self.advance_action(&ActionProgressUpdate {
                id: req.undo_action_id.clone(),
                stage: ActionStage::Verifying,
                staging_uri: None,
                final_sha256: target_act.final_sha256.clone(),
                bytes_copied: target_act.expected_byte_len,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: req.timestamp,
            })?;
            self.advance_action(&ActionProgressUpdate {
                id: req.undo_action_id.clone(),
                stage: ActionStage::Committing,
                staging_uri: None,
                final_sha256: None,
                bytes_copied: None,
                resource_id: None,
                version_id: None,
                replica_id: None,
                failure_code: None,
                updated_at: req.timestamp,
            })?;
        }

        self.finalize_undo_tx(
            &req.undo_action_id,
            &target_act,
            &req.decision_id,
            req.return_pending_decision_id.as_deref(),
            req.timestamp,
            restored_uri,
        )
    }

    #[cfg(test)]
    pub(super) fn write_test_intent(&mut self, intent: &ActionExecutionIntent) -> Result<()> {
        self.save_execution_intent(intent)
    }
}
