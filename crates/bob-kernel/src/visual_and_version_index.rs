//! WP-P1.5: Design Reference Fuzzy Visual Clue Index & Commercial Negotiation Multi-Version Tracker
//! (`BOB-D-022` & `GENOME §07.4` compliant).
//!
//! Preserves strict physical storage isolation:
//! - Uses dedicated SQLite tables (`visual_clue_records`, `visual_clue_fts`,
//!   `negotiation_term_entries`) completely separate from generic `kb_fts` so ungraded/private
//!   design references and commercial negotiation bottomlines NEVER leak into `kb_fts` or peer sync.
//! - Reuses `AudienceMode`, `SensitivityLevel`, `DelegationMode`, and `RecordClass` from
//!   `crate::federated_retrieval`.
//! - Enforces deterministic Pre-Cloud and Pre-LLM authorization gates with honest `blind_spots`.

use crate::app::LocalApp;
use crate::federated_retrieval::{
    is_blocked_for_audience, AudienceMode, DelegationMode, RecordClass, SensitivityLevel,
};
use crate::outbox::{Error, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

const VISUAL_AND_VERSION_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS visual_clue_records (
    id TEXT PRIMARY KEY,
    project_id TEXT,
    source_ref TEXT NOT NULL,
    origin_sha256 TEXT NOT NULL,
    delegation_mode TEXT NOT NULL,
    sensitivity TEXT NOT NULL,
    allow_cloud_llm INTEGER NOT NULL DEFAULT 0,
    materials_json TEXT NOT NULL DEFAULT '[]',
    colors_json TEXT NOT NULL DEFAULT '[]',
    architectural_elements_json TEXT NOT NULL DEFAULT '[]',
    lighting_json TEXT NOT NULL DEFAULT '[]',
    ocr_text TEXT NOT NULL DEFAULT '',
    caption_summary TEXT NOT NULL DEFAULT '',
    tags_json TEXT NOT NULL DEFAULT '[]',
    captured_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_visual_clue_project
    ON visual_clue_records(project_id, captured_at DESC);

CREATE INDEX IF NOT EXISTS idx_visual_clue_sha
    ON visual_clue_records(origin_sha256);

CREATE VIRTUAL TABLE IF NOT EXISTS visual_clue_fts USING fts5(
    clue_id UNINDEXED,
    materials,
    colors,
    architectural_elements,
    lighting,
    ocr_text,
    caption_summary,
    tags,
    tokenize='unicode61'
);

CREATE TABLE IF NOT EXISTS negotiation_term_entries (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    counterparty TEXT NOT NULL,
    topic TEXT NOT NULL,
    original_text TEXT NOT NULL,
    original_value_text TEXT NOT NULL,
    normalized_unit TEXT,
    normalized_value REAL,
    status TEXT NOT NULL,
    sensitivity TEXT NOT NULL,
    proposed_by TEXT NOT NULL,
    proposed_at INTEGER NOT NULL,
    source_ref TEXT NOT NULL,
    supersedes_id TEXT
);

CREATE INDEX IF NOT EXISTS idx_neg_term_timeline
    ON negotiation_term_entries(project_id, counterparty, topic, proposed_at ASC);

CREATE INDEX IF NOT EXISTS idx_neg_term_project_value
    ON negotiation_term_entries(project_id, normalized_unit, normalized_value);
"#;

pub const BLIND_SPOT_VISUAL_LOCAL_ONLY_CLOUD: &str =
    "visual_clues: local_only_items_excluded_for_cloud_llm";
pub const BLIND_SPOT_VISUAL_RESTRICTED_CLOUD: &str =
    "visual_clues: restricted_items_excluded_for_cloud_llm";
pub const BLIND_SPOT_VISUAL_RESTRICTED_EXTERNAL: &str =
    "visual_clues: restricted_items_excluded_for_external_draft";
pub const BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL: &str =
    "negotiation_terms: internal_bottomline_excluded_for_external_draft";

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn delegation_mode_to_str(mode: DelegationMode) -> &'static str {
    match mode {
        DelegationMode::OnceEphemeral => "once_ephemeral",
        DelegationMode::SavedArchive => "saved_archive",
        DelegationMode::StandingWatch => "standing_watch",
    }
}

fn delegation_mode_from_str(s: &str) -> Result<DelegationMode> {
    match s {
        "once_ephemeral" => Ok(DelegationMode::OnceEphemeral),
        "saved_archive" => Ok(DelegationMode::SavedArchive),
        "standing_watch" => Ok(DelegationMode::StandingWatch),
        _ => Err(Error::InvalidTransition),
    }
}

fn sensitivity_to_str(level: SensitivityLevel) -> &'static str {
    match level {
        SensitivityLevel::Public => "public",
        SensitivityLevel::ProjectInternal => "project_internal",
        SensitivityLevel::Bottomline => "bottomline",
        SensitivityLevel::PersonalPrivate => "personal_private",
    }
}

fn sensitivity_from_str(s: &str) -> Result<SensitivityLevel> {
    match s {
        "public" => Ok(SensitivityLevel::Public),
        "project_internal" => Ok(SensitivityLevel::ProjectInternal),
        "bottomline" => Ok(SensitivityLevel::Bottomline),
        "personal_private" => Ok(SensitivityLevel::PersonalPrivate),
        _ => Err(Error::InvalidTransition),
    }
}

// ============================================================================
// Part 1: Design Reference Fuzzy Visual Clue Index
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VisualClueRecord {
    pub id: String,
    pub project_id: Option<String>,
    pub source_ref: String,
    pub origin_sha256: String,
    pub delegation_mode: DelegationMode,
    pub sensitivity: SensitivityLevel,
    pub allow_cloud_llm: bool,
    pub materials: Vec<String>,
    pub colors: Vec<String>,
    pub architectural_elements: Vec<String>,
    pub lighting: Vec<String>,
    pub ocr_text: String,
    pub caption_summary: String,
    pub tags: Vec<String>,
    pub captured_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VisualClueSearchQuery {
    pub query: String,
    pub project_id: Option<String>,
    pub allow_global_unassigned: bool,
    pub audience: AudienceMode,
    pub target_is_cloud_llm: bool,
    pub limit: usize,
}

impl Default for VisualClueSearchQuery {
    fn default() -> Self {
        Self {
            query: String::new(),
            project_id: None,
            allow_global_unassigned: false,
            audience: AudienceMode::OwnerInternal,
            target_is_cloud_llm: true,
            limit: 20,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VisualClueHit {
    pub record: VisualClueRecord,
    pub score: f64,
    pub matched_facets: Vec<String>,
    pub record_class: RecordClass,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VisualClueSearchResult {
    pub hits: Vec<VisualClueHit>,
    pub blind_spots: Vec<String>,
}

/// Pure deterministic Pre-Cloud policy gate before invoking any cloud vision model to extract
/// visual facets from an image.
///
/// Returns `Ok(())` ONLY when:
/// - `allow_cloud_llm == true`, AND
/// - `delegation_mode != DelegationMode::OnceEphemeral`, AND
/// - `!matches!(sensitivity, SensitivityLevel::Bottomline | SensitivityLevel::PersonalPrivate)`.
pub fn can_invoke_cloud_vision_extraction(
    allow_cloud_llm: bool,
    delegation_mode: DelegationMode,
    sensitivity: SensitivityLevel,
) -> std::result::Result<(), String> {
    if !allow_cloud_llm {
        return Err(
            "CLOUD_VISION_BLOCKED: allow_cloud_llm is false (local-only image)".to_string(),
        );
    }
    if delegation_mode == DelegationMode::OnceEphemeral {
        return Err(
            "CLOUD_VISION_BLOCKED: delegation_mode is once_ephemeral (ephemeral image cannot be sent to cloud vision)"
                .to_string(),
        );
    }
    if matches!(
        sensitivity,
        SensitivityLevel::Bottomline | SensitivityLevel::PersonalPrivate
    ) {
        return Err(format!(
            "CLOUD_VISION_BLOCKED: sensitivity {} is restricted from cloud vision extraction",
            sensitivity_to_str(sensitivity)
        ));
    }
    Ok(())
}

// ============================================================================
// Part 2: Commercial Negotiation Multi-Version & Claim vs ConfirmedFact Tracker
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NegotiationClaimStatus {
    CounterpartyProposal,
    InternalCounter,
    ConfirmedFact,
    Superseded,
    Withdrawn,
}

impl NegotiationClaimStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CounterpartyProposal => "counterparty_proposal",
            Self::InternalCounter => "internal_counter",
            Self::ConfirmedFact => "confirmed_fact",
            Self::Superseded => "superseded",
            Self::Withdrawn => "withdrawn",
        }
    }

    pub fn from_str(s: &str) -> Result<Self> {
        match s {
            "counterparty_proposal" => Ok(Self::CounterpartyProposal),
            "internal_counter" => Ok(Self::InternalCounter),
            "confirmed_fact" => Ok(Self::ConfirmedFact),
            "superseded" => Ok(Self::Superseded),
            "withdrawn" => Ok(Self::Withdrawn),
            _ => Err(Error::InvalidTransition),
        }
    }

    pub fn is_confirmed(self) -> bool {
        self == Self::ConfirmedFact
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::CounterpartyProposal | Self::InternalCounter | Self::ConfirmedFact
        )
    }

    pub fn record_class(self) -> RecordClass {
        match self {
            Self::ConfirmedFact => RecordClass::ConfirmedFact,
            Self::CounterpartyProposal
            | Self::InternalCounter
            | Self::Superseded
            | Self::Withdrawn => RecordClass::Claim,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NegotiationTermEntry {
    pub id: String,
    pub project_id: String,
    pub counterparty: String,
    pub topic: String,
    pub original_text: String,
    pub original_value_text: String,
    pub normalized_unit: Option<String>,
    pub normalized_value: Option<f64>,
    pub status: NegotiationClaimStatus,
    pub sensitivity: SensitivityLevel,
    pub proposed_by: String,
    pub proposed_at: i64,
    pub source_ref: String,
    pub supersedes_id: Option<String>,
}

impl NegotiationTermEntry {
    pub fn record_class(&self) -> RecordClass {
        self.status.record_class()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NegotiationTimeline {
    pub project_id: String,
    pub counterparty: String,
    pub topic: Option<String>,
    pub entries: Vec<NegotiationTermEntry>,
    pub latest_active: Option<NegotiationTermEntry>,
    pub latest_active_status: Option<NegotiationClaimStatus>,
    pub is_confirmed: bool,
    pub latest_record_class: Option<RecordClass>,
    pub blind_spots: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NegotiationTermHit {
    pub entry: NegotiationTermEntry,
    pub counterparty: String,
    pub original_value_text: String,
    pub status: NegotiationClaimStatus,
    pub is_confirmed: bool,
    pub record_class: RecordClass,
    pub source_ref: String,
    pub score: f64,
    pub match_reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NegotiationSearchResult {
    pub hits: Vec<NegotiationTermHit>,
    pub blind_spots: Vec<String>,
}

// ============================================================================
// Bilingual / CJK Tokenization, Bigrams, and Synonyms
// ============================================================================

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

fn push_unique(vec: &mut Vec<String>, val: String) {
    if !val.is_empty() && !vec.contains(&val) {
        vec.push(val);
    }
}

struct ParsedQueryTokens {
    /// Distinct Latin/alphanumeric words (lowercased) and multi-char CJK runs (or single CJK char).
    tokens: Vec<String>,
    /// Distinct overlapping 2-char CJK bigrams extracted from CJK runs of length >= 2.
    cjk_bigrams: Vec<String>,
}

fn parse_bilingual_query(raw: &str) -> ParsedQueryTokens {
    let mut tokens = Vec::new();
    let mut cjk_bigrams = Vec::new();
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        let ch = chars[i];
        if is_cjk(ch) {
            let start = i;
            while i < len && is_cjk(chars[i]) {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            push_unique(&mut tokens, run);
            if i - start >= 2 {
                for j in start..(i - 1) {
                    let bg: String = chars[j..=j + 1].iter().collect();
                    push_unique(&mut cjk_bigrams, bg);
                }
            }
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            let start = i;
            while i < len && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i]
                .iter()
                .map(|c| c.to_ascii_lowercase())
                .collect();
            push_unique(&mut tokens, word);
        } else {
            i += 1;
        }
    }

    ParsedQueryTokens {
        tokens,
        cjk_bigrams,
    }
}

/// Appends space-separated CJK bigrams to raw facet text so SQLite FTS5 (`unicode61`)
/// can natively match CJK sub-phrases and continuous Chinese queries.
fn augment_for_fts(raw: &str) -> String {
    let parsed = parse_bilingual_query(raw);
    let mut out = String::from(raw.trim());
    for bg in parsed.cjk_bigrams {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&bg);
    }
    out
}

/// Builds a strictly escaped FTS5 `OR` query string safe against FTS5 syntax injection.
fn build_safe_fts5_or_query(parsed: &ParsedQueryTokens) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for term in parsed.tokens.iter().chain(parsed.cjk_bigrams.iter()) {
        let cleaned: String = term
            .chars()
            .filter(|c| !matches!(c, '"' | '\0' | '\r' | '\n'))
            .collect();
        let trimmed = cleaned.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            parts.push(format!("\"{trimmed}\""));
        }
    }

    parts.join(" OR ")
}

/// Bilingual visual design concept pairs `(english_terms, chinese_terms)` for cross-lingual
/// visual clue recall without noisy same-language false positives.
const VISUAL_BILINGUAL_PAIRS: &[(&[&str], &[&str])] = &[
    (&["dark", "charcoal", "black"], &["深色", "暗色", "深灰", "炭黑", "黑色"]),
    (&["light", "bright", "white", "beige"], &["浅色", "亮色", "白色", "米色"]),
    (
        &["metal", "metallic", "aluminum", "aluminium", "steel", "brass", "bronze"],
        &["金属", "铝板", "不锈钢", "黄铜", "青铜"],
    ),
    (&["wood", "timber", "oak", "walnut"], &["原木", "木饰面", "木质", "实木"]),
    (&["stone", "marble", "granite", "terrazzo"], &["石材", "大理石", "水磨石"]),
    (&["glass", "glazing"], &["玻璃", "落地窗"]),
    (&["facade", "storefront", "shopfront"], &["门头", "店招", "外立面"]),
    (&["soffit", "eave", "eaves", "canopy", "overhang"], &["檐口", "挑檐", "雨棚"]),
    (&["sign", "signage", "logo", "lettering"], &["招牌", "标识", "发光字"]),
    (&["recessed", "hidden", "concealed", "tucked"], &["隐藏", "内嵌", "内藏", "暗藏", "藏在"]),
    (&["warm", "wash", "backlight", "backlit", "led", "lighting"], &["暖光", "灯光", "背光", "洗墙", "照明"]),
];

/// Bilingual commercial negotiation topic pairs `(english_terms, chinese_terms)`.
const COMMERCIAL_BILINGUAL_PAIRS: &[(&[&str], &[&str])] = &[
    (&["rent_free", "rent_free_period", "rentfree"], &["免租", "免租期", "免租时间"]),
    (&["rent_rate", "rent", "base_rent"], &["租金", "单价", "月租", "保底租金"]),
    (&["fitout", "fitout_allowance", "decoration"], &["装修", "装修补贴", "装修期"]),
    (&["deposit", "security_deposit"], &["押金", "保证金"]),
    (&["lease_term", "tenure"], &["租期", "合同期", "年限"]),
    (&["commission", "turnover_rent"], &["扣点", "抽成", "提成"]),
];

fn query_matches_term_list(parsed: &ParsedQueryTokens, terms: &[&str]) -> bool {
    terms.iter().any(|syn| {
        let syn_lower = syn.to_lowercase();
        parsed.tokens.iter().any(|t| {
            t == &syn_lower || (syn_lower.chars().count() >= 2 && t.contains(&syn_lower))
        }) || parsed.cjk_bigrams.iter().any(|bg| bg == &syn_lower)
    })
}

fn expand_bilingual_synonyms<'a>(
    parsed: &ParsedQueryTokens,
    pairs: &'a [(&'a [&'a str], &'a [&'a str])],
) -> Vec<&'a str> {
    let mut expanded: Vec<&'a str> = Vec::new();
    for &(en_terms, zh_terms) in pairs {
        let hit_en = query_matches_term_list(parsed, en_terms);
        let hit_zh = query_matches_term_list(parsed, zh_terms);
        if hit_en {
            for &zh in zh_terms {
                if !expanded.contains(&zh) {
                    expanded.push(zh);
                }
            }
        }
        if hit_zh {
            for &en in en_terms {
                if !expanded.contains(&en) {
                    expanded.push(en);
                }
            }
        }
    }
    expanded
}

fn score_text_against_query(
    haystack: &str,
    parsed: &ParsedQueryTokens,
    synonyms: &[&str],
) -> f64 {
    let trimmed = haystack.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    let lower = trimmed.to_lowercase();
    let mut score = 0.0;

    // 1. Exact token matches (Latin words or CJK runs)
    for tok in &parsed.tokens {
        if lower.contains(tok.as_str()) {
            let weight = if tok.chars().count() >= 3 { 3.5 } else { 3.0 };
            score += weight;
        }
    }

    // 2. CJK bigram overlap scoring (critical for continuous CJK phrases like "深色门头招牌藏在檐口下")
    for bg in &parsed.cjk_bigrams {
        if lower.contains(bg.as_str()) {
            score += 2.2;
        }
    }

    // 3. Bilingual synonym boost (only if the synonym wasn't already counted as an exact token/bigram)
    for &syn in synonyms {
        let syn_lower = syn.to_lowercase();
        let already_direct = parsed.tokens.iter().any(|t| t == &syn_lower)
            || parsed.cjk_bigrams.iter().any(|bg| bg == &syn_lower);
        if !already_direct && lower.contains(&syn_lower) {
            score += 1.5;
        }
    }

    score
}

// ============================================================================
// Commercial Duration Unit Normalization (`normalize_commercial_duration_days`)
// ============================================================================

fn parse_chinese_integer(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let mut total: i64 = 0;
    let mut current: i64 = 0;
    let mut seen_any = false;

    for ch in s.chars() {
        match ch {
            '零' | '〇' => {
                seen_any = true;
            }
            '一' | '壹' => {
                current = 1;
                seen_any = true;
            }
            '二' | '两' | '兩' | '贰' | '貳' => {
                current = 2;
                seen_any = true;
            }
            '三' | '叁' => {
                current = 3;
                seen_any = true;
            }
            '四' | '肆' => {
                current = 4;
                seen_any = true;
            }
            '五' | '伍' => {
                current = 5;
                seen_any = true;
            }
            '六' | '陆' | '陸' => {
                current = 6;
                seen_any = true;
            }
            '七' | '柒' => {
                current = 7;
                seen_any = true;
            }
            '八' | '捌' => {
                current = 8;
                seen_any = true;
            }
            '九' | '玖' => {
                current = 9;
                seen_any = true;
            }
            '十' | '拾' => {
                seen_any = true;
                let mult = if current == 0 { 1 } else { current };
                total += mult * 10;
                current = 0;
            }
            '百' | '佰' => {
                seen_any = true;
                let mult = if current == 0 { 1 } else { current };
                total += mult * 100;
                current = 0;
            }
            '千' | '仟' => {
                seen_any = true;
                let mult = if current == 0 { 1 } else { current };
                total += mult * 1000;
                current = 0;
            }
            _ => return None,
        }
    }

    if !seen_any {
        return None;
    }
    let val = total + current;
    if val > 0 {
        Some(val as f64)
    } else {
        None
    }
}

fn is_chinese_numeral_char(ch: char) -> bool {
    matches!(
        ch,
        '零' | '〇'
            | '一'
            | '壹'
            | '二'
            | '两'
            | '兩'
            | '贰'
            | '貳'
            | '三'
            | '叁'
            | '四'
            | '肆'
            | '五'
            | '伍'
            | '六'
            | '陆'
            | '陸'
            | '七'
            | '柒'
            | '八'
            | '捌'
            | '九'
            | '玖'
            | '十'
            | '拾'
            | '百'
            | '佰'
            | '千'
            | '仟'
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum DurationUnitRank {
    Day = 1,
    Week = 2,
    Month = 3,
    Year = 4,
}

struct ParsedDurationUnit {
    half_add: f64,
    multiplier_days: f64,
    rank: DurationUnitRank,
    consumed_bytes: usize,
}

fn match_duration_unit_after(rest: &str) -> Option<ParsedDurationUnit> {
    let ws_bytes = rest.len() - rest.trim_start().len();
    let trimmed = &rest[ws_bytes..];
    if trimmed.is_empty() {
        return None;
    }

    // Chinese half-unit suffixes like "个半月" / "個半月" / "年半"
    for suffix in ["个半月", "個半月"] {
        if trimmed.starts_with(suffix) {
            return Some(ParsedDurationUnit {
                half_add: 0.5,
                multiplier_days: 30.0,
                rank: DurationUnitRank::Month,
                consumed_bytes: ws_bytes + suffix.len(),
            });
        }
    }
    if trimmed.starts_with("年半") {
        return Some(ParsedDurationUnit {
            half_add: 0.5,
            multiplier_days: 365.0,
            rank: DurationUnitRank::Year,
            consumed_bytes: ws_bytes + "年半".len(),
        });
    }

    // Chinese exact units
    for suffix in ["个月", "個月"] {
        if trimmed.starts_with(suffix) {
            return Some(ParsedDurationUnit {
                half_add: 0.0,
                multiplier_days: 30.0,
                rank: DurationUnitRank::Month,
                consumed_bytes: ws_bytes + suffix.len(),
            });
        }
    }
    for suffix in ["天", "日"] {
        if trimmed.starts_with(suffix) {
            return Some(ParsedDurationUnit {
                half_add: 0.0,
                multiplier_days: 1.0,
                rank: DurationUnitRank::Day,
                consumed_bytes: ws_bytes + suffix.len(),
            });
        }
    }
    for suffix in ["周", "星期", "礼拜"] {
        if trimmed.starts_with(suffix) {
            return Some(ParsedDurationUnit {
                half_add: 0.0,
                multiplier_days: 7.0,
                rank: DurationUnitRank::Week,
                consumed_bytes: ws_bytes + suffix.len(),
            });
        }
    }
    if trimmed.starts_with("年") {
        return Some(ParsedDurationUnit {
            half_add: 0.0,
            multiplier_days: 365.0,
            rank: DurationUnitRank::Year,
            consumed_bytes: ws_bytes + "年".len(),
        });
    }

    // English units (checked at word boundary so we don't accidentally match partial words)
    let lower = trimmed.to_ascii_lowercase();
    let english_units: &[(&str, f64, DurationUnitRank)] = &[
        ("months", 30.0, DurationUnitRank::Month),
        ("month", 30.0, DurationUnitRank::Month),
        ("mos", 30.0, DurationUnitRank::Month),
        ("days", 1.0, DurationUnitRank::Day),
        ("day", 1.0, DurationUnitRank::Day),
        ("weeks", 7.0, DurationUnitRank::Week),
        ("week", 7.0, DurationUnitRank::Week),
        ("years", 365.0, DurationUnitRank::Year),
        ("year", 365.0, DurationUnitRank::Year),
        ("yrs", 365.0, DurationUnitRank::Year),
        ("yr", 365.0, DurationUnitRank::Year),
    ];
    for &(unit, mult, rank) in english_units {
        if let Some(after) = lower.strip_prefix(unit) {
            let boundary_ok = after
                .chars()
                .next()
                .map(|c| !c.is_ascii_alphabetic())
                .unwrap_or(true);
            if boundary_ok {
                return Some(ParsedDurationUnit {
                    half_add: 0.0,
                    multiplier_days: mult,
                    rank,
                    consumed_bytes: ws_bytes + unit.len(),
                });
            }
        }
    }

    None
}

fn is_chinese_date_digit(ch: char) -> bool {
    matches!(
        ch,
        '零' | '〇' | '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十'
    )
}

fn match_calendar_date_at(text: &str, start: usize) -> Option<usize> {
    let slice = &text[start..];

    // 1. Arabic 4-digit calendar year with optional month and day:
    //    `2026年`, `2026年12月`, `2026年12月31日`, `2026年12月31号`
    let bytes = slice.as_bytes();
    if bytes.len() >= 4
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && !bytes.get(4).map(|b| b.is_ascii_digit()).unwrap_or(false)
    {
        let mut pos = 4;
        while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
            pos += slice[pos..].chars().next().unwrap().len_utf8();
        }
        if slice[pos..].starts_with('年') {
            pos += '年'.len_utf8();
            let after_year = pos;
            while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
                pos += slice[pos..].chars().next().unwrap().len_utf8();
            }
            // Optional `MM月`
            let m_start = pos;
            while pos < slice.len() && slice.as_bytes()[pos].is_ascii_digit() && pos - m_start < 2 {
                pos += 1;
            }
            let mut end_pos = after_year;
            if pos > m_start {
                while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
                    pos += slice[pos..].chars().next().unwrap().len_utf8();
                }
                if slice[pos..].starts_with('月') {
                    pos += '月'.len_utf8();
                    end_pos = pos;
                    while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
                        pos += slice[pos..].chars().next().unwrap().len_utf8();
                    }
                    // Optional `DD日` / `DD号` / `DD號`
                    let d_start = pos;
                    while pos < slice.len()
                        && slice.as_bytes()[pos].is_ascii_digit()
                        && pos - d_start < 2
                    {
                        pos += 1;
                    }
                    if pos > d_start {
                        while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
                            pos += slice[pos..].chars().next().unwrap().len_utf8();
                        }
                        for day_ch in ['日', '号', '號'] {
                            if slice[pos..].starts_with(day_ch) {
                                pos += day_ch.len_utf8();
                                end_pos = pos;
                                break;
                            }
                        }
                    }
                }
            }
            return Some(start + end_pos);
        }
    }

    // 2. Arabic `MM月DD日` / `MM月DD号` (never preceded by `个`/`個`)
    if bytes.first().map(|b| b.is_ascii_digit()).unwrap_or(false) {
        let mut pos = 0;
        while pos < slice.len() && slice.as_bytes()[pos].is_ascii_digit() && pos < 2 {
            pos += 1;
        }
        if pos > 0 && !slice.as_bytes().get(pos).map(|b| b.is_ascii_digit()).unwrap_or(false) {
            while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
                pos += slice[pos..].chars().next().unwrap().len_utf8();
            }
            if slice[pos..].starts_with('月') {
                pos += '月'.len_utf8();
                while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
                    pos += slice[pos..].chars().next().unwrap().len_utf8();
                }
                let d_start = pos;
                while pos < slice.len()
                    && slice.as_bytes()[pos].is_ascii_digit()
                    && pos - d_start < 2
                {
                    pos += 1;
                }
                if pos > d_start {
                    while pos < slice.len() && slice[pos..].starts_with(char::is_whitespace) {
                        pos += slice[pos..].chars().next().unwrap().len_utf8();
                    }
                    for day_ch in ['日', '号', '號'] {
                        if slice[pos..].starts_with(day_ch) {
                            return Some(start + pos + day_ch.len_utf8());
                        }
                    }
                }
            }
        }
    }

    // 3. Chinese 4-char calendar year (e.g. `二〇二六年十二月三十一日`, `二零二六年`)
    let chars: Vec<(usize, char)> = slice.char_indices().collect();
    if chars.len() >= 5
        && matches!(chars[0].1, '一' | '二')
        && (1..4).all(|k| is_chinese_date_digit(chars[k].1) && chars[k].1 != '十')
        && chars[4].1 == '年'
    {
        let mut cidx = 5;
        let mut end_pos = if cidx < chars.len() {
            chars[cidx].0
        } else {
            slice.len()
        };
        let m_start = cidx;
        while cidx < chars.len() && is_chinese_date_digit(chars[cidx].1) && cidx - m_start < 3 {
            cidx += 1;
        }
        if cidx > m_start && cidx < chars.len() && chars[cidx].1 == '月' {
            cidx += 1;
            end_pos = if cidx < chars.len() {
                chars[cidx].0
            } else {
                slice.len()
            };
            let d_start = cidx;
            while cidx < chars.len() && is_chinese_date_digit(chars[cidx].1) && cidx - d_start < 3 {
                cidx += 1;
            }
            if cidx > d_start
                && cidx < chars.len()
                && matches!(chars[cidx].1, '日' | '号' | '號')
            {
                cidx += 1;
                end_pos = if cidx < chars.len() {
                    chars[cidx].0
                } else {
                    slice.len()
                };
            }
        }
        return Some(start + end_pos);
    }

    // 4. Chinese `MM月DD日` / `MM月DD号` (e.g. `十二月三十一日`; never preceded by `个`/`個`)
    if !chars.is_empty() && is_chinese_date_digit(chars[0].1) {
        let mut cidx = 0;
        while cidx < chars.len() && is_chinese_date_digit(chars[cidx].1) && cidx < 3 {
            cidx += 1;
        }
        if cidx > 0 && cidx < chars.len() && chars[cidx].1 == '月' {
            cidx += 1;
            let d_start = cidx;
            while cidx < chars.len() && is_chinese_date_digit(chars[cidx].1) && cidx - d_start < 3 {
                cidx += 1;
            }
            if cidx > d_start
                && cidx < chars.len()
                && matches!(chars[cidx].1, '日' | '号' | '號')
            {
                cidx += 1;
                let end_pos = if cidx < chars.len() {
                    chars[cidx].0
                } else {
                    slice.len()
                };
                return Some(start + end_pos);
            }
        }
    }

    None
}

/// Strips calendar dates (`YYYY年MM月DD日`, `YYYY年MM月`, `YYYY年`, `MM月DD日`, etc.)
/// before duration parsing so dates are NEVER misread as commercial durations.
fn strip_calendar_dates(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    while idx < text.len() {
        if let Some(end) = match_calendar_date_at(text, idx) {
            out.push(' ');
            idx = end;
            continue;
        }
        let ch = text[idx..].chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

/// Parses a single commercial duration component starting right at byte index `start` in `text`.
/// Returns `(days, rank, next_byte_index)`.
fn parse_duration_component_at(text: &str, start: usize) -> Option<(f64, DurationUnitRank, usize)> {
    let slice = &text[start..];
    let first_ch = slice.chars().next()?;

    // 1. Arabic integer/decimal number + unit
    if first_ch.is_ascii_digit() {
        let chars: Vec<(usize, char)> = slice.char_indices().collect();
        let mut end_idx = 0;
        let mut seen_dot = false;
        while end_idx < chars.len() {
            let c = chars[end_idx].1;
            if c.is_ascii_digit() {
                end_idx += 1;
            } else if c == '.'
                && !seen_dot
                && end_idx + 1 < chars.len()
                && chars[end_idx + 1].1.is_ascii_digit()
            {
                seen_dot = true;
                end_idx += 1;
            } else {
                break;
            }
        }
        let num_end = if end_idx < chars.len() {
            chars[end_idx].0
        } else {
            slice.len()
        };
        let num = slice[..num_end].parse::<f64>().ok()?;
        if num <= 0.0 {
            return None;
        }
        let unit = match_duration_unit_after(&slice[num_end..])?;
        // Guard against 4-digit calendar years (e.g. `2026 years`, `2026年`)
        if unit.rank == DurationUnitRank::Year && num >= 1000.0 {
            return None;
        }
        return Some((
            (num + unit.half_add) * unit.multiplier_days,
            unit.rank,
            start + num_end + unit.consumed_bytes,
        ));
    }

    // 2. Chinese numeral sequence + unit
    if is_chinese_numeral_char(first_ch) {
        let chars: Vec<(usize, char)> = slice.char_indices().collect();
        let mut end_idx = 0;
        while end_idx < chars.len() && is_chinese_numeral_char(chars[end_idx].1) {
            end_idx += 1;
        }
        let num_end = if end_idx < chars.len() {
            chars[end_idx].0
        } else {
            slice.len()
        };
        let num = parse_chinese_integer(&slice[..num_end])?;
        let unit = match_duration_unit_after(&slice[num_end..])?;
        if unit.rank == DurationUnitRank::Year && num >= 1000.0 {
            return None;
        }
        return Some((
            (num + unit.half_add) * unit.multiplier_days,
            unit.rank,
            start + num_end + unit.consumed_bytes,
        ));
    }

    // 3. Standalone half-unit idioms ("半个月", "半月", "半年", "half a month", "half a year")
    let lower = slice.to_ascii_lowercase();
    let half_idioms: &[(&str, f64, DurationUnitRank)] = &[
        ("半个月", 15.0, DurationUnitRank::Month),
        ("半個月", 15.0, DurationUnitRank::Month),
        ("半月", 15.0, DurationUnitRank::Month),
        ("半年", 180.0, DurationUnitRank::Year),
        ("half a month", 15.0, DurationUnitRank::Month),
        ("half month", 15.0, DurationUnitRank::Month),
        ("half a year", 180.0, DurationUnitRank::Year),
        ("half year", 180.0, DurationUnitRank::Year),
    ];
    for &(idiom, days, rank) in half_idioms {
        if slice.starts_with(idiom) || lower.starts_with(idiom) {
            let after = &lower[idiom.len()..];
            let ascii_idiom = idiom.is_ascii();
            let boundary_ok = !ascii_idiom
                || after
                    .chars()
                    .next()
                    .map(|c| !c.is_ascii_alphabetic())
                    .unwrap_or(true);
            if boundary_ok {
                return Some((days, rank, start + idiom.len()));
            }
        }
    }

    None
}

/// Skips optional connectors between compound duration components (e.g. `"1年6个月"`,
/// `"2个月零15天"`, `"1 year and 3 months"`).
fn skip_compound_connector(text: &str, mut pos: usize) -> usize {
    loop {
        let rest = &text[pos..];
        let trimmed = rest.trim_start();
        pos += rest.len() - trimmed.len();
        let rest = &text[pos..];

        if let Some(ch) = rest.chars().next() {
            if matches!(ch, '零' | '又' | '加' | '+' | ',' | '，') {
                pos += ch.len_utf8();
                continue;
            }
        }
        let lower = rest.to_ascii_lowercase();
        let mut matched_word = false;
        for word in ["and", "plus"] {
            if let Some(after) = lower.strip_prefix(word) {
                let boundary_ok = after
                    .chars()
                    .next()
                    .map(|c| !c.is_ascii_alphabetic())
                    .unwrap_or(true);
                if boundary_ok {
                    pos += word.len();
                    matched_word = true;
                    break;
                }
            }
        }
        if !matched_word {
            break;
        }
    }
    pos
}

/// Parses Chinese & Arabic commercial duration expressions (including compound durations)
/// into normalized days while NEVER modifying the caller's original text and NEVER
/// misinterpreting calendar dates (`2026年12月31日`) as durations.
///
/// Examples:
/// - `"3个月"` / `"三个月"` / `"3 months"` -> `Some(90.0)`
/// - `"90天"` / `"九十天"` / `"90 days"` -> `Some(90.0)`
/// - `"半个月"` -> `Some(15.0)`
/// - `"半年"` / `"6个月"` / `"六个月"` -> `Some(180.0)`
/// - `"1年"` / `"一年"` -> `Some(365.0)`
/// - `"1年6个月"` -> `Some(545.0)`
/// - `"2个月15天"` -> `Some(75.0)`
/// - `"1 year 3 months"` -> `Some(455.0)`
/// - `"2026年12月31日"` -> `None`
pub fn normalize_commercial_duration_days(input: &str) -> Option<f64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let cleaned = strip_calendar_dates(trimmed);
    let mut idx = 0;

    while idx < cleaned.len() {
        if let Some((mut total_days, mut prev_rank, mut pos)) =
            parse_duration_component_at(&cleaned, idx)
        {
            // Sum immediately following compound components of strictly smaller unit rank
            // (e.g. `1年6个月` -> 545.0, `2个月15天` -> 75.0, `1 year 3 months` -> 455.0).
            loop {
                let next_pos = skip_compound_connector(&cleaned, pos);
                if next_pos >= cleaned.len() {
                    break;
                }
                if let Some((part_days, part_rank, after_part)) =
                    parse_duration_component_at(&cleaned, next_pos)
                {
                    if part_rank < prev_rank {
                        total_days += part_days;
                        prev_rank = part_rank;
                        pos = after_part;
                        continue;
                    }
                }
                break;
            }
            return Some(total_days);
        }

        let ch = cleaned[idx..].chars().next().unwrap();
        idx += ch.len_utf8();
    }

    None
}

// ============================================================================
// LocalApp Extension Methods
// ============================================================================

impl LocalApp {
    /// Lazily initializes the isolated visual clue & negotiation version tracker tables.
    /// Completely isolated from `kb_fts`.
    pub fn ensure_visual_and_version_schema(&self) -> Result<()> {
        self.store.db.execute_batch(VISUAL_AND_VERSION_SCHEMA)?;
        Ok(())
    }

    /// Inserts or updates a durable visual clue record and updates `visual_clue_fts`.
    ///
    /// Refuses `DelegationMode::OnceEphemeral` so ephemeral images are NEVER persisted.
    /// NEVER writes to `kb_fts`.
    pub fn upsert_visual_clue(&self, record: &VisualClueRecord) -> Result<()> {
        if record.delegation_mode == DelegationMode::OnceEphemeral {
            return Err(Error::InvalidTransition);
        }
        if record.id.trim().is_empty()
            || record.source_ref.trim().is_empty()
            || record.origin_sha256.trim().is_empty()
        {
            return Err(Error::InvalidTransition);
        }

        self.ensure_visual_and_version_schema()?;

        let normalized_project_id = record
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let materials_json = serde_json::to_string(&record.materials)?;
        let colors_json = serde_json::to_string(&record.colors)?;
        let arch_json = serde_json::to_string(&record.architectural_elements)?;
        let lighting_json = serde_json::to_string(&record.lighting)?;
        let tags_json = serde_json::to_string(&record.tags)?;
        let updated_at = now_millis().max(record.captured_at);

        let materials_fts = augment_for_fts(&record.materials.join(" "));
        let colors_fts = augment_for_fts(&record.colors.join(" "));
        let arch_fts = augment_for_fts(&record.architectural_elements.join(" "));
        let lighting_fts = augment_for_fts(&record.lighting.join(" "));
        let ocr_fts = augment_for_fts(&record.ocr_text);
        let caption_fts = augment_for_fts(&record.caption_summary);
        let tags_fts = augment_for_fts(&record.tags.join(" "));

        let tx = rusqlite::Transaction::new_unchecked(
            &self.store.db,
            TransactionBehavior::Immediate,
        )?;

        tx.execute(
            "INSERT INTO visual_clue_records (
                id, project_id, source_ref, origin_sha256, delegation_mode, sensitivity,
                allow_cloud_llm, materials_json, colors_json, architectural_elements_json,
                lighting_json, ocr_text, caption_summary, tags_json, captured_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14, ?15, ?16
             )
             ON CONFLICT(id) DO UPDATE SET
                project_id = excluded.project_id,
                source_ref = excluded.source_ref,
                origin_sha256 = excluded.origin_sha256,
                delegation_mode = excluded.delegation_mode,
                sensitivity = excluded.sensitivity,
                allow_cloud_llm = excluded.allow_cloud_llm,
                materials_json = excluded.materials_json,
                colors_json = excluded.colors_json,
                architectural_elements_json = excluded.architectural_elements_json,
                lighting_json = excluded.lighting_json,
                ocr_text = excluded.ocr_text,
                caption_summary = excluded.caption_summary,
                tags_json = excluded.tags_json,
                captured_at = excluded.captured_at,
                updated_at = excluded.updated_at",
            params![
                record.id.trim(),
                normalized_project_id,
                record.source_ref.trim(),
                record.origin_sha256.trim(),
                delegation_mode_to_str(record.delegation_mode),
                sensitivity_to_str(record.sensitivity),
                if record.allow_cloud_llm { 1i64 } else { 0i64 },
                materials_json,
                colors_json,
                arch_json,
                lighting_json,
                record.ocr_text,
                record.caption_summary,
                tags_json,
                record.captured_at,
                updated_at,
            ],
        )?;

        tx.execute(
            "DELETE FROM visual_clue_fts WHERE clue_id = ?1",
            [record.id.trim()],
        )?;
        tx.execute(
            "INSERT INTO visual_clue_fts (
                clue_id, materials, colors, architectural_elements,
                lighting, ocr_text, caption_summary, tags
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                record.id.trim(),
                materials_fts,
                colors_fts,
                arch_fts,
                lighting_fts,
                ocr_fts,
                caption_fts,
                tags_fts,
            ],
        )?;

        tx.commit()?;
        Ok(())
    }

    /// Reads a single visual clue record by ID.
    pub fn get_visual_clue(&self, id: &str) -> Result<Option<VisualClueRecord>> {
        self.ensure_visual_and_version_schema()?;
        let row = self
            .store
            .db
            .query_row(
                "SELECT id, project_id, source_ref, origin_sha256, delegation_mode, sensitivity,
                        allow_cloud_llm, materials_json, colors_json, architectural_elements_json,
                        lighting_json, ocr_text, caption_summary, tags_json, captured_at
                 FROM visual_clue_records
                 WHERE id = ?1",
                [id],
                row_to_visual_clue_raw,
            )
            .optional()?;
        match row {
            Some(raw) => Ok(Some(raw.into_record()?)),
            None => Ok(None),
        }
    }

    /// Fuzzy bilingual/CJK multi-clue search over `visual_clue_records` + `visual_clue_fts`
    /// with strict Pre-LLM authorization (`project_id`, `allow_global_unassigned`, `AudienceMode`,
    /// `target_is_cloud_llm`) and honest `blind_spots`.
    pub fn search_visual_clues(
        &self,
        query: &VisualClueSearchQuery,
    ) -> Result<VisualClueSearchResult> {
        self.ensure_visual_and_version_schema()?;

        let trimmed_query = query.query.trim();
        let limit = query.limit.clamp(1, 200);
        let parsed = parse_bilingual_query(trimmed_query);
        let synonyms = expand_bilingual_synonyms(&parsed, VISUAL_BILINGUAL_PAIRS);

        // 1. FTS5 boolean membership recall (strictly NO `bm25()` corpus IDF so
        //    other projects' rows can NEVER influence this project's ranking scores).
        let mut fts_matched_ids: HashSet<String> = HashSet::new();
        let fts_query = build_safe_fts5_or_query(&parsed);
        if !fts_query.is_empty() {
            let mut fts_stmt = self.store.db.prepare(
                "SELECT clue_id
                 FROM visual_clue_fts
                 WHERE visual_clue_fts MATCH ?1",
            )?;
            if let Ok(rows) = fts_stmt.query_map([&fts_query], |r| r.get::<_, String>(0)) {
                for clue_id in rows.flatten() {
                    fts_matched_ids.insert(clue_id);
                }
            };
        }

        // 2. Load records within project scope ONLY (strict cross-project isolation).
        let scope_project = query
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut scoped_records: Vec<VisualClueRecord> = Vec::new();
        match (scope_project, query.allow_global_unassigned) {
            (Some(pid), true) => {
                let mut stmt = self.store.db.prepare(
                    "SELECT id, project_id, source_ref, origin_sha256, delegation_mode, sensitivity,
                            allow_cloud_llm, materials_json, colors_json, architectural_elements_json,
                            lighting_json, ocr_text, caption_summary, tags_json, captured_at
                     FROM visual_clue_records
                     WHERE project_id = ?1 OR project_id IS NULL
                     ORDER BY captured_at DESC, id ASC",
                )?;
                let rows = stmt.query_map([pid], row_to_visual_clue_raw)?;
                for row in rows {
                    scoped_records.push(row?.into_record()?);
                }
            }
            (Some(pid), false) => {
                let mut stmt = self.store.db.prepare(
                    "SELECT id, project_id, source_ref, origin_sha256, delegation_mode, sensitivity,
                            allow_cloud_llm, materials_json, colors_json, architectural_elements_json,
                            lighting_json, ocr_text, caption_summary, tags_json, captured_at
                     FROM visual_clue_records
                     WHERE project_id = ?1
                     ORDER BY captured_at DESC, id ASC",
                )?;
                let rows = stmt.query_map([pid], row_to_visual_clue_raw)?;
                for row in rows {
                    scoped_records.push(row?.into_record()?);
                }
            }
            (None, true) => {
                let mut stmt = self.store.db.prepare(
                    "SELECT id, project_id, source_ref, origin_sha256, delegation_mode, sensitivity,
                            allow_cloud_llm, materials_json, colors_json, architectural_elements_json,
                            lighting_json, ocr_text, caption_summary, tags_json, captured_at
                     FROM visual_clue_records
                     WHERE project_id IS NULL
                     ORDER BY captured_at DESC, id ASC",
                )?;
                let rows = stmt.query_map([], row_to_visual_clue_raw)?;
                for row in rows {
                    scoped_records.push(row?.into_record()?);
                }
            }
            (None, false) => {
                // Fail-closed: no project selected and global unassigned disallowed.
            }
        }

        // 3. Apply Pre-LLM authorization filters & record honest blind_spots BEFORE scoring.
        //    When `target_is_cloud_llm == true`, enforce the EXACT same gate as
        //    `can_invoke_cloud_vision_extraction` (blocking local-only, OnceEphemeral,
        //    Bottomline, and PersonalPrivate even under `AudienceMode::OwnerInternal`).
        let mut blind_spots: Vec<String> = Vec::new();
        let mut excluded_local_only_cloud = false;
        let mut excluded_restricted_cloud = false;
        let mut excluded_restricted_external = false;
        let mut authorized: Vec<VisualClueRecord> = Vec::new();

        for rec in scoped_records {
            if rec.delegation_mode == DelegationMode::OnceEphemeral {
                continue;
            }
            let blocked_external = is_blocked_for_audience(query.audience, rec.sensitivity);
            let is_restricted_sensitivity = matches!(
                rec.sensitivity,
                SensitivityLevel::Bottomline | SensitivityLevel::PersonalPrivate
            );
            let blocked_cloud_local_only = query.target_is_cloud_llm && !rec.allow_cloud_llm;
            let blocked_cloud_restricted = query.target_is_cloud_llm && is_restricted_sensitivity;
            let blocked_cloud_gate = query.target_is_cloud_llm
                && can_invoke_cloud_vision_extraction(
                    rec.allow_cloud_llm,
                    rec.delegation_mode,
                    rec.sensitivity,
                )
                .is_err();

            if blocked_external {
                excluded_restricted_external = true;
            }
            if blocked_cloud_local_only {
                excluded_local_only_cloud = true;
            }
            if blocked_cloud_restricted {
                excluded_restricted_cloud = true;
            }
            if blocked_external || blocked_cloud_gate {
                continue;
            }
            authorized.push(rec);
        }

        if excluded_local_only_cloud {
            blind_spots.push(BLIND_SPOT_VISUAL_LOCAL_ONLY_CLOUD.to_string());
        }
        if excluded_restricted_cloud {
            blind_spots.push(BLIND_SPOT_VISUAL_RESTRICTED_CLOUD.to_string());
        }
        if excluded_restricted_external {
            blind_spots.push(BLIND_SPOT_VISUAL_RESTRICTED_EXTERNAL.to_string());
        }

        if trimmed_query.is_empty() {
            return Ok(VisualClueSearchResult {
                hits: Vec::new(),
                blind_spots,
            });
        }

        // 4. Deterministic per-record facet scoring (ZERO cross-project corpus IDF dependency).
        let mut hits: Vec<VisualClueHit> = Vec::new();
        for rec in authorized {
            let mut matched_facets: Vec<String> = Vec::new();
            let mut total_score = 0.0;

            let facets: [(&str, String); 7] = [
                ("materials", rec.materials.join(" ")),
                ("colors", rec.colors.join(" ")),
                (
                    "architectural_elements",
                    rec.architectural_elements.join(" "),
                ),
                ("lighting", rec.lighting.join(" ")),
                ("ocr_text", rec.ocr_text.clone()),
                ("caption_summary", rec.caption_summary.clone()),
                ("tags", rec.tags.join(" ")),
            ];

            for (facet_name, text) in &facets {
                let s = score_text_against_query(text, &parsed, &synonyms);
                if s > 0.0 {
                    matched_facets.push((*facet_name).to_string());
                    total_score += s;
                }
            }

            if matched_facets.is_empty() {
                continue;
            }

            // Reward multi-facet visual clue coverage (e.g. colors + materials + architectural_elements).
            total_score += (matched_facets.len() as f64) * 1.25;

            // Fixed constant bonus when the record's own FTS row matched (independent of other rows).
            if fts_matched_ids.contains(&rec.id) {
                total_score += 1.0;
            }

            hits.push(VisualClueHit {
                record: rec,
                score: total_score,
                matched_facets,
                record_class: RecordClass::RawMaterial,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.record.captured_at.cmp(&a.record.captured_at))
                .then_with(|| a.record.id.cmp(&b.record.id))
        });
        hits.truncate(limit);

        Ok(VisualClueSearchResult { hits, blind_spots })
    }

    /// Records a new immutable commercial negotiation version entry.
    ///
    /// - Refuses duplicate `id` (`Error::IdentityConflict`) so historical wording is NEVER overwritten.
    /// - If `supersedes_id` is `Some(prev_id)`, verifies `prev_id` belongs to the exact same
    ///   `(project_id, counterparty, topic)`, atomically marks `prev_id` as `Superseded`
    ///   (without modifying `prev_id`'s original text, unit, or source_ref), and inserts the new entry.
    /// - Auto-populates `normalized_unit = Some("days")` and `normalized_value` when both are `None`
    ///   and a commercial duration expression is detected, always preserving `original_value_text` verbatim.
    pub fn record_negotiation_term(
        &self,
        entry: &NegotiationTermEntry,
    ) -> Result<NegotiationTermEntry> {
        let id = entry.id.trim();
        let project_id = entry.project_id.trim();
        let counterparty = entry.counterparty.trim();
        let topic = entry.topic.trim();
        let original_text = entry.original_text.trim();
        let original_value_text = entry.original_value_text.trim();
        let proposed_by = entry.proposed_by.trim();
        let source_ref = entry.source_ref.trim();

        if id.is_empty()
            || project_id.is_empty()
            || counterparty.is_empty()
            || topic.is_empty()
            || original_text.is_empty()
            || original_value_text.is_empty()
            || proposed_by.is_empty()
            || source_ref.is_empty()
        {
            return Err(Error::InvalidTransition);
        }

        let supersedes_id = entry
            .supersedes_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if supersedes_id.as_deref() == Some(id) {
            return Err(Error::InvalidTransition);
        }

        self.ensure_visual_and_version_schema()?;

        // Auto-normalize commercial duration in days STRICTLY from `original_value_text`
        // when caller left normalized fields unset (NEVER fall back to unrestricted
        // `original_text` prose so calendar dates or unrelated clauses cannot corrupt values).
        let (normalized_unit, normalized_value) =
            if entry.normalized_unit.is_none() && entry.normalized_value.is_none() {
                if let Some(days) = normalize_commercial_duration_days(original_value_text) {
                    (Some("days".to_string()), Some(days))
                } else {
                    (None, None)
                }
            } else {
                (entry.normalized_unit.clone(), entry.normalized_value)
            };

        let tx = rusqlite::Transaction::new_unchecked(
            &self.store.db,
            TransactionBehavior::Immediate,
        )?;

        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM negotiation_term_entries WHERE id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if exists {
            return Err(Error::IdentityConflict);
        }

        if let Some(prev_id) = supersedes_id.as_deref() {
            let prev_row: Option<(String, String, String, String)> = tx
                .query_row(
                    "SELECT project_id, counterparty, topic, status
                     FROM negotiation_term_entries
                     WHERE id = ?1",
                    [prev_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;

            let Some((prev_proj, prev_cp, prev_topic, prev_status_str)) = prev_row else {
                return Err(Error::InvalidTransition);
            };
            let prev_status = NegotiationClaimStatus::from_str(&prev_status_str)?;
            if prev_proj != project_id
                || prev_cp != counterparty
                || prev_topic != topic
                || matches!(
                    prev_status,
                    NegotiationClaimStatus::Superseded | NegotiationClaimStatus::Withdrawn
                )
            {
                return Err(Error::InvalidTransition);
            }

            // Atomically mark ONLY the status as `superseded`; NEVER touch original wording or source.
            tx.execute(
                "UPDATE negotiation_term_entries SET status = ?1 WHERE id = ?2",
                params![NegotiationClaimStatus::Superseded.as_str(), prev_id],
            )?;
        }

        tx.execute(
            "INSERT INTO negotiation_term_entries (
                id, project_id, counterparty, topic, original_text, original_value_text,
                normalized_unit, normalized_value, status, sensitivity, proposed_by,
                proposed_at, source_ref, supersedes_id
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14
             )",
            params![
                id,
                project_id,
                counterparty,
                topic,
                entry.original_text,
                entry.original_value_text,
                normalized_unit,
                normalized_value,
                entry.status.as_str(),
                sensitivity_to_str(entry.sensitivity),
                proposed_by,
                entry.proposed_at,
                source_ref,
                supersedes_id,
            ],
        )?;

        tx.commit()?;

        Ok(NegotiationTermEntry {
            id: id.to_string(),
            project_id: project_id.to_string(),
            counterparty: counterparty.to_string(),
            topic: topic.to_string(),
            original_text: entry.original_text.clone(),
            original_value_text: entry.original_value_text.clone(),
            normalized_unit,
            normalized_value,
            status: entry.status,
            sensitivity: entry.sensitivity,
            proposed_by: proposed_by.to_string(),
            proposed_at: entry.proposed_at,
            source_ref: source_ref.to_string(),
            supersedes_id,
        })
    }

    /// Queries the full chronological negotiation timeline for `(project_id, counterparty, topic_opt)`.
    ///
    /// - Physically strips `Bottomline` & `PersonalPrivate` entries when
    ///   `audience == AudienceMode::ExternalDraft`, recording
    ///   `"negotiation_terms: internal_bottomline_excluded_for_external_draft"` in `blind_spots`.
    /// - Explicitly tags whether the latest active state is `ConfirmedFact` or still unconfirmed
    ///   (`CounterpartyProposal` / `InternalCounter`).
    pub fn query_negotiation_timeline(
        &self,
        project_id: &str,
        counterparty: &str,
        topic_opt: Option<&str>,
        audience: AudienceMode,
    ) -> Result<NegotiationTimeline> {
        self.ensure_visual_and_version_schema()?;

        let pid = project_id.trim();
        let cp = counterparty.trim();
        let topic_clean = topic_opt.map(str::trim).filter(|s| !s.is_empty());

        let mut raw_entries: Vec<NegotiationTermEntry> = Vec::new();
        if let Some(topic) = topic_clean {
            let mut stmt = self.store.db.prepare(
                "SELECT id, project_id, counterparty, topic, original_text, original_value_text,
                        normalized_unit, normalized_value, status, sensitivity, proposed_by,
                        proposed_at, source_ref, supersedes_id
                 FROM negotiation_term_entries
                 WHERE project_id = ?1 AND counterparty = ?2 AND topic = ?3
                 ORDER BY proposed_at ASC, rowid ASC",
            )?;
            let rows = stmt.query_map(params![pid, cp, topic], row_to_negotiation_raw)?;
            for row in rows {
                raw_entries.push(row?.into_entry()?);
            }
        } else {
            let mut stmt = self.store.db.prepare(
                "SELECT id, project_id, counterparty, topic, original_text, original_value_text,
                        normalized_unit, normalized_value, status, sensitivity, proposed_by,
                        proposed_at, source_ref, supersedes_id
                 FROM negotiation_term_entries
                 WHERE project_id = ?1 AND counterparty = ?2
                 ORDER BY proposed_at ASC, rowid ASC",
            )?;
            let rows = stmt.query_map(params![pid, cp], row_to_negotiation_raw)?;
            for row in rows {
                raw_entries.push(row?.into_entry()?);
            }
        }

        let mut entries: Vec<NegotiationTermEntry> = Vec::new();
        let mut stripped_ids: HashSet<String> = HashSet::new();
        let mut blind_spots: Vec<String> = Vec::new();

        for entry in raw_entries {
            if is_blocked_for_audience(audience, entry.sensitivity) {
                stripped_ids.insert(entry.id);
                continue;
            }
            entries.push(entry);
        }

        if !stripped_ids.is_empty() {
            // Redact `supersedes_id` on visible entries when it points to a stripped
            // Bottomline/PersonalPrivate predecessor so its ID cannot leak in ExternalDraft.
            for entry in &mut entries {
                if entry
                    .supersedes_id
                    .as_deref()
                    .map(|prev| stripped_ids.contains(prev))
                    .unwrap_or(false)
                {
                    entry.supersedes_id = None;
                }
            }
            blind_spots.push(BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL.to_string());
        }

        let latest_active = entries.iter().rev().find(|e| e.status.is_active()).cloned();
        let latest_active_status = latest_active.as_ref().map(|e| e.status);
        let is_confirmed = latest_active_status
            .map(NegotiationClaimStatus::is_confirmed)
            .unwrap_or(false);
        let latest_record_class = latest_active_status.map(NegotiationClaimStatus::record_class);

        Ok(NegotiationTimeline {
            project_id: pid.to_string(),
            counterparty: cp.to_string(),
            topic: topic_clean.map(str::to_owned),
            entries,
            latest_active,
            latest_active_status,
            is_confirmed,
            latest_record_class,
            blind_spots,
        })
    }

    /// Searches commercial negotiation term entries within a single `project_id`.
    ///
    /// - Cross-matches equivalent duration units automatically via `normalized_value`
    ///   (e.g., querying `"90天免租"` finds `"三个月"` and vice versa!).
    /// - Supports optional `min_days_opt` numeric threshold filter.
    /// - Physically strips `Bottomline` & `PersonalPrivate` entries when
    ///   `audience == AudienceMode::ExternalDraft`, recording honest `blind_spots`.
    pub fn search_negotiation_terms(
        &self,
        project_id: &str,
        query_text: &str,
        min_days_opt: Option<f64>,
        audience: AudienceMode,
    ) -> Result<NegotiationSearchResult> {
        self.ensure_visual_and_version_schema()?;

        let pid = project_id.trim();
        let trimmed_query = query_text.trim();
        let parsed = parse_bilingual_query(trimmed_query);
        let query_days = normalize_commercial_duration_days(trimmed_query);
        let topic_synonyms = expand_bilingual_synonyms(&parsed, COMMERCIAL_BILINGUAL_PAIRS);

        let mut stmt = self.store.db.prepare(
            "SELECT id, project_id, counterparty, topic, original_text, original_value_text,
                    normalized_unit, normalized_value, status, sensitivity, proposed_by,
                    proposed_at, source_ref, supersedes_id
             FROM negotiation_term_entries
             WHERE project_id = ?1
             ORDER BY proposed_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([pid], row_to_negotiation_raw)?;

        let mut authorized: Vec<NegotiationTermEntry> = Vec::new();
        let mut stripped_ids: HashSet<String> = HashSet::new();
        let mut blind_spots: Vec<String> = Vec::new();

        for row in rows {
            let entry = row?.into_entry()?;
            if is_blocked_for_audience(audience, entry.sensitivity) {
                stripped_ids.insert(entry.id);
                continue;
            }
            authorized.push(entry);
        }

        if !stripped_ids.is_empty() {
            // Redact `supersedes_id` on visible entries when it points to a stripped
            // Bottomline/PersonalPrivate predecessor so its ID cannot leak in ExternalDraft.
            for entry in &mut authorized {
                if entry
                    .supersedes_id
                    .as_deref()
                    .map(|prev| stripped_ids.contains(prev))
                    .unwrap_or(false)
                {
                    entry.supersedes_id = None;
                }
            }
            blind_spots.push(BLIND_SPOT_NEGOTIATION_BOTTOMLINE_EXTERNAL.to_string());
        }

        if trimmed_query.is_empty() && min_days_opt.is_none() {
            return Ok(NegotiationSearchResult {
                hits: Vec::new(),
                blind_spots,
            });
        }

        let mut hits: Vec<NegotiationTermHit> = Vec::new();
        for entry in authorized {
            if let Some(min_days) = min_days_opt {
                let passes_min = entry.normalized_unit.as_deref() == Some("days")
                    && entry
                        .normalized_value
                        .map(|v| v >= min_days - 1e-6)
                        .unwrap_or(false);
                if !passes_min {
                    continue;
                }
            }

            let mut score = 0.0;
            let mut match_reasons: Vec<String> = Vec::new();

            // 1. Cross-unit normalized duration match (e.g. "90天" <-> "三个月")
            if let (Some(qd), Some("days"), Some(ev)) = (
                query_days,
                entry.normalized_unit.as_deref(),
                entry.normalized_value,
            ) {
                if (ev - qd).abs() < 1e-6 {
                    score += 12.0;
                    match_reasons.push("normalized_duration_exact".to_string());
                }
            }

            // 2. Text & commercial topic synonym match across entry fields
            if !trimmed_query.is_empty() {
                let text_haystack = format!(
                    "{} {} {} {} {}",
                    entry.counterparty,
                    entry.topic,
                    entry.original_text,
                    entry.original_value_text,
                    entry.proposed_by
                );
                let text_score = score_text_against_query(&text_haystack, &parsed, &topic_synonyms);
                if text_score > 0.0 {
                    score += text_score;
                    match_reasons.push("text_or_topic_match".to_string());
                }
            } else if min_days_opt.is_some() {
                score += 1.0;
                match_reasons.push("min_days_filter".to_string());
            }

            if score <= 0.0 {
                continue;
            }

            let counterparty = entry.counterparty.clone();
            let original_value_text = entry.original_value_text.clone();
            let status = entry.status;
            let is_confirmed = status.is_confirmed();
            let record_class = status.record_class();
            let source_ref = entry.source_ref.clone();

            hits.push(NegotiationTermHit {
                entry,
                counterparty,
                original_value_text,
                status,
                is_confirmed,
                record_class,
                source_ref,
                score,
                match_reasons,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.entry.proposed_at.cmp(&a.entry.proposed_at))
                .then_with(|| a.entry.id.cmp(&b.entry.id))
        });

        Ok(NegotiationSearchResult { hits, blind_spots })
    }
}

// ============================================================================
// Internal SQLite Row Decoding Helpers
// ============================================================================

struct RawVisualClueRow {
    id: String,
    project_id: Option<String>,
    source_ref: String,
    origin_sha256: String,
    delegation_mode: String,
    sensitivity: String,
    allow_cloud_llm: i64,
    materials_json: String,
    colors_json: String,
    architectural_elements_json: String,
    lighting_json: String,
    ocr_text: String,
    caption_summary: String,
    tags_json: String,
    captured_at: i64,
}

impl RawVisualClueRow {
    fn into_record(self) -> Result<VisualClueRecord> {
        Ok(VisualClueRecord {
            id: self.id,
            project_id: self.project_id,
            source_ref: self.source_ref,
            origin_sha256: self.origin_sha256,
            delegation_mode: delegation_mode_from_str(&self.delegation_mode)?,
            sensitivity: sensitivity_from_str(&self.sensitivity)?,
            allow_cloud_llm: self.allow_cloud_llm != 0,
            materials: serde_json::from_str(&self.materials_json)?,
            colors: serde_json::from_str(&self.colors_json)?,
            architectural_elements: serde_json::from_str(&self.architectural_elements_json)?,
            lighting: serde_json::from_str(&self.lighting_json)?,
            ocr_text: self.ocr_text,
            caption_summary: self.caption_summary,
            tags: serde_json::from_str(&self.tags_json)?,
            captured_at: self.captured_at,
        })
    }
}

fn row_to_visual_clue_raw(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawVisualClueRow> {
    Ok(RawVisualClueRow {
        id: r.get(0)?,
        project_id: r.get(1)?,
        source_ref: r.get(2)?,
        origin_sha256: r.get(3)?,
        delegation_mode: r.get(4)?,
        sensitivity: r.get(5)?,
        allow_cloud_llm: r.get(6)?,
        materials_json: r.get(7)?,
        colors_json: r.get(8)?,
        architectural_elements_json: r.get(9)?,
        lighting_json: r.get(10)?,
        ocr_text: r.get(11)?,
        caption_summary: r.get(12)?,
        tags_json: r.get(13)?,
        captured_at: r.get(14)?,
    })
}

struct RawNegotiationRow {
    id: String,
    project_id: String,
    counterparty: String,
    topic: String,
    original_text: String,
    original_value_text: String,
    normalized_unit: Option<String>,
    normalized_value: Option<f64>,
    status: String,
    sensitivity: String,
    proposed_by: String,
    proposed_at: i64,
    source_ref: String,
    supersedes_id: Option<String>,
}

impl RawNegotiationRow {
    fn into_entry(self) -> Result<NegotiationTermEntry> {
        Ok(NegotiationTermEntry {
            id: self.id,
            project_id: self.project_id,
            counterparty: self.counterparty,
            topic: self.topic,
            original_text: self.original_text,
            original_value_text: self.original_value_text,
            normalized_unit: self.normalized_unit,
            normalized_value: self.normalized_value,
            status: NegotiationClaimStatus::from_str(&self.status)?,
            sensitivity: sensitivity_from_str(&self.sensitivity)?,
            proposed_by: self.proposed_by,
            proposed_at: self.proposed_at,
            source_ref: self.source_ref,
            supersedes_id: self.supersedes_id,
        })
    }
}

fn row_to_negotiation_raw(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawNegotiationRow> {
    Ok(RawNegotiationRow {
        id: r.get(0)?,
        project_id: r.get(1)?,
        counterparty: r.get(2)?,
        topic: r.get(3)?,
        original_text: r.get(4)?,
        original_value_text: r.get(5)?,
        normalized_unit: r.get(6)?,
        normalized_value: r.get(7)?,
        status: r.get(8)?,
        sensitivity: r.get(9)?,
        proposed_by: r.get(10)?,
        proposed_at: r.get(11)?,
        source_ref: r.get(12)?,
        supersedes_id: r.get(13)?,
    })
}
