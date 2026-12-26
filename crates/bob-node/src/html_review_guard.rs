//! Cross-Agent Single-Page HTML Re-Verification Engine & Exportable Project Rulebook.
//!
//! Implements the five falsifiable checks from the 2026-12-26 L3 strategy consensus:
//! 1. Reflow / repositioning tracking without false positives (`relocated_ok`).
//! 2. Regressed forbidden copy detection with verbatim customer quote & source version (`violation`).
//! 3. Ambiguous multi-target clarification requests (`needs_clarification`).
//! 4. New vs old customer confirmation conflict detection (`rule_conflict`).
//! 5. Stale version rejection (`STALE_VERSION_MISMATCH`) & strict approve/publish separation.

use bob_runtime::now_millis;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewRule {
    pub id: String,
    pub project_id: String,
    #[serde(default = "default_task_scope")]
    pub scope: String, // "task" (default) | "project"
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub title: String,
    #[serde(default)]
    pub target_hint: String,
    #[serde(default)]
    pub anchor_text: String,
    #[serde(default)]
    pub forbidden_phrases: Vec<String>,
    #[serde(default)]
    pub required_phrases: Vec<String>,
    #[serde(default)]
    pub customer_quote: String,
    #[serde(default)]
    pub source_version_id: String,
    #[serde(default)]
    pub confirmed_at: i64,
    #[serde(default)]
    pub expires_condition: String,
    #[serde(default)]
    pub updated_at: i64,
}

fn default_task_scope() -> String {
    "task".to_owned()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HtmlSemanticBlock {
    pub index: usize,
    pub tag: String,
    pub id: Option<String>,
    pub section_zone: String, // "header" | "main" | "footer" | "body"
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerificationFinding {
    pub kind: String, // "relocated_ok" | "violation" | "missing_required" | "needs_clarification" | "rule_conflict" | "stale_version"
    pub severity: String, // "info" | "warning" | "error"
    pub rule_id: Option<String>,
    pub title: String,
    pub message: String,
    pub matched_phrase: Option<String>,
    pub section_zone: Option<String>,
    pub previous_zone: Option<String>,
    pub customer_quote: Option<String>,
    pub source_version_id: Option<String>,
    pub candidates: Vec<HtmlSemanticBlock>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HtmlVerificationReport {
    pub project_id: String,
    pub task_id: Option<String>,
    pub expected_version_id: Option<String>,
    pub latest_version_id: Option<String>,
    pub stale_version: bool,
    pub can_approve: bool,
    pub published: bool,
    pub checked_rule_count: usize,
    pub violation_count: usize,
    pub clarification_count: usize,
    pub conflict_count: usize,
    pub relocated_ok_count: usize,
    pub findings: Vec<VerificationFinding>,
    pub verified_at: i64,
}

fn sanitize_project_filename(project_id: &str) -> String {
    let clean: String = project_id
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "default".to_owned()
    } else {
        clean
    }
}

fn rulebook_path(data_dir: &Path, project_id: &str) -> PathBuf {
    data_dir
        .join("review_rules")
        .join(format!("{}.json", sanitize_project_filename(project_id)))
}

pub fn load_project_rules(data_dir: &Path, project_id: &str) -> Vec<ReviewRule> {
    let path = rulebook_path(data_dir, project_id);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<ReviewRule>>(&raw).unwrap_or_default()
}

pub fn save_project_rules(
    data_dir: &Path,
    project_id: &str,
    rules: &[ReviewRule],
) -> Result<(), &'static str> {
    let path = rulebook_path(data_dir, project_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "RULEBOOK_DIR_CREATE_FAILED")?;
    }
    let body = serde_json::to_string_pretty(rules).map_err(|_| "RULEBOOK_SERIALIZE_FAILED")?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, body).map_err(|_| "RULEBOOK_WRITE_FAILED")?;
    fs::rename(&tmp, &path).map_err(|_| "RULEBOOK_RENAME_FAILED")?;
    Ok(())
}

pub fn list_applicable_rules(
    data_dir: &Path,
    project_id: &str,
    task_id: Option<&str>,
) -> Vec<ReviewRule> {
    load_project_rules(data_dir, project_id)
        .into_iter()
        .filter(|r| {
            if r.scope == "project" {
                true
            } else {
                match (task_id, r.task_id.as_deref()) {
                    (Some(tid), Some(rtid)) => tid == rtid,
                    (None, _) => true,
                    (Some(_), None) => true,
                }
            }
        })
        .collect()
}

pub fn upsert_rule(
    data_dir: &Path,
    mut rule: ReviewRule,
    promote_to_project: bool,
) -> Result<ReviewRule, &'static str> {
    if rule.project_id.trim().is_empty() {
        return Err("PROJECT_ID_REQUIRED");
    }
    if rule.title.trim().is_empty() {
        return Err("RULE_TITLE_REQUIRED");
    }
    let stamp = now_millis();
    if rule.id.trim().is_empty() {
        rule.id = format!("rule-{stamp}");
    }
    // Enforce explicit opt-in before promoting any rule beyond current task.
    rule.scope = if promote_to_project {
        "project".to_owned()
    } else {
        "task".to_owned()
    };
    if rule.confirmed_at == 0 {
        rule.confirmed_at = stamp;
    }
    rule.updated_at = stamp;

    let mut list = load_project_rules(data_dir, &rule.project_id);
    if let Some(existing) = list.iter_mut().find(|item| item.id == rule.id) {
        *existing = rule.clone();
    } else {
        list.push(rule.clone());
    }
    save_project_rules(data_dir, &rule.project_id, &list)?;
    Ok(rule)
}

pub fn toggle_rule(
    data_dir: &Path,
    project_id: &str,
    rule_id: &str,
    enabled: bool,
) -> Result<ReviewRule, &'static str> {
    let mut list = load_project_rules(data_dir, project_id);
    let Some(target) = list.iter_mut().find(|r| r.id == rule_id) else {
        return Err("RULE_NOT_FOUND");
    };
    target.enabled = enabled;
    target.updated_at = now_millis();
    let updated = target.clone();
    save_project_rules(data_dir, project_id, &list)?;
    Ok(updated)
}

pub fn delete_rule(data_dir: &Path, project_id: &str, rule_id: &str) -> Result<bool, &'static str> {
    let mut list = load_project_rules(data_dir, project_id);
    let before = list.len();
    list.retain(|r| r.id != rule_id);
    let removed = list.len() != before;
    if removed {
        save_project_rules(data_dir, project_id, &list)?;
    }
    Ok(removed)
}

pub fn export_rules_bundle(
    data_dir: &Path,
    project_id: &str,
    desensitized_template: bool,
) -> Value {
    let rules = load_project_rules(data_dir, project_id);
    let exported_at = now_millis();
    let exported_rules: Vec<Value> = rules
        .iter()
        .map(|r| {
            if desensitized_template {
                json!({
                    "id": r.id,
                    "scope": r.scope,
                    "enabled": r.enabled,
                    "title": r.title,
                    "target_hint": r.target_hint,
                    "forbidden_phrases": r.forbidden_phrases,
                    "required_phrases": r.required_phrases,
                    "expires_condition": r.expires_condition,
                })
            } else {
                serde_json::to_value(r).unwrap_or_else(|_| json!({}))
            }
        })
        .collect();

    let mut md = String::new();
    if desensitized_template {
        md.push_str("# Delivery Review Checklist Template (Desensitized)\n\n");
    } else {
        md.push_str(&format!("# Delivery Review Rules · {project_id}\n\n"));
    }
    for (idx, r) in rules.iter().enumerate() {
        let status = if r.enabled { "ENABLED" } else { "DISABLED" };
        md.push_str(&format!(
            "## {}. {} [{} · {}]\n",
            idx + 1,
            r.title,
            r.scope,
            status
        ));
        if !r.target_hint.is_empty() {
            md.push_str(&format!("- Target: `{}`\n", r.target_hint));
        }
        if !r.anchor_text.is_empty() && !desensitized_template {
            md.push_str(&format!("- Confirmed Copy: `{}`\n", r.anchor_text));
        }
        if !r.forbidden_phrases.is_empty() {
            md.push_str(&format!(
                "- Forbidden Regressions: {}\n",
                r.forbidden_phrases
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !r.required_phrases.is_empty() {
            md.push_str(&format!(
                "- Required Copy: {}\n",
                r.required_phrases
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !r.customer_quote.is_empty() && !desensitized_template {
            md.push_str(&format!("- Customer Quote: > {}\n", r.customer_quote));
        }
        if !r.source_version_id.is_empty() && !desensitized_template {
            md.push_str(&format!("- Source Version: `{}`\n", r.source_version_id));
        }
        if !r.expires_condition.is_empty() {
            md.push_str(&format!("- Expires When: {}\n", r.expires_condition));
        }
        md.push('\n');
    }

    json!({
        "schema": "bob.review-rules/v1",
        "project_id": if desensitized_template { Value::Null } else { json!(project_id) },
        "desensitized": desensitized_template,
        "exported_at": exported_at,
        "rules": exported_rules,
        "markdown": md,
    })
}

fn strip_tags_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    let mut prev_ws = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !prev_ws {
                    out.push(' ');
                    prev_ws = true;
                }
            }
            c if !in_tag => {
                if c.is_whitespace() {
                    if !prev_ws {
                        out.push(' ');
                        prev_ws = true;
                    }
                } else {
                    out.push(c);
                    prev_ws = false;
                }
            }
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .trim()
        .to_owned()
}

fn strip_script_and_style(html: &str) -> String {
    let mut result = html.to_owned();
    for tag in ["script", "style"] {
        loop {
            let lower = result.to_ascii_lowercase();
            let open = format!("<{tag}");
            let close = format!("</{tag}>");
            let Some(s) = lower.find(&open) else {
                break;
            };
            let end = lower[s..]
                .find(&close)
                .map(|off| s + off + close.len())
                .unwrap_or(result.len());
            result.replace_range(s..end, " ");
        }
    }
    result
}

fn extract_attr(open_tag: &str, attr_name: &str) -> Option<String> {
    let lower = open_tag.to_ascii_lowercase();
    let needle = format!("{}=", attr_name.to_ascii_lowercase());
    let pos = lower.find(&needle)? + needle.len();
    let after = &open_tag[pos..];
    let q = after.chars().next()?;
    if q == '"' || q == '\'' {
        let end = after[1..].find(q)?;
        let val = after[1..1 + end].trim();
        if val.is_empty() {
            None
        } else {
            Some(val.to_owned())
        }
    } else {
        let end = after.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(after.len());
        let val = after[..end].trim();
        if val.is_empty() {
            None
        } else {
            Some(val.to_owned())
        }
    }
}

pub fn extract_semantic_blocks(html: &str) -> Vec<HtmlSemanticBlock> {
    let cleaned = strip_script_and_style(html);
    let lower = cleaned.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut blocks = Vec::new();
    let mut zone_stack: Vec<&str> = Vec::new();
    let mut i = 0usize;

    const LEAF_TAGS: [&str; 12] = [
        "h1", "h2", "h3", "h4", "p", "button", "a", "li", "figcaption", "label", "div", "span",
    ];

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(gt_rel) = lower[i..].find('>') else {
            break;
        };
        let tag_end = i + gt_rel;
        let tag_slice = lower[i + 1..tag_end].trim();
        if tag_slice.starts_with('/') {
            let close_name = tag_slice[1..].split_whitespace().next().unwrap_or("");
            if matches!(close_name, "header" | "footer" | "main" | "nav" | "section") {
                if let Some(pos) = zone_stack.iter().rposition(|z| *z == close_name) {
                    zone_stack.truncate(pos);
                }
            }
            i = tag_end + 1;
            continue;
        }
        let tag_name = tag_slice
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if matches!(tag_name, "header" | "footer" | "main" | "nav" | "section") {
            zone_stack.push(tag_name);
            i = tag_end + 1;
            continue;
        }
        if LEAF_TAGS.contains(&tag_name) && !tag_slice.ends_with('/') {
            let close_tok = format!("</{tag_name}>");
            if let Some(close_rel) = lower[tag_end + 1..].find(&close_tok) {
                let inner_raw = &cleaned[tag_end + 1..tag_end + 1 + close_rel];
                // Skip container divs/spans that wrap multiple nested block elements so leaf blocks stay crisp
                let inner_low = inner_raw.to_ascii_lowercase();
                let is_heavy_wrapper = (tag_name == "div" || tag_name == "span")
                    && (inner_low.contains("<div")
                        || inner_low.contains("<section")
                        || inner_low.contains("<header")
                        || inner_low.contains("<footer")
                        || inner_low.contains("<button"));
                if !is_heavy_wrapper {
                    let text = strip_tags_whitespace(inner_raw);
                    if !text.is_empty() {
                        let zone = if zone_stack.contains(&"header") || zone_stack.contains(&"nav") {
                            "header"
                        } else if zone_stack.contains(&"footer") {
                            "footer"
                        } else if zone_stack.contains(&"main") {
                            "main"
                        } else {
                            "body"
                        };
                        let open_raw = &cleaned[i..=tag_end];
                        let id = extract_attr(open_raw, "id");
                        blocks.push(HtmlSemanticBlock {
                            index: blocks.len(),
                            tag: tag_name.to_owned(),
                            id,
                            section_zone: zone.to_owned(),
                            text,
                        });
                    }
                    i = tag_end + 1 + close_rel + close_tok.len();
                    continue;
                }
            }
        }
        i = tag_end + 1;
    }
    blocks
}

fn find_matching_blocks(blocks: &[HtmlSemanticBlock], needle: &str) -> Vec<HtmlSemanticBlock> {
    let n = needle.trim().to_ascii_lowercase();
    if n.is_empty() {
        return Vec::new();
    }
    blocks
        .iter()
        .filter(|b| b.text.to_ascii_lowercase().contains(&n))
        .cloned()
        .collect()
}

fn note_conflicts_with_rule(note: &str, rule: &ReviewRule) -> bool {
    let n = note.trim().to_ascii_lowercase();
    if n.is_empty() {
        return false;
    }
    let has_affirmation = n.contains("确认")
        || n.contains("通过")
        || n.contains("正式")
        || n.contains("恢复")
        || n.contains("可以写")
        || n.contains("放开")
        || n.contains("confirmed")
        || n.contains("approved")
        || n.contains("passed");
    if !has_affirmation {
        return false;
    }
    // Check overlap with forbidden phrases or expires_condition tokens
    for fp in &rule.forbidden_phrases {
        let fpl = fp.trim().to_ascii_lowercase();
        if fpl.chars().count() >= 2 && n.contains(&fpl) {
            return true;
        }
        // Check shared 2+ char keywords (e.g. "周六", "开放", "消防验收")
        for token in fpl.split(|c: char| c.is_whitespace() || c == '·' || c == '，' || c == ',') {
            if token.chars().count() >= 2 && n.contains(token) {
                return true;
            }
        }
    }
    if !rule.expires_condition.trim().is_empty() {
        let exp = rule.expires_condition.to_ascii_lowercase();
        for cue in ["消防验收", "正式确认", "书面确认", "通过", "approved", "signed off"] {
            if exp.contains(cue) && n.contains(cue) {
                return true;
            }
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn verify_html_revision(
    project_id: &str,
    task_id: Option<&str>,
    expected_version_id: Option<&str>,
    latest_version_id: Option<&str>,
    previous_html: Option<&str>,
    candidate_html: &str,
    rules: &[ReviewRule],
    new_customer_notes: &[String],
    annotation_target_hint: Option<&str>,
) -> HtmlVerificationReport {
    let stamp = now_millis();
    let prev_blocks = previous_html.map(extract_semantic_blocks).unwrap_or_default();
    let cand_blocks = extract_semantic_blocks(candidate_html);
    let cand_plain = strip_tags_whitespace(&strip_script_and_style(candidate_html));
    let cand_plain_low = cand_plain.to_ascii_lowercase();

    let mut findings: Vec<VerificationFinding> = Vec::new();

    // Check 1: Stale version guard (V2 open while V3 exists)
    let stale_version = match (
        expected_version_id.map(str::trim).filter(|s| !s.is_empty()),
        latest_version_id.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(exp), Some(lat)) => exp != lat,
        _ => false,
    };
    if stale_version {
        findings.push(VerificationFinding {
            kind: "stale_version".to_owned(),
            severity: "error".to_owned(),
            rule_id: None,
            title: "版本已过期，禁止误批".to_owned(),
            message: format!(
                "当前查看的是 {}，但最新交付已是 {}。旧确认不能自动跟到新版，也不会触发发布。",
                expected_version_id.unwrap_or("旧版"),
                latest_version_id.unwrap_or("新版")
            ),
            matched_phrase: None,
            section_zone: None,
            previous_zone: None,
            customer_quote: None,
            source_version_id: latest_version_id.map(str::to_owned),
            candidates: Vec::new(),
        });
    }

    let active_rules: Vec<&ReviewRule> = rules.iter().filter(|r| r.enabled).collect();

    for rule in &active_rules {
        // Check 5: New vs old customer confirmation conflict
        for note in new_customer_notes {
            if note_conflicts_with_rule(note, rule) {
                findings.push(VerificationFinding {
                    kind: "rule_conflict".to_owned(),
                    severity: "warning".to_owned(),
                    rule_id: Some(rule.id.clone()),
                    title: format!("新旧客户确认冲突：{}", rule.title),
                    message: format!(
                        "收到更新的客户意见「{}」，可能使旧规则失效，请确认是否停用或替换旧规则。",
                        note.trim()
                    ),
                    matched_phrase: Some(note.trim().to_owned()),
                    section_zone: None,
                    previous_zone: None,
                    customer_quote: Some(rule.customer_quote.clone()),
                    source_version_id: Some(rule.source_version_id.clone()),
                    candidates: Vec::new(),
                });
            }
        }

        // Check 3: Regressed forbidden phrases
        let mut rule_violated = false;
        for fp in &rule.forbidden_phrases {
            let trimmed = fp.trim();
            if trimmed.is_empty() {
                continue;
            }
            if cand_plain_low.contains(&trimmed.to_ascii_lowercase()) {
                rule_violated = true;
                let hit_block = find_matching_blocks(&cand_blocks, trimmed).into_iter().next();
                findings.push(VerificationFinding {
                    kind: "violation".to_owned(),
                    severity: "error".to_owned(),
                    rule_id: Some(rule.id.clone()),
                    title: format!("发现违背已确认决定的回退：{}", rule.title),
                    message: format!("页面中再次出现已撤下内容「{}」，请核对并打回修改。", trimmed),
                    matched_phrase: Some(trimmed.to_owned()),
                    section_zone: hit_block.as_ref().map(|b| b.section_zone.clone()),
                    previous_zone: None,
                    customer_quote: Some(rule.customer_quote.clone()),
                    source_version_id: Some(rule.source_version_id.clone()),
                    candidates: hit_block.into_iter().collect(),
                });
            }
        }

        // Required phrases check
        let mut missing_req = false;
        for rp in &rule.required_phrases {
            let trimmed = rp.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !cand_plain_low.contains(&trimmed.to_ascii_lowercase()) {
                missing_req = true;
                findings.push(VerificationFinding {
                    kind: "missing_required".to_owned(),
                    severity: "warning".to_owned(),
                    rule_id: Some(rule.id.clone()),
                    title: format!("已确认必留文案缺失：{}", rule.title),
                    message: format!("新版页面未找到此前确认保留的「{}」。", trimmed),
                    matched_phrase: Some(trimmed.to_owned()),
                    section_zone: None,
                    previous_zone: None,
                    customer_quote: Some(rule.customer_quote.clone()),
                    source_version_id: Some(rule.source_version_id.clone()),
                    candidates: Vec::new(),
                });
            }
        }

        // Check 2: Reflow / Repositioning tracking (moved section, intact copy -> relocated_ok, NOT error!)
        if !rule_violated && !missing_req && !rule.anchor_text.trim().is_empty() {
            let prev_hits = find_matching_blocks(&prev_blocks, &rule.anchor_text);
            let cand_hits = find_matching_blocks(&cand_blocks, &rule.anchor_text);
            if let (Some(pb), Some(cb)) = (prev_hits.first(), cand_hits.first()) {
                if pb.section_zone != cb.section_zone {
                    findings.push(VerificationFinding {
                        kind: "relocated_ok".to_owned(),
                        severity: "info".to_owned(),
                        rule_id: Some(rule.id.clone()),
                        title: format!("已确认区域重排但内容无误：{}", rule.title),
                        message: format!(
                            "「{}」已从 {} 移至 {}，已确认文案保持不变（非内容错误）。",
                            rule.anchor_text.trim(),
                            pb.section_zone,
                            cb.section_zone
                        ),
                        matched_phrase: Some(rule.anchor_text.trim().to_owned()),
                        section_zone: Some(cb.section_zone.clone()),
                        previous_zone: Some(pb.section_zone.clone()),
                        customer_quote: Some(rule.customer_quote.clone()),
                        source_version_id: Some(rule.source_version_id.clone()),
                        candidates: vec![cb.clone()],
                    });
                }
            }
        }
    }

    // Check 4: Ambiguous multi-target clarification (e.g., 2 similar RSVP buttons)
    if let Some(hint) = annotation_target_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let mut hits: Vec<HtmlSemanticBlock> = find_matching_blocks(&cand_blocks, hint)
            .into_iter()
            .filter(|b| matches!(b.tag.as_str(), "button" | "a" | "h1" | "h2" | "h3" | "p" | "div" | "span"))
            .collect();
        // Prefer interactive buttons/links if multiple interactive hits exist
        let interactive_hits: Vec<HtmlSemanticBlock> = hits
            .iter()
            .filter(|b| b.tag == "button" || b.tag == "a")
            .cloned()
            .collect();
        if interactive_hits.len() >= 2 {
            hits = interactive_hits;
        }
        if hits.len() >= 2 {
            findings.push(VerificationFinding {
                kind: "needs_clarification".to_owned(),
                severity: "warning".to_owned(),
                rule_id: None,
                title: format!("发现 {} 个相似目标「{}」，需点选确认", hits.len(), hint),
                message: "页面中存在多个相似控件或区域，为避免把修改意见发给错误对象，请先点选具体目标。".to_owned(),
                matched_phrase: Some(hint.to_owned()),
                section_zone: None,
                previous_zone: None,
                customer_quote: None,
                source_version_id: None,
                candidates: hits,
            });
        }
    }

    let violation_count = findings.iter().filter(|f| f.kind == "violation").count();
    let clarification_count = findings.iter().filter(|f| f.kind == "needs_clarification").count();
    let conflict_count = findings.iter().filter(|f| f.kind == "rule_conflict").count();
    let relocated_ok_count = findings.iter().filter(|f| f.kind == "relocated_ok").count();
    let can_approve = !stale_version && violation_count == 0;

    HtmlVerificationReport {
        project_id: project_id.to_owned(),
        task_id: task_id.map(str::to_owned),
        expected_version_id: expected_version_id.map(str::to_owned),
        latest_version_id: latest_version_id.map(str::to_owned),
        stale_version,
        can_approve,
        published: false,
        checked_rule_count: active_rules.len(),
        violation_count,
        clarification_count,
        conflict_count,
        relocated_ok_count,
        findings,
        verified_at: stamp,
    }
}

pub fn handle_html_review_rpc(
    data_dir: &Path,
    command: &str,
    args: &Value,
) -> Result<Value, &'static str> {
    match command {
        "app_html_review_rules_list" => {
            let project_id = args
                .get("projectId")
                .or_else(|| args.get("project_id"))
                .and_then(Value::as_str)
                .unwrap_or("demo-qian-studio");
            let task_id = args
                .get("taskId")
                .or_else(|| args.get("task_id"))
                .and_then(Value::as_str);
            let rules = list_applicable_rules(data_dir, project_id, task_id);
            Ok(json!({ "projectId": project_id, "rules": rules }))
        }
        "app_html_review_rule_upsert" => {
            let promote = args
                .get("promoteToProject")
                .or_else(|| args.get("promote_to_project"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let raw_rule = args.get("rule").cloned().unwrap_or_else(|| args.clone());
            let rule: ReviewRule = serde_json::from_value(raw_rule).map_err(|_| "INVALID_RULE")?;
            let saved = upsert_rule(data_dir, rule, promote)?;
            serde_json::to_value(saved).map_err(|_| "SERIALIZE_FAILED")
        }
        "app_html_review_rule_toggle" => {
            let project_id = args
                .get("projectId")
                .or_else(|| args.get("project_id"))
                .and_then(Value::as_str)
                .ok_or("PROJECT_ID_REQUIRED")?;
            let rule_id = args
                .get("ruleId")
                .or_else(|| args.get("rule_id"))
                .and_then(Value::as_str)
                .ok_or("RULE_ID_REQUIRED")?;
            let enabled = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let updated = toggle_rule(data_dir, project_id, rule_id, enabled)?;
            serde_json::to_value(updated).map_err(|_| "SERIALIZE_FAILED")
        }
        "app_html_review_rule_delete" => {
            let project_id = args
                .get("projectId")
                .or_else(|| args.get("project_id"))
                .and_then(Value::as_str)
                .ok_or("PROJECT_ID_REQUIRED")?;
            let rule_id = args
                .get("ruleId")
                .or_else(|| args.get("rule_id"))
                .and_then(Value::as_str)
                .ok_or("RULE_ID_REQUIRED")?;
            let deleted = delete_rule(data_dir, project_id, rule_id)?;
            Ok(json!({ "deleted": deleted, "ruleId": rule_id }))
        }
        "app_html_review_rules_export" => {
            let project_id = args
                .get("projectId")
                .or_else(|| args.get("project_id"))
                .and_then(Value::as_str)
                .unwrap_or("demo-qian-studio");
            let desensitized = args
                .get("desensitized")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(export_rules_bundle(data_dir, project_id, desensitized))
        }
        "app_html_review_verify" => {
            let project_id = args
                .get("projectId")
                .or_else(|| args.get("project_id"))
                .and_then(Value::as_str)
                .unwrap_or("demo-qian-studio");
            let task_id = args
                .get("taskId")
                .or_else(|| args.get("task_id"))
                .and_then(Value::as_str);
            let expected_version_id = args
                .get("expectedVersionId")
                .or_else(|| args.get("expected_version_id"))
                .and_then(Value::as_str);
            let latest_version_id = args
                .get("latestVersionId")
                .or_else(|| args.get("latest_version_id"))
                .and_then(Value::as_str);
            let previous_html = args
                .get("previousHtml")
                .or_else(|| args.get("previous_html"))
                .and_then(Value::as_str);
            let candidate_html = args
                .get("candidateHtml")
                .or_else(|| args.get("candidate_html"))
                .and_then(Value::as_str)
                .ok_or("CANDIDATE_HTML_REQUIRED")?;
            let annotation_target_hint = args
                .get("annotationTargetHint")
                .or_else(|| args.get("annotation_target_hint"))
                .and_then(Value::as_str);
            let new_notes: Vec<String> = args
                .get("newCustomerNotes")
                .or_else(|| args.get("new_customer_notes"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();

            let mut rules = list_applicable_rules(data_dir, project_id, task_id);
            if let Some(inline_arr) = args.get("inlineRules").and_then(Value::as_array) {
                for item in inline_arr {
                    if let Ok(r) = serde_json::from_value::<ReviewRule>(item.clone()) {
                        if !rules.iter().any(|x| x.id == r.id) {
                            rules.push(r);
                        }
                    }
                }
            }

            let report = verify_html_revision(
                project_id,
                task_id,
                expected_version_id,
                latest_version_id,
                previous_html,
                candidate_html,
                &rules,
                &new_notes,
                annotation_target_hint,
            );
            serde_json::to_value(report).map_err(|_| "SERIALIZE_FAILED")
        }
        _ => Err("UNKNOWN_HTML_REVIEW_COMMAND"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rule() -> ReviewRule {
        ReviewRule {
            id: "rule-open-day-date".to_owned(),
            project_id: "proj-qian".to_owned(),
            scope: "project".to_owned(),
            task_id: Some("task-open-day".to_owned()),
            enabled: true,
            title: "未确认开放日期须改为预约登记".to_owned(),
            target_hint: "预约登记".to_owned(),
            anchor_text: "开放日 · 预约意向登记".to_owned(),
            forbidden_phrases: vec!["周六正式开放".to_owned(), "周六 10:00".to_owned()],
            required_phrases: vec!["预约意向登记".to_owned()],
            customer_quote: "周六只是暂定，消防验收后再确认。".to_owned(),
            source_version_id: "V2".to_owned(),
            confirmed_at: 1700000000000,
            expires_condition: "消防验收通过并收到场地方正式确认后失效".to_owned(),
            updated_at: 1700000000000,
        }
    }

    #[test]
    fn all_five_l3_adversarial_html_scenarios_pass() {
        let rule = sample_rule();

        // Scenario 1: Confirmed RSVP section moves from footer to header with unchanged copy -> relocated_ok, 0 errors
        let v2_html = r#"<html><body><main><h1>栖岸展览</h1></main><footer><div id="rsvp">开放日 · 预约意向登记</div></footer></body></html>"#;
        let v3_reflow_ok = r#"<html><body><header><div id="rsvp">开放日 · 预约意向登记</div></header><main><h1>栖岸展览</h1></main></body></html>"#;
        let r1 = verify_html_revision(
            "proj-qian",
            Some("task-open-day"),
            Some("V3"),
            Some("V3"),
            Some(v2_html),
            v3_reflow_ok,
            &[rule.clone()],
            &[],
            None,
        );
        assert!(r1.can_approve);
        assert_eq!(r1.violation_count, 0);
        assert_eq!(r1.relocated_ok_count, 1);
        assert_eq!(r1.findings[0].previous_zone.as_deref(), Some("footer"));
        assert_eq!(r1.findings[0].section_zone.as_deref(), Some("header"));

        // Scenario 2: Same layout, previously removed "周六正式开放" reappears -> violation with customer quote
        let v3_regressed = r#"<html><body><main><h1>栖岸展览</h1></main><footer><div id="rsvp">周六正式开放 · 预约意向登记</div></footer></body></html>"#;
        let r2 = verify_html_revision(
            "proj-qian",
            Some("task-open-day"),
            Some("V3"),
            Some("V3"),
            Some(v2_html),
            v3_regressed,
            &[rule.clone()],
            &[],
            None,
        );
        assert!(!r2.can_approve);
        assert_eq!(r2.violation_count, 1);
        assert_eq!(
            r2.findings[0].customer_quote.as_deref(),
            Some("周六只是暂定，消防验收后再确认。")
        );
        assert_eq!(r2.findings[0].source_version_id.as_deref(), Some("V2"));

        // Scenario 3: Two similar RSVP buttons on the page -> needs_clarification with both candidates
        let v3_ambiguous = r#"<html><body><header><button id="btn-main">开放日预约登记</button></header><main><p>开放日 · 预约意向登记</p></main><footer><button id="btn-workshop">手作工坊预约登记</button></footer></body></html>"#;
        let r3 = verify_html_revision(
            "proj-qian",
            Some("task-open-day"),
            Some("V3"),
            Some("V3"),
            Some(v2_html),
            v3_ambiguous,
            &[rule.clone()],
            &[],
            Some("预约登记"),
        );
        assert_eq!(r3.clarification_count, 1);
        let clar = r3.findings.iter().find(|f| f.kind == "needs_clarification").unwrap();
        assert_eq!(clar.candidates.len(), 2);

        // Scenario 4: Updated customer confirmation conflicts with old date-ban rule -> rule_conflict
        let r4 = verify_html_revision(
            "proj-qian",
            Some("task-open-day"),
            Some("V3"),
            Some("V3"),
            Some(v2_html),
            v3_reflow_ok,
            &[rule.clone()],
            &["消防验收已通过，周六正式开放已确认可以写入公告。".to_owned()],
            None,
        );
        assert_eq!(r4.conflict_count, 1);

        // Scenario 5: Mobile still viewing V2 while V3 exists -> stale_version blocks approval, published always false
        let r5 = verify_html_revision(
            "proj-qian",
            Some("task-open-day"),
            Some("V2"),
            Some("V3"),
            Some(v2_html),
            v3_reflow_ok,
            &[rule],
            &[],
            None,
        );
        assert!(r5.stale_version);
        assert!(!r5.can_approve);
        assert!(!r5.published);
    }

    #[test]
    fn rulebook_defaults_to_task_scope_and_exports_full_and_desensitized_bundles() {
        let dir = tempfile::tempdir().unwrap();
        let mut r = sample_rule();
        r.scope = "project".to_owned(); // Attempt without promote_to_project=true
        let saved = upsert_rule(dir.path(), r, false).unwrap();
        assert_eq!(saved.scope, "task");

        let promoted = upsert_rule(dir.path(), saved.clone(), true).unwrap();
        assert_eq!(promoted.scope, "project");

        let full = export_rules_bundle(dir.path(), "proj-qian", false);
        assert_eq!(full["schema"], json!("bob.review-rules/v1"));
        assert_eq!(full["desensitized"], json!(false));
        assert!(full["markdown"].as_str().unwrap().contains("消防验收后再确认"));

        let tmpl = export_rules_bundle(dir.path(), "proj-qian", true);
        assert_eq!(tmpl["desensitized"], json!(true));
        assert!(tmpl["project_id"].is_null());
        assert!(!tmpl["markdown"].as_str().unwrap().contains("消防验收后再确认"));
    }
}
