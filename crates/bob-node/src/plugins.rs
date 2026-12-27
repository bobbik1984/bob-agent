//! Optional Plugin Manager & Isolated Runner for `bob-node`.
//!
//! First official optional plugin: `ai-forum` (Multi-Role Deep Review Engine, L1/L2/L3).
//! - Default OFF / not installed; zero mandatory dependency on Bob core.
//! - Supports one-click install from GitHub (`git clone` or release tarball fallback) into
//!   `<data_dir>/plugins/<plugin_id>/`.
//! - Explicit Brain selection:
//!   1. `subscription`: uses locally installed & logged-in subscription CLI (`codex` / `agy`),
//!      never touching pay-as-you-go API keys.
//!   2. `bob_byok`: reuses a provider API key already vaulted in Bob's `ModelHubRuntime`
//!      (requires explicit user consent + budget cap; key passed only via ephemeral child env).
//!   3. `custom_api`: stores a dedicated API key encrypted in Bob's `FileVaultSecretStore`
//!      (`plugin:ai-forum:api_key`, never written to plaintext JSON; requires explicit consent).

use crate::{now_millis, NodeContext};
use bob_runtime::{FileVaultSecretStore, ModelHubRuntime, SecretStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const PLUGINS_STATE_FILE: &str = "plugins_state.json";
const AI_FORUM_PLUGIN_ID: &str = "ai-forum";
const AI_FORUM_VERSION: &str = "v0.5.0";
const AI_FORUM_REPO_URL: &str = "https://github.com/bobbik1984/ai-forum.git";
const AI_FORUM_TARBALL_URL: &str =
    "https://github.com/bobbik1984/ai-forum/archive/refs/tags/v0.5.0.tar.gz";
const AI_FORUM_SECRET_SLOT: &str = "plugin-ai-forum-api-key";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginBrainConfig {
    /// "subscription" | "bob_byok" | "custom_api"
    #[serde(default = "default_brain_mode")]
    pub brain_mode: String,
    /// "codex" | "agy"
    #[serde(default = "default_sub_cli")]
    pub subscription_cli: String,
    #[serde(default)]
    pub subscription_model: String,
    /// Bob ModelHub role ("main" | "maker" | "flash") or "provider::model"
    #[serde(default = "default_byok_ref")]
    pub byok_model_ref: String,
    #[serde(default)]
    pub custom_base_url: String,
    #[serde(default)]
    pub custom_model: String,
    #[serde(default = "default_budget_limit")]
    pub api_budget_limit: f64,
    #[serde(default)]
    pub api_consent_confirmed: bool,
}

fn default_brain_mode() -> String {
    "subscription".to_owned()
}
fn default_sub_cli() -> String {
    "codex".to_owned()
}
fn default_byok_ref() -> String {
    "main".to_owned()
}
fn default_budget_limit() -> f64 {
    5.0
}

impl Default for PluginBrainConfig {
    fn default() -> Self {
        Self {
            brain_mode: default_brain_mode(),
            subscription_cli: default_sub_cli(),
            subscription_model: String::new(),
            byok_model_ref: default_byok_ref(),
            custom_base_url: String::new(),
            custom_model: String::new(),
            api_budget_limit: default_budget_limit(),
            api_consent_confirmed: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledPluginRecord {
    pub id: String,
    pub installed: bool,
    pub enabled: bool,
    pub version: String,
    pub repo_url: String,
    pub install_dir: String,
    #[serde(default)]
    pub brain: PluginBrainConfig,
    pub installed_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PluginsStateDoc {
    #[serde(default)]
    plugins: HashMap<String, InstalledPluginRecord>,
}

fn load_state(data_dir: &Path) -> PluginsStateDoc {
    let path = data_dir.join(PLUGINS_STATE_FILE);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<PluginsStateDoc>(&raw).ok())
        .unwrap_or_default()
}

fn save_state(data_dir: &Path, doc: &PluginsStateDoc) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("PLUGINS_DIR_FAILED: {e}"))?;
    let path = data_dir.join(PLUGINS_STATE_FILE);
    let tmp = data_dir.join(format!("{PLUGINS_STATE_FILE}.tmp"));
    let body = serde_json::to_string_pretty(doc).map_err(|e| format!("PLUGINS_SER_FAILED: {e}"))?;
    std::fs::write(&tmp, body).map_err(|e| format!("PLUGINS_WRITE_FAILED: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("PLUGINS_RENAME_FAILED: {e}"))?;
    Ok(())
}

fn find_executable(candidates: &[&str]) -> Option<String> {
    let path_var = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    for name in candidates {
        for dir in std::env::split_paths(&path_var) {
            for ext in exts {
                let p = dir.join(format!("{name}{ext}"));
                if p.is_file() {
                    return Some(p.to_string_lossy().into_owned());
                }
            }
        }
        #[cfg(unix)]
        if let Ok(home) = std::env::var("HOME") {
            let local_bin = PathBuf::from(home).join(".local/bin").join(name);
            if local_bin.is_file() {
                return Some(local_bin.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn detect_python() -> Option<String> {
    find_executable(&["python3", "python"])
}

fn detect_subscriptions() -> Vec<String> {
    let mut out = Vec::new();
    for cli in ["codex", "agy"] {
        if find_executable(&[cli]).is_some() {
            out.push(cli.to_owned());
        }
    }
    out
}

fn mask_secret_prefix(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let prefix: String = trimmed.chars().take(4).collect();
    format!("{prefix}••••")
}

fn configured_bob_byok_models(data_dir: &Path) -> Vec<Value> {
    let Ok(rt) = ModelHubRuntime::with_file_vault(data_dir.to_path_buf()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for role in ["main", "maker", "flash"] {
        if let Ok(profile) = rt.resolve_role_profile(role) {
            if profile.api_key_configured && !profile.base_url.trim().is_empty() {
                out.push(json!({
                    "ref": role,
                    "label": format!("{role} · {} ({})", profile.label, profile.model_id),
                    "provider_kind": profile.provider_kind,
                    "model_id": profile.model_id,
                    "base_url": profile.base_url,
                }));
            }
        }
    }
    out
}

fn is_valid_plugin_id(id: &str) -> bool {
    id == AI_FORUM_PLUGIN_ID
}

fn build_ai_forum_entry(data_dir: &Path, doc: &PluginsStateDoc) -> Value {
    let rec = doc.plugins.get(AI_FORUM_PLUGIN_ID).cloned().unwrap_or_else(|| {
        InstalledPluginRecord {
            id: AI_FORUM_PLUGIN_ID.to_owned(),
            installed: false,
            enabled: false,
            version: AI_FORUM_VERSION.to_owned(),
            repo_url: AI_FORUM_REPO_URL.to_owned(),
            install_dir: data_dir
                .join("plugins")
                .join(AI_FORUM_PLUGIN_ID)
                .to_string_lossy()
                .into_owned(),
            brain: PluginBrainConfig::default(),
            installed_at: 0,
            updated_at: 0,
        }
    });
    let entry_path = PathBuf::from(&rec.install_dir).join("bob_plugin_entry.py");
    let actually_installed = rec.installed && entry_path.is_file();
    let python_bin = detect_python();
    let detected_subs = detect_subscriptions();
    let bob_byok_options = configured_bob_byok_models(data_dir);

    let (has_custom_api_key, custom_api_key_mask) = FileVaultSecretStore::open(data_dir)
        .ok()
        .and_then(|vault| vault.get(AI_FORUM_SECRET_SLOT).ok())
        .filter(|s| !s.trim().is_empty())
        .map(|s| (true, mask_secret_prefix(&s)))
        .unwrap_or((false, String::new()));

    json!({
        "id": AI_FORUM_PLUGIN_ID,
        "name": "AI Forum",
        "title": "AI Forum · 多角色深度评审",
        "title_en": "AI Forum · Multi-Role Deep Review",
        "description": "围绕同一份脱敏材料组织多角色独立立论、互相质询与主持人综合裁决（L1/L2/L3），输出结构化结论、最强反对理由、改判条件与可打印综述。支持使用已有订阅（Codex / AGY）或显式授权的 BYOK / 自定义 API Key。",
        "description_en": "Run structured L1/L2/L3 multi-role debates (Anchor, Divergent, Skeptic, Conductor) on sanitized materials with traceable objections and printable summaries. Supports your existing Codex/AGY subscription or explicitly consented BYOK / custom API keys.",
        "version": rec.version,
        "latest_version": AI_FORUM_VERSION,
        "repo_url": if rec.repo_url.is_empty() { AI_FORUM_REPO_URL } else { &rec.repo_url },
        "tarball_url": AI_FORUM_TARBALL_URL,
        "installed": actually_installed,
        "enabled": actually_installed && rec.enabled,
        "install_dir": rec.install_dir,
        "python_available": python_bin.is_some(),
        "detected_subscriptions": detected_subs,
        "bob_byok_options": bob_byok_options,
        "brain": {
            "brain_mode": rec.brain.brain_mode,
            "subscription_cli": rec.brain.subscription_cli,
            "subscription_model": rec.brain.subscription_model,
            "byok_model_ref": rec.brain.byok_model_ref,
            "custom_base_url": rec.brain.custom_base_url,
            "custom_model": rec.brain.custom_model,
            "api_budget_limit": rec.brain.api_budget_limit,
            "api_consent_confirmed": rec.brain.api_consent_confirmed,
            "has_custom_api_key": has_custom_api_key,
            "custom_api_key_mask": custom_api_key_mask,
        },
        "installed_at": rec.installed_at,
        "updated_at": rec.updated_at,
    })
}

pub fn list_plugins(data_dir: &Path) -> Value {
    let doc = load_state(data_dir);
    json!({
        "plugins": [build_ai_forum_entry(data_dir, &doc)],
    })
}

fn validate_repo_url(url: &str) -> Result<String, String> {
    let clean = url.trim();
    if clean.is_empty() {
        return Ok(AI_FORUM_REPO_URL.to_owned());
    }
    if !(clean.starts_with("https://github.com/")
        || clean.starts_with("git@github.com:")
        || clean.starts_with("https://"))
    {
        return Err("PLUGIN_REPO_URL_INVALID".to_owned());
    }
    if clean.chars().any(|c| c.is_whitespace() || c == ';' || c == '|' || c == '&' || c == '`') {
        return Err("PLUGIN_REPO_URL_INVALID".to_owned());
    }
    Ok(clean.to_owned())
}

pub fn install_plugin(data_dir: &Path, args: &Value) -> Result<Value, String> {
    let plugin_id = args
        .get("pluginId")
        .or_else(|| args.get("id"))
        .and_then(Value::as_str)
        .unwrap_or(AI_FORUM_PLUGIN_ID)
        .trim();
    if !is_valid_plugin_id(plugin_id) {
        return Err("PLUGIN_UNKNOWN".to_owned());
    }
    let python_bin = detect_python().ok_or_else(|| "PLUGIN_PYTHON3_REQUIRED".to_owned())?;
    let repo_url = validate_repo_url(
        args.get("repoUrl")
            .and_then(Value::as_str)
            .unwrap_or(AI_FORUM_REPO_URL),
    )?;
    let plugins_root = data_dir.join("plugins");
    std::fs::create_dir_all(&plugins_root).map_err(|e| format!("PLUGIN_DIR_FAILED: {e}"))?;
    let target_dir = plugins_root.join(plugin_id);
    let stage_dir = plugins_root.join(format!(".{plugin_id}-stage-{}", now_millis()));
    let _ = std::fs::remove_dir_all(&stage_dir);

    let mut installed_ok = false;
    let mut last_err = String::new();

    // Strategy 1: git clone --depth 1 (works for both public repos and private repos with host SSH/git credentials)
    if let Some(git_bin) = find_executable(&["git"]) {
        let mut clone_ok = Command::new(&git_bin)
            .args(["clone", "--depth", "1", "--branch", AI_FORUM_VERSION, &repo_url])
            .arg(&stage_dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .map(|o| {
                if o.status.success() {
                    true
                } else {
                    last_err = String::from_utf8_lossy(&o.stderr).trim().chars().take(240).collect();
                    false
                }
            })
            .unwrap_or(false);

        if !clone_ok {
            let _ = std::fs::remove_dir_all(&stage_dir);
            clone_ok = Command::new(&git_bin)
                .args(["clone", "--depth", "1", &repo_url])
                .arg(&stage_dir)
                .env("GIT_TERMINAL_PROMPT", "0")
                .output()
                .map(|o| {
                    if o.status.success() {
                        true
                    } else {
                        last_err = String::from_utf8_lossy(&o.stderr).trim().chars().take(240).collect();
                        false
                    }
                })
                .unwrap_or(false);
        }
        installed_ok = clone_ok;
    }

    // Strategy 2: public GitHub release tarball fallback via curl + tar
    if !installed_ok {
        let _ = std::fs::remove_dir_all(&stage_dir);
        let _ = std::fs::create_dir_all(&stage_dir);
        let tgz = plugins_root.join(format!(".{plugin_id}-{}.tar.gz", now_millis()));
        let tarball_url = args
            .get("tarballUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| s.starts_with("https://"))
            .unwrap_or(AI_FORUM_TARBALL_URL);
        if let Some(curl_bin) = find_executable(&["curl"]) {
            let dl = Command::new(&curl_bin)
                .args(["-fsSL", "--max-time", "45", "-o"])
                .arg(&tgz)
                .arg(tarball_url)
                .output();
            if dl.as_ref().is_ok_and(|o| o.status.success()) {
                if let Some(tar_bin) = find_executable(&["tar"]) {
                    let untar = Command::new(&tar_bin)
                        .args(["-xzf"])
                        .arg(&tgz)
                        .arg("--strip-components=1")
                        .arg("-C")
                        .arg(&stage_dir)
                        .output();
                    if untar.as_ref().is_ok_and(|o| o.status.success()) {
                        installed_ok = true;
                    } else if let Ok(o) = untar {
                        last_err = String::from_utf8_lossy(&o.stderr).trim().chars().take(240).collect();
                    }
                }
            } else if let Ok(o) = dl {
                last_err = String::from_utf8_lossy(&o.stderr).trim().chars().take(240).collect();
            }
        }
        let _ = std::fs::remove_file(&tgz);
    }

    if !installed_ok || !stage_dir.join("bob_plugin_entry.py").is_file() {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(format!(
            "PLUGIN_INSTALL_FAILED: {}",
            if last_err.is_empty() {
                "Unable to download ai-forum (ensure repo is public or host git has access)"
            } else {
                &last_err
            }
        ));
    }

    // Verify entrypoint via --probe before activating
    let probe = Command::new(&python_bin)
        .arg(stage_dir.join("bob_plugin_entry.py"))
        .arg("--probe")
        .output()
        .map_err(|e| format!("PLUGIN_PROBE_FAILED: {e}"))?;
    if !probe.status.success() {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err("PLUGIN_PROBE_FAILED".to_owned());
    }

    let backup_dir = plugins_root.join(format!(".{plugin_id}-prev-{}", now_millis()));
    if target_dir.exists() {
        let _ = std::fs::rename(&target_dir, &backup_dir);
    }
    if let Err(e) = std::fs::rename(&stage_dir, &target_dir) {
        if backup_dir.exists() {
            let _ = std::fs::rename(&backup_dir, &target_dir);
        }
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(format!("PLUGIN_ACTIVATE_FAILED: {e}"));
    }
    let _ = std::fs::remove_dir_all(&backup_dir);

    let now = now_millis();
    let mut doc = load_state(data_dir);
    let prev_brain = doc
        .plugins
        .get(plugin_id)
        .map(|r| r.brain.clone())
        .unwrap_or_else(|| {
            let mut b = PluginBrainConfig::default();
            let subs = detect_subscriptions();
            if let Some(first_sub) = subs.first() {
                b.brain_mode = "subscription".to_owned();
                b.subscription_cli = first_sub.clone();
            } else if !configured_bob_byok_models(data_dir).is_empty() {
                b.brain_mode = "bob_byok".to_owned();
            } else {
                b.brain_mode = "custom_api".to_owned();
            }
            b
        });
    doc.plugins.insert(
        plugin_id.to_owned(),
        InstalledPluginRecord {
            id: plugin_id.to_owned(),
            installed: true,
            enabled: true,
            version: AI_FORUM_VERSION.to_owned(),
            repo_url,
            install_dir: target_dir.to_string_lossy().into_owned(),
            brain: prev_brain,
            installed_at: now,
            updated_at: now,
        },
    );
    save_state(data_dir, &doc)?;
    Ok(build_ai_forum_entry(data_dir, &doc))
}

pub fn configure_plugin(data_dir: &Path, args: &Value) -> Result<Value, String> {
    let plugin_id = args
        .get("pluginId")
        .or_else(|| args.get("id"))
        .and_then(Value::as_str)
        .unwrap_or(AI_FORUM_PLUGIN_ID)
        .trim();
    if !is_valid_plugin_id(plugin_id) {
        return Err("PLUGIN_UNKNOWN".to_owned());
    }
    let mut doc = load_state(data_dir);
    let rec = doc
        .plugins
        .entry(plugin_id.to_owned())
        .or_insert_with(|| InstalledPluginRecord {
            id: plugin_id.to_owned(),
            installed: false,
            enabled: false,
            version: AI_FORUM_VERSION.to_owned(),
            repo_url: AI_FORUM_REPO_URL.to_owned(),
            install_dir: data_dir
                .join("plugins")
                .join(plugin_id)
                .to_string_lossy()
                .into_owned(),
            brain: PluginBrainConfig::default(),
            installed_at: 0,
            updated_at: now_millis(),
        });

    if let Some(enabled) = args.get("enabled").and_then(Value::as_bool) {
        rec.enabled = enabled;
    }
    if let Some(mode) = args.get("brainMode").or_else(|| args.get("brain_mode")).and_then(Value::as_str) {
        if matches!(mode, "subscription" | "bob_byok" | "custom_api") {
            rec.brain.brain_mode = mode.to_owned();
        }
    }
    if let Some(cli) = args.get("subscriptionCli").or_else(|| args.get("subscription_cli")).and_then(Value::as_str) {
        if matches!(cli, "codex" | "agy") {
            rec.brain.subscription_cli = cli.to_owned();
        }
    }
    if let Some(sm) = args.get("subscriptionModel").or_else(|| args.get("subscription_model")).and_then(Value::as_str) {
        rec.brain.subscription_model = sm.trim().to_owned();
    }
    if let Some(byok) = args.get("byokModelRef").or_else(|| args.get("byok_model_ref")).and_then(Value::as_str) {
        let clean = byok.trim();
        if !clean.is_empty() {
            rec.brain.byok_model_ref = clean.to_owned();
        }
    }
    if let Some(url) = args.get("customBaseUrl").or_else(|| args.get("custom_base_url")).and_then(Value::as_str) {
        rec.brain.custom_base_url = url.trim().to_owned();
    }
    if let Some(model) = args.get("customModel").or_else(|| args.get("custom_model")).and_then(Value::as_str) {
        rec.brain.custom_model = model.trim().to_owned();
    }
    if let Some(limit) = args.get("apiBudgetLimit").or_else(|| args.get("api_budget_limit")).and_then(Value::as_f64) {
        if limit.is_finite() && limit >= 0.0 && limit <= 500.0 {
            rec.brain.api_budget_limit = limit;
        }
    }
    if let Some(consent) = args.get("apiConsentConfirmed").or_else(|| args.get("api_consent_confirmed")).and_then(Value::as_bool) {
        rec.brain.api_consent_confirmed = consent;
    }

    if let Some(clear_key) = args.get("clearCustomApiKey").and_then(Value::as_bool) {
        if clear_key {
            if let Ok(vault) = FileVaultSecretStore::open(data_dir) {
                let _ = vault.clear(AI_FORUM_SECRET_SLOT);
            }
        }
    }
    if let Some(raw_key) = args.get("customApiKey").or_else(|| args.get("custom_api_key")).and_then(Value::as_str) {
        let trimmed = raw_key.trim();
        if !trimmed.is_empty() {
            let vault = FileVaultSecretStore::open(data_dir)
                .map_err(|e| format!("PLUGIN_VAULT_ERROR: {e}"))?;
            vault
                .set(AI_FORUM_SECRET_SLOT, trimmed)
                .map_err(|e| format!("PLUGIN_VAULT_SAVE_FAILED: {e}"))?;
        }
    }

    rec.updated_at = now_millis();
    save_state(data_dir, &doc)?;
    Ok(build_ai_forum_entry(data_dir, &doc))
}

pub fn uninstall_plugin(data_dir: &Path, args: &Value) -> Result<Value, String> {
    let plugin_id = args
        .get("pluginId")
        .or_else(|| args.get("id"))
        .and_then(Value::as_str)
        .unwrap_or(AI_FORUM_PLUGIN_ID)
        .trim();
    if !is_valid_plugin_id(plugin_id) {
        return Err("PLUGIN_UNKNOWN".to_owned());
    }
    let target_dir = data_dir.join("plugins").join(plugin_id);
    if target_dir.exists() {
        std::fs::remove_dir_all(&target_dir).map_err(|e| format!("PLUGIN_REMOVE_FAILED: {e}"))?;
    }
    if let Ok(vault) = FileVaultSecretStore::open(data_dir) {
        let _ = vault.clear(AI_FORUM_SECRET_SLOT);
    }
    let mut doc = load_state(data_dir);
    doc.plugins.remove(plugin_id);
    save_state(data_dir, &doc)?;
    Ok(build_ai_forum_entry(data_dir, &doc))
}

pub fn run_ai_forum(data_dir: &Path, args: &Value) -> Result<Value, String> {
    let doc = load_state(data_dir);
    let rec = doc
        .plugins
        .get(AI_FORUM_PLUGIN_ID)
        .ok_or_else(|| "AI_FORUM_NOT_INSTALLED".to_owned())?;
    let entry_path = PathBuf::from(&rec.install_dir).join("bob_plugin_entry.py");
    if !rec.installed || !rec.enabled || !entry_path.is_file() {
        return Err("AI_FORUM_NOT_ENABLED".to_owned());
    }
    let python_bin = detect_python().ok_or_else(|| "PLUGIN_PYTHON3_REQUIRED".to_owned())?;

    let topic = args
        .get("topic")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "AI_FORUM_TOPIC_REQUIRED".to_owned())?;
    if topic.chars().count() > 24_000 {
        return Err("AI_FORUM_TOPIC_TOO_LONG".to_owned());
    }
    let level = args
        .get("level")
        .and_then(Value::as_str)
        .unwrap_or("L2")
        .trim()
        .to_ascii_uppercase();
    if !matches!(level.as_str(), "L1" | "L2" | "L3") {
        return Err("AI_FORUM_INVALID_LEVEL".to_owned());
    }

    let brain = &rec.brain;
    let override_mode = args
        .get("brainMode")
        .or_else(|| args.get("brain_mode"))
        .and_then(Value::as_str)
        .unwrap_or(&brain.brain_mode);
    let approve_api = args
        .get("approveApi")
        .or_else(|| args.get("approve_api"))
        .and_then(Value::as_bool)
        .unwrap_or(brain.api_consent_confirmed);

    let mut cmd = Command::new(&python_bin);
    cmd.arg(&entry_path)
        .arg("--run")
        .arg("--level")
        .arg(&level)
        .arg("--timeout")
        .arg("180")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    match override_mode {
        "subscription" => {
            let cli = args
                .get("subscriptionCli")
                .and_then(Value::as_str)
                .unwrap_or(&brain.subscription_cli);
            cmd.arg("--brain-mode")
                .arg("subscription")
                .arg("--cli")
                .arg(cli);
            if !brain.subscription_model.is_empty() {
                cmd.arg("--model").arg(&brain.subscription_model);
            }
        }
        "bob_byok" => {
            if !approve_api {
                return Err("AI_FORUM_API_CONSENT_REQUIRED".to_owned());
            }
            let rt = ModelHubRuntime::with_file_vault(data_dir.to_path_buf())
                .map_err(|e| format!("MODEL_HUB_UNAVAILABLE: {e}"))?;
            let (profile, api_key) = rt
                .resolve_role_profile_with_key(&brain.byok_model_ref)
                .map_err(|e| format!("BYOK_MODEL_UNAVAILABLE: {e}"))?;
            cmd.arg("--brain-mode")
                .arg("api")
                .arg("--approve-api")
                .arg("--base-url")
                .arg(&profile.base_url)
                .arg("--model")
                .arg(&profile.model_id)
                .arg("--budget-limit")
                .arg(format!("{:.2}", brain.api_budget_limit))
                .env("BOB_PLUGIN_API_KEY", api_key);
        }
        "custom_api" => {
            if !approve_api {
                return Err("AI_FORUM_API_CONSENT_REQUIRED".to_owned());
            }
            if brain.custom_base_url.trim().is_empty() || brain.custom_model.trim().is_empty() {
                return Err("AI_FORUM_CUSTOM_API_INCOMPLETE".to_owned());
            }
            let vault = FileVaultSecretStore::open(data_dir)
                .map_err(|e| format!("PLUGIN_VAULT_ERROR: {e}"))?;
            let api_key = vault
                .get(AI_FORUM_SECRET_SLOT)
                .map_err(|_| "AI_FORUM_CUSTOM_API_KEY_MISSING".to_owned())?;
            if api_key.trim().is_empty() {
                return Err("AI_FORUM_CUSTOM_API_KEY_MISSING".to_owned());
            }
            cmd.arg("--brain-mode")
                .arg("api")
                .arg("--approve-api")
                .arg("--base-url")
                .arg(brain.custom_base_url.trim())
                .arg("--model")
                .arg(brain.custom_model.trim())
                .arg("--budget-limit")
                .arg(format!("{:.2}", brain.api_budget_limit))
                .env("BOB_PLUGIN_API_KEY", api_key);
        }
        _ => return Err("AI_FORUM_INVALID_BRAIN_MODE".to_owned()),
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("AI_FORUM_SPAWN_FAILED: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(topic.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("AI_FORUM_WAIT_FAILED: {e}"))?;
    let stdout_str = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let parsed: Value = serde_json::from_str(&stdout_str).map_err(|_| {
        let stderr_snip: String = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(240)
            .collect();
        format!("AI_FORUM_BAD_OUTPUT: {stderr_snip}")
    })?;
    if !output.status.success() || parsed.get("ok").and_then(Value::as_bool) != Some(true) {
        let err = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("AI_FORUM_RUN_FAILED");
        return Err(err.to_owned());
    }
    Ok(parsed)
}

pub fn handle_plugin_rpc(
    state: &Arc<Mutex<NodeContext>>,
    command: &str,
    args: &Value,
) -> Result<Value, String> {
    let data_dir = {
        let guard = state
            .lock()
            .map_err(|_| "NODE_LOCK_POISONED".to_owned())?;
        guard.runtime.data_dir.clone()
    };
    match command {
        "app_plugins_list" => Ok(list_plugins(&data_dir)),
        "app_plugin_install" => install_plugin(&data_dir, args),
        "app_plugin_configure" => configure_plugin(&data_dir, args),
        "app_plugin_uninstall" => uninstall_plugin(&data_dir, args),
        "app_plugin_ai_forum_run" => run_ai_forum(&data_dir, args),
        _ => Err("PLUGIN_RPC_UNKNOWN".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn plugin_configure_vaults_custom_api_key_without_plaintext_leak() {
        let td = TempDir::new().unwrap();
        let entry = configure_plugin(
            td.path(),
            &json!({
                "pluginId": "ai-forum",
                "brainMode": "custom_api",
                "customBaseUrl": "https://api.example.com/v1",
                "customModel": "gpt-4.1-mini",
                "customApiKey": "sk-test-super-secret-value-9999",
                "apiBudgetLimit": 8.0,
                "apiConsentConfirmed": true
            }),
        )
        .unwrap();
        assert_eq!(entry["brain"]["brain_mode"], "custom_api");
        assert_eq!(entry["brain"]["has_custom_api_key"], true);
        assert_eq!(entry["brain"]["custom_api_key_mask"], "sk-t••••");

        // Ensure plaintext secret is NEVER written into plugins_state.json
        let state_raw = std::fs::read_to_string(td.path().join(PLUGINS_STATE_FILE)).unwrap();
        assert!(!state_raw.contains("super-secret-value"));

        // Clear custom key
        let cleared = configure_plugin(
            td.path(),
            &json!({ "pluginId": "ai-forum", "clearCustomApiKey": true }),
        )
        .unwrap();
        assert_eq!(cleared["brain"]["has_custom_api_key"], false);
    }

    #[test]
    fn plugin_list_reports_default_uninstalled_and_review_requires_install() {
        let td = TempDir::new().unwrap();
        let list = list_plugins(td.path());
        let first = &list["plugins"][0];
        assert_eq!(first["id"], "ai-forum");
        assert_eq!(first["installed"], false);
        assert_eq!(first["enabled"], false);

        let err = run_ai_forum(td.path(), &json!({ "topic": "test", "level": "L2" })).unwrap_err();
        assert_eq!(err, "AI_FORUM_NOT_INSTALLED");
    }
}
