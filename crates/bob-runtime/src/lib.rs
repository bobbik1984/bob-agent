//! Platform-neutral runtime services shared between Tauri (`bob-app`) and the
//! headless/self-hosted node (`bob-node`).
//!
//! Responsibilities (`XP-01`, `XP-02`, `XP-03`):
//! - `SecretStore` trait + `FileVaultSecretStore` (0600 permissions on Unix,
//!   never exporting raw keys to sync bundles or UI snapshots).
//! - `HttpClient` trait + `DefaultHttpClient` (loopback HTTP + HTTPS via curl).
//! - `RuntimeCapabilityManifest` reporting explicit host capabilities.
//! - `ModelHubRuntime` managing `model_providers.json`, `model_hub_state.json`,
//!   `online_cache.json`, BYOK execution, and Online Client API v1 calls.

pub mod tool_inventory;
pub mod tool_policy;
pub mod agy_directory;
pub mod barcode;
pub mod budget;
pub mod capability_borrowing;
pub mod claude_harness;
pub mod claude_rpc;
pub mod context_capsule;
pub mod doc_extract;
mod dsh_file_context;
pub mod dsh_session;
pub mod dsh_transport;
pub mod external_todos;
pub mod features;
pub mod followup_lifecycle;
pub mod growth;
pub mod harness_auth;
pub mod harness_registry;
pub mod host_tools;
pub mod model_presets;
pub mod native_harness;
pub mod assistant_context;
pub mod net_guard;
pub mod node_pairing;
pub mod offload;
pub mod orchestrator;
pub mod project_context;
pub mod project_registry;
pub mod routines;
pub mod runtime_rpc;
pub mod session_archive;
pub mod subagent_pool;
pub mod tool_bus;
pub mod tool_tracker;
pub mod vision;
pub mod web_tools;
pub mod worker_ledger;
pub mod workspace_context;
pub use base64;
pub use reqwest;
use bob_kernel::app::LocalApp;
use bob_kernel::direct_provider::{
    DirectChatTurn, DirectProviderProfile, DirectProviderProfileInput,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const DEFAULT_SLOT: &str = "provider-key-default";
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
pub(crate) const TOOL_KEY_IDS: [&str; 4] = ["tavily", "tinyfish", "TAVILY_API_KEY", "TINYFISH_API_KEY"];
pub(crate) const EMBEDDED_MODEL_REGISTRY: &str =
    include_str!("../../../apps/bob-app/src-tauri/resources/model_providers.json");

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeCapabilityManifest {
    pub camera_scan: bool,
    pub local_process_runner: bool,
    pub tls_home_host: bool,
    pub os_secret_store: bool,
    pub browser_mode: bool,
}

impl RuntimeCapabilityManifest {
    pub fn headless_node() -> Self {
        Self {
            camera_scan: false,
            local_process_runner: true,
            tls_home_host: true,
            os_secret_store: true,
            browser_mode: true,
        }
    }
}

pub trait SecretStore: Send + Sync {
    fn get(&self, slot: &str) -> Result<String, &'static str>;
    fn set(&self, slot: &str, secret: &str) -> Result<(), &'static str>;
    fn clear(&self, slot: &str) -> Result<(), &'static str>;
    fn has(&self, slot: &str) -> bool {
        self.get(slot).is_ok_and(|v| !v.trim().is_empty())
    }
}

fn generate_entropy_seed(label: &str) -> Vec<u8> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut hasher = Sha256::new();
    hasher.update(b"bob-vault-csprng-v2:");
    hasher.update(label.as_bytes());
    hasher.update(now_millis().to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(seq.to_le_bytes());
    let stack_addr = (&seq as *const u64) as usize;
    hasher.update(stack_addr.to_le_bytes());
    if let Ok(nanos) = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()) {
        hasher.update(nanos.to_le_bytes());
    }
    #[cfg(unix)]
    {
        if let Ok(mut urandom) = std::fs::File::open("/dev/urandom") {
            let mut os_bytes = [0u8; 32];
            if urandom.read_exact(&mut os_bytes).is_ok() {
                hasher.update(os_bytes);
            }
        }
    }
    #[cfg(windows)]
    {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        for round in 0..4u64 {
            let s = RandomState::new();
            let mut h = s.build_hasher();
            h.write_u64(round ^ seq);
            hasher.update(h.finish().to_le_bytes());
        }
    }
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("v2:{hex}").into_bytes()
}

fn derive_master_key(seed: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(seed);
    hasher.update(b"bob-runtime-file-vault-v1");
    let digest = hasher.finalize();
    let mut master_key = [0u8; 32];
    master_key.copy_from_slice(&digest[..32]);
    master_key
}

fn set_secure_file_permissions(path: &Path, is_dir: bool) -> Result<(), &'static str> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_dir { 0o700 } else { 0o600 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|_| "SECRET_PERMISSION_SET_FAILED")?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, is_dir);
    }
    Ok(())
}

fn replace_file_atomically(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new().write(true).open(tmp)?.sync_all()?;
    std::fs::rename(tmp, dest)
}

fn write_vault_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.write(true).create_new(true).open(path)?;
    set_secure_file_permissions(path, false).map_err(std::io::Error::other)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn publish_vault_file(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dest.with_added_extension("tmp");
    if tmp.try_exists()? {
        std::fs::remove_file(&tmp)?;
    }
    let result = write_vault_file(&tmp, bytes).and_then(|()| replace_file_atomically(&tmp, dest));
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

fn generation_sequence(name: &str) -> Option<u64> {
    let (sequence, nonce) = name.strip_prefix("gen-")?.split_once('-')?;
    if sequence.len() < 6 || nonce.is_empty() || !nonce.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    sequence.parse().ok()
}

pub struct FileVaultSecretStore {
    vault_dir: PathBuf,
    active_dir: PathBuf,
    master_key: [u8; 32],
}

impl FileVaultSecretStore {
    fn lock_vault(root: &Path) -> Result<std::fs::File, &'static str> {
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true)
            .open(root.join(".vault_lock")).map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
        file.lock().map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
        Ok(file)
    }

    fn resolve_active(root: &Path) -> Result<PathBuf, &'static str> {
        let mut has_pointer = false;
        for pointer in [".vault_active_gen", ".vault_prev_gen"] {
            let path = root.join(pointer);
            if !path.try_exists().map_err(|_| "SECRET_STORE_UNAVAILABLE")? {
                continue;
            }
            has_pointer = true;
            let Ok(raw) = std::fs::read_to_string(path) else { continue };
            let name = raw.trim();
            let dir = if name == "." && pointer == ".vault_prev_gen" {
                root.to_owned()
            } else if generation_sequence(name).is_some() {
                root.join(name)
            } else {
                continue;
            };
            if dir.symlink_metadata().is_ok_and(|meta| meta.is_dir())
                && dir.join(".vault_seed").symlink_metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
            {
                return Ok(dir);
            }
        }
        if has_pointer {
            return Err("SECRET_SEED_CORRUPT");
        }
        Ok(root.to_owned())
    }

    fn lock_current(&self) -> Result<std::fs::File, &'static str> {
        let lock = Self::lock_vault(&self.vault_dir)?;
        if Self::resolve_active(&self.vault_dir)? != self.active_dir {
            return Err("SECRET_STORE_STALE");
        }
        Ok(lock)
    }

    pub fn open(data_dir: &Path) -> Result<Self, &'static str> {
        let vault_dir = data_dir.join("vault");
        std::fs::create_dir_all(&vault_dir).map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
        set_secure_file_permissions(&vault_dir, true)?;
        let _lock = Self::lock_vault(&vault_dir)?;
        let _ = std::fs::remove_file(vault_dir.join(".vault_active_gen.tmp"));
        let active_dir = Self::resolve_active(&vault_dir)?;
        let seed_path = active_dir.join(".vault_seed");
        let backup = vault_dir.join(".vault_seed.bak");
        if active_dir == vault_dir && !seed_path.try_exists().map_err(|_| "SECRET_STORE_UNAVAILABLE")? {
            if backup.is_file() {
                std::fs::rename(backup, &seed_path).map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
            } else {
                for entry in std::fs::read_dir(&vault_dir).map_err(|_| "SECRET_STORE_UNAVAILABLE")? {
                    let entry = entry.map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
                    if entry.file_name().to_string_lossy().starts_with("gen-") || entry.path().extension().is_some_and(|ext| ext == "bin") {
                        return Err("SECRET_SEED_CORRUPT");
                    }
                }
                publish_vault_file(&seed_path, &generate_entropy_seed("master-seed"))
                    .map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
            }
        }
        let seed = std::fs::read(seed_path).map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
        if seed.is_empty() {
            return Err("SECRET_SEED_CORRUPT");
        }
        Ok(Self { vault_dir, active_dir, master_key: derive_master_key(&seed) })
    }

    fn slot_path(&self, slot: &str) -> PathBuf {
        let safe: String = slot
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.active_dir.join(format!("{safe}.bin"))
    }

    fn legacy_xor_transform(master_key: &[u8; 32], input: &[u8], slot: &str) -> Vec<u8> {
        let mut stream_hasher = Sha256::new();
        stream_hasher.update(master_key);
        stream_hasher.update(slot.as_bytes());
        let stream_key = stream_hasher.finalize();
        input
            .iter()
            .enumerate()
            .map(|(idx, b)| b ^ stream_key[idx % stream_key.len()])
            .collect()
    }

    fn v2_stream_transform(
        master_key: &[u8; 32],
        slot: &str,
        nonce: &str,
        input: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len());
        for (block_idx, chunk) in input.chunks(32).enumerate() {
            let mut h = Sha256::new();
            h.update(master_key);
            h.update(b":v2-stream:");
            h.update(slot.as_bytes());
            h.update(b":");
            h.update(nonce.as_bytes());
            h.update((block_idx as u64).to_le_bytes());
            let block_key = h.finalize();
            for (i, &b) in chunk.iter().enumerate() {
                out.push(b ^ block_key[i]);
            }
        }
        out
    }

    fn v2_mac_hex(master_key: &[u8; 32], slot: &str, nonce: &str, cipher_hex: &str) -> String {
        let mut h = Sha256::new();
        h.update(master_key);
        h.update(b":v2-mac:");
        h.update(slot.as_bytes());
        h.update(b":");
        h.update(nonce.as_bytes());
        h.update(b":");
        h.update(cipher_hex.as_bytes());
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    fn encode_v2_slot(master_key: &[u8; 32], slot: &str, plaintext: &[u8]) -> Vec<u8> {
        let nonce_seed = generate_entropy_seed(slot);
        let nonce_hex = String::from_utf8_lossy(&nonce_seed)
            .trim_start_matches("v2:")
            .chars()
            .take(32)
            .collect::<String>();
        let cipher = Self::v2_stream_transform(master_key, slot, &nonce_hex, plaintext);
        let cipher_hex: String = cipher.iter().map(|b| format!("{b:02x}")).collect();
        let mac_hex = Self::v2_mac_hex(master_key, slot, &nonce_hex, &cipher_hex);
        format!("v2:{nonce_hex}:{mac_hex}:{cipher_hex}").into_bytes()
    }

    fn decode_slot_bytes(
        master_key: &[u8; 32],
        slot: &str,
        encrypted: &[u8],
    ) -> Result<String, &'static str> {
        if encrypted.starts_with(b"v2:") {
            let text = std::str::from_utf8(encrypted).map_err(|_| "PROVIDER_KEY_CORRUPT")?;
            let parts: Vec<&str> = text.split(':').collect();
            if parts.len() != 4 || parts[0] != "v2" || parts[1].is_empty() || parts[3].is_empty() {
                return Err("PROVIDER_KEY_CORRUPT");
            }
            let nonce_hex = parts[1];
            let mac_hex = parts[2];
            let cipher_hex = parts[3];
            let expected_mac = Self::v2_mac_hex(master_key, slot, nonce_hex, cipher_hex);
            if mac_hex != expected_mac || cipher_hex.len() % 2 != 0 {
                return Err("PROVIDER_KEY_CORRUPT");
            }
            let mut cipher_bytes = Vec::with_capacity(cipher_hex.len() / 2);
            for idx in (0..cipher_hex.len()).step_by(2) {
                let b = u8::from_str_radix(&cipher_hex[idx..idx + 2], 16)
                    .map_err(|_| "PROVIDER_KEY_CORRUPT")?;
                cipher_bytes.push(b);
            }
            let plain = Self::v2_stream_transform(master_key, slot, nonce_hex, &cipher_bytes);
            let val = String::from_utf8(plain).map_err(|_| "PROVIDER_KEY_CORRUPT")?;
            if val.trim().is_empty() {
                return Err("PROVIDER_KEY_MISSING");
            }
            return Ok(val);
        }
        // Legacy v1 compatibility path: existing slots remain 100% readable
        let plain = Self::legacy_xor_transform(master_key, encrypted, slot);
        let value = String::from_utf8(plain).map_err(|_| "PROVIDER_KEY_CORRUPT")?;
        if value.trim().is_empty() || value.chars().any(|c| c == '\0') {
            return Err("PROVIDER_KEY_CORRUPT");
        }
        Ok(value)
    }

    /// Atomically rotate `.vault_seed` and re-encrypt all existing slots without losing any key.
    /// If any slot is corrupt before rotation, aborts cleanly without modifying the vault.
    pub fn rotate_master_seed(&mut self) -> Result<usize, &'static str> {
        self.rotate_master_seed_with_hook(#[cfg(test)] None)
    }

    fn rotate_master_seed_with_hook(
        &mut self,
        #[cfg(test)] before_verify: Option<fn(&Path) -> Result<(), &'static str>>,
    ) -> Result<usize, &'static str> {
        const WRITE: &str = "VAULT_ROTATION_WRITE_FAILED";
        const VERIFY: &str = "VAULT_ROTATION_VERIFICATION_FAILED";
        let _lock = self.lock_current()?;
        let mut decrypted_slots = Vec::new();
        for entry in std::fs::read_dir(&self.active_dir).map_err(|_| "SECRET_STORE_UNAVAILABLE")? {
            let entry = entry.map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("bin") {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or("VAULT_ROTATION_ABORTED_CORRUPT_SLOT")?
                .to_owned();
            let raw = std::fs::read(&path).map_err(|_| "VAULT_ROTATION_ABORTED_CORRUPT_SLOT")?;
            let plain = Self::decode_slot_bytes(&self.master_key, &stem, &raw)
                .map_err(|_| "VAULT_ROTATION_ABORTED_CORRUPT_SLOT")?;
            decrypted_slots.push((stem, plain));
        }

        let mut generations = Vec::new();
        let mut sequence = 0;
        for entry in std::fs::read_dir(&self.vault_dir).map_err(|_| WRITE)? {
            let entry = entry.map_err(|_| WRITE)?;
            if let Some(number) = generation_sequence(&entry.file_name().to_string_lossy()) {
                sequence = sequence.max(number);
                if entry.file_type().map_err(|_| WRITE)?.is_dir() {
                    generations.push(entry.path());
                }
            }
        }
        let sequence = sequence.checked_add(1).ok_or(WRITE)?;
        let nonce = generate_entropy_seed("generation");
        let name = format!("gen-{sequence:06}-{}", String::from_utf8_lossy(&nonce[3..19]));
        let next_dir = self.vault_dir.join(&name);
        std::fs::create_dir(&next_dir).map_err(|_| WRITE)?;
        let staged = (|| {
            set_secure_file_permissions(&next_dir, true).map_err(|_| WRITE)?;
            let seed = generate_entropy_seed("rotated-master-seed");
            let key = derive_master_key(&seed);
            let seed_path = next_dir.join(".vault_seed");
            write_vault_file(&seed_path, &seed).map_err(|_| WRITE)?;
            for (slot, plain) in &decrypted_slots {
                let encoded = Self::encode_v2_slot(&key, slot, plain.as_bytes());
                write_vault_file(&next_dir.join(format!("{slot}.bin")), &encoded).map_err(|_| WRITE)?;
            }
            #[cfg(test)]
            if let Some(hook) = before_verify {
                hook(&next_dir)?;
            }
            let verified = derive_master_key(&std::fs::read(seed_path).map_err(|_| VERIFY)?);
            if verified != key {
                return Err(VERIFY);
            }
            for (slot, plain) in &decrypted_slots {
                let raw = std::fs::read(next_dir.join(format!("{slot}.bin"))).map_err(|_| VERIFY)?;
                if !raw.starts_with(b"v2:") || Self::decode_slot_bytes(&verified, slot, &raw).as_ref() != Ok(plain) {
                    return Err(VERIFY);
                }
            }
            #[cfg(unix)]
            std::fs::File::open(&next_dir).and_then(|dir| dir.sync_all()).map_err(|_| WRITE)?;
            let previous = if self.active_dir == self.vault_dir {
                "."
            } else {
                self.active_dir.file_name().and_then(|name| name.to_str()).ok_or(WRITE)?
            };
            publish_vault_file(&self.vault_dir.join(".vault_prev_gen"), previous.as_bytes()).map_err(|_| WRITE)?;
            publish_vault_file(&self.vault_dir.join(".vault_active_gen"), name.as_bytes()).map_err(|_| WRITE)?;
            Ok(key)
        })();
        self.master_key = staged.inspect_err(|_| {
            let _ = std::fs::remove_dir_all(&next_dir);
        })?;
        let previous = std::mem::replace(&mut self.active_dir, next_dir);
        #[cfg(unix)]
        if std::fs::File::open(&self.vault_dir).and_then(|dir| dir.sync_all()).is_err() {
            return Ok(decrypted_slots.len());
        }
        for dir in generations {
            if dir != previous {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        Ok(decrypted_slots.len())
    }
}

impl SecretStore for FileVaultSecretStore {
    fn get(&self, slot: &str) -> Result<String, &'static str> {
        let path = self.slot_path(slot);
        let encrypted = std::fs::read(path).map_err(|_| "PROVIDER_KEY_MISSING")?;
        Self::decode_slot_bytes(&self.master_key, slot, &encrypted)
    }

    fn set(&self, slot: &str, secret: &str) -> Result<(), &'static str> {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            return self.clear(slot);
        }
        let path = self.slot_path(slot);
        let safe_slot = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(slot);
        let encoded = Self::encode_v2_slot(&self.master_key, safe_slot, trimmed.as_bytes());
        let _lock = self.lock_current()?;
        publish_vault_file(&path, &encoded).map_err(|_| "SECRET_SAVE_FAILED")
    }

    fn clear(&self, slot: &str) -> Result<(), &'static str> {
        let _lock = self.lock_current()?;
        let path = self.slot_path(slot);
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("SECRET_CLEAR_FAILED"),
        }
    }
}

pub fn provider_slot(provider_id: &str) -> String {
    format!("provider-key-{}", provider_id.trim())
}

pub fn remote_node_token_slot(node_id: &str) -> String {
    format!("remote-node-token-{}", node_id.trim())
}

pub struct ModelHubRuntime {
    pub data_dir: PathBuf,
    pub secrets: Box<dyn SecretStore>,
}

impl ModelHubRuntime {
    pub fn new(data_dir: PathBuf, secrets: Box<dyn SecretStore>) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        Self { data_dir, secrets }
    }

    pub fn with_file_vault(data_dir: PathBuf) -> Result<Self, &'static str> {
        let secrets = FileVaultSecretStore::open(&data_dir)?;
        Ok(Self::new(data_dir, Box::new(secrets)))
    }

    pub fn load_or_init_registry(&self) -> Value {
        let path = self.data_dir.join("model_providers.json");
        let default_val: Value = serde_json::from_str(EMBEDDED_MODEL_REGISTRY)
            .unwrap_or_else(|_| json!({ "$schema_version": 4, "providers": [] }));
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if val.get("providers").and_then(Value::as_array).is_some() {
                    return val;
                }
            }
        }
        let _ = std::fs::write(&path, EMBEDDED_MODEL_REGISTRY);
        default_val
    }

    pub fn save_registry(&self, registry: &Value) -> Result<(), &'static str> {
        let path = self.data_dir.join("model_providers.json");
        let tmp_path = self.data_dir.join("model_providers.json.tmp");
        let raw = serde_json::to_string_pretty(registry).map_err(|_| "REGISTRY_SAVE_FAILED")?;
        std::fs::write(&tmp_path, raw).map_err(|_| "REGISTRY_SAVE_FAILED")?;
        std::fs::rename(&tmp_path, &path).map_err(|_| {
            let _ = std::fs::remove_file(&tmp_path);
            "REGISTRY_SAVE_FAILED"
        })
    }

    pub fn sync_registry_from_curated_catalog(&self) -> bool {
        let mut hub = self.load_hub_state();
        let Some(catalog) = fetch_curated_catalog_for_hub(&hub) else {
            return false;
        };
        let mut registry = self.load_or_init_registry();
        let hub_changed = migrate_retired_alias_active_roles(&mut hub, &catalog);
        if hub_changed {
            let _ = self.save_hub_state(&hub);
        }
        let preserved = collect_preserved_model_ids(&hub);
        let reg_changed = if apply_curated_catalog_to_registry(&mut registry, &catalog, &preserved)
        {
            self.save_registry(&registry).is_ok()
        } else {
            false
        };
        reg_changed || hub_changed
    }

    pub fn load_hub_state(&self) -> Value {
        let path = self.data_dir.join("model_hub_state.json");
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                if val.is_object() {
                    return val;
                }
            }
        }
        let def = json!({
            "activeRoles": {
                "main": "deepseek::deepseek-flash",
                "flash": "deepseek::deepseek-flash"
            },
            "providerVariants": {},
            "customModels": [],
            "remoteNodes": [],
            "credentialTimestamps": {},
            "updatedAt": 0
        });
        let _ = self.save_hub_state(&def);
        def
    }

    pub fn save_hub_state(&self, hub: &Value) -> Result<(), &'static str> {
        let path = self.data_dir.join("model_hub_state.json");
        let raw = serde_json::to_string_pretty(hub).map_err(|_| "HUB_STATE_SAVE_FAILED")?;
        std::fs::write(path, raw).map_err(|_| "HUB_STATE_SAVE_FAILED")
    }

    pub fn build_snapshot_and_sync(&self, app: &mut LocalApp) -> Result<Value, &'static str> {
        let registry = self.load_or_init_registry();
        let mut hub_state = self.load_hub_state();
        let providers = registry
            .get("providers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut provider_keys = serde_json::Map::new();
        for prov in &providers {
            let pid = prov.get("id").and_then(Value::as_str).unwrap_or("");
            if pid.is_empty() || pid == "offline" {
                continue;
            }
            let slot = provider_slot(pid);
            let configured = self.secrets.has(&slot);
            provider_keys.insert(pid.to_owned(), json!(configured));
        }

        let mut tool_keys = serde_json::Map::new();
        for (short_id, env_id) in [("tavily", "TAVILY_API_KEY"), ("tinyfish", "TINYFISH_API_KEY")] {
            let configured = self.secrets.has(&provider_slot(short_id))
                || self.secrets.has(&provider_slot(env_id));
            tool_keys.insert(short_id.to_owned(), json!(configured));
            tool_keys.insert(env_id.to_owned(), json!(configured));
        }

        let mut pool = Vec::new();
        for prov in &providers {
            let pid = prov.get("id").and_then(Value::as_str).unwrap_or("");
            if pid.is_empty() || pid == "offline" {
                continue;
            }
            let pname = prov.get("name").and_then(Value::as_str).unwrap_or(pid);
            let models = prov
                .get("models")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for m in models {
                if m.get("visible").and_then(Value::as_bool) == Some(false) {
                    continue;
                }
                let mid = m.get("id").and_then(Value::as_str).unwrap_or("");
                if mid.is_empty() {
                    continue;
                }
                let mname = m.get("name").and_then(Value::as_str).unwrap_or(mid);
                let vision = m.get("vision").and_then(Value::as_bool).unwrap_or(false);
                let discovered = m.get("discovered").and_then(Value::as_bool).unwrap_or(false);
                let is_default = m.get("default").and_then(Value::as_bool).unwrap_or(false);
                pool.push(json!({
                    "id": format!("{pid}::{mid}"),
                    "provider": pid,
                    "providerName": pname,
                    "modelId": mid,
                    "displayName": mname,
                    "vision": vision,
                    "discovered": discovered,
                    "default": is_default,
                }));
            }
        }

        let custom_models = hub_state
            .get("customModels")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for cm in &custom_models {
            let cid = cm.get("id").and_then(Value::as_str).unwrap_or("");
            if cid.is_empty() {
                continue;
            }
            let slot = provider_slot(cid);
            let configured = self.secrets.has(&slot);
            provider_keys.insert(cid.to_owned(), json!(configured));
            let model_name = cm
                .get("modelName")
                .and_then(Value::as_str)
                .unwrap_or("custom-model");
            let display_name = cm.get("name").and_then(Value::as_str).unwrap_or(model_name);
            let vision = cm.get("vision").and_then(Value::as_bool).unwrap_or(false);
            pool.push(json!({
                "id": format!("{cid}::{model_name}"),
                "provider": cid,
                "providerName": display_name,
                "modelId": model_name,
                "displayName": display_name,
                "vision": vision,
                "custom": true,
            }));
        }

        let mut remote_nodes = hub_state
            .get("remoteNodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for node in &mut remote_nodes {
            if let Some(obj) = node.as_object_mut() {
                let nid = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let slot = remote_node_token_slot(&nid);
                let token_val = self.secrets.get(&slot).unwrap_or_default();
                obj.remove("token");
                let is_local = nid == "local";
                obj.insert("hasToken".to_owned(), json!(is_local || !token_val.trim().is_empty()));
            }
        }
        hub_state["remoteNodes"] = json!(remote_nodes);

        if !hub_state["activeRoles"].is_object() {
            hub_state["activeRoles"] = json!({});
        }
        let main_empty = hub_state
            .get("activeRoles")
            .and_then(|r| r.get("main"))
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if main_empty {
            let maker_val = hub_state["activeRoles"]
                .get("maker")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            if !maker_val.is_empty() {
                hub_state["activeRoles"]["main"] = json!(maker_val);
            } else {
                hub_state["activeRoles"]["main"] = json!("deepseek::deepseek-flash");
            }
        }
        let maker_empty = hub_state
            .get("activeRoles")
            .and_then(|r| r.get("maker"))
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if maker_empty {
            let main_val = hub_state["activeRoles"]
                .get("main")
                .and_then(Value::as_str)
                .unwrap_or("deepseek::deepseek-flash")
                .to_owned();
            hub_state["activeRoles"]["maker"] = json!(main_val);
        }

        let flash_empty = hub_state
            .get("activeRoles")
            .and_then(|r| r.get("flash"))
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if flash_empty {
            let clerk_val = hub_state["activeRoles"]
                .get("clerk")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            if !clerk_val.is_empty() {
                hub_state["activeRoles"]["flash"] = json!(clerk_val);
            } else {
                hub_state["activeRoles"]["flash"] = json!("deepseek::deepseek-flash");
            }
        }
        let clerk_empty = hub_state
            .get("activeRoles")
            .and_then(|r| r.get("clerk"))
            .and_then(Value::as_str)
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if clerk_empty {
            let flash_val = hub_state["activeRoles"]
                .get("flash")
                .and_then(Value::as_str)
                .unwrap_or("deepseek::deepseek-flash")
                .to_owned();
            hub_state["activeRoles"]["clerk"] = json!(flash_val);
        }

        let main_role = hub_state
            .get("activeRoles")
            .and_then(|r| r.get("main"))
            .and_then(Value::as_str)
            .unwrap_or("deepseek::deepseek-flash")
            .to_owned();
        let (active_pid, active_mid) = main_role
            .split_once("::")
            .unwrap_or(("deepseek", "deepseek-v4-flash"));

        let variants = hub_state
            .get("providerVariants")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let mut resolved_base_url = "https://api.deepseek.com/v1".to_owned();
        let mut resolved_protocol = "openai_compatible".to_owned();
        let mut resolved_label = active_pid.to_owned();
        let mut resolved_slot = provider_slot(active_pid);
        let mut key_present = false;

        if let Some(cm) = custom_models
            .iter()
            .find(|c| c.get("id").and_then(Value::as_str) == Some(active_pid))
        {
            resolved_base_url = cm
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or("https://api.openai.com/v1")
                .to_owned();
            resolved_label = cm
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(active_pid)
                .to_owned();
            resolved_protocol =
                infer_provider_protocol(active_pid, &resolved_base_url).to_owned();
            resolved_slot = provider_slot(active_pid);
            key_present = provider_keys
                .get(active_pid)
                .and_then(Value::as_bool)
                .unwrap_or(false);
        } else if let Some(prov) = providers
            .iter()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(active_pid))
        {
            resolved_base_url = resolve_provider_base_url(prov, &variants);
            resolved_label = prov
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(active_pid)
                .to_owned();
            resolved_protocol =
                infer_provider_protocol(active_pid, &resolved_base_url).to_owned();
            resolved_slot = provider_slot(active_pid);
            key_present = provider_keys
                .get(active_pid)
                .and_then(Value::as_bool)
                .unwrap_or(false);
        }

        if !key_present && self.secrets.has(DEFAULT_SLOT) {
            resolved_slot = DEFAULT_SLOT.to_owned();
            key_present = true;
        }

        let _ = app.upsert_direct_provider_profile(
            &DirectProviderProfileInput {
                id: "default".to_owned(),
                provider_kind: resolved_protocol,
                label: resolved_label,
                base_url: resolved_base_url,
                model_id: active_mid.to_owned(),
                api_key_slot: resolved_slot,
                api_key_configured: key_present,
                enabled: key_present,
            },
            now_millis(),
        );

        let pool_len = pool.len();
        let subscription_quotas = subscription_quota::read(&self.data_dir);
        Ok(json!({
            "registry": registry,
            "pool": pool,
            "totalAvailableCount": pool_len,
            "activeRoles": hub_state["activeRoles"],
            "providerKeys": provider_keys,
            "toolKeys": tool_keys,
            "providerVariants": hub_state["providerVariants"],
            "catalogSyncEnabled": hub_state.get("catalogSyncEnabled").and_then(Value::as_bool).unwrap_or(true),
            "customCatalogUrl": hub_state.get("customCatalogUrl").and_then(Value::as_str).unwrap_or(""),
            "customModels": custom_models,
            "remoteNodes": hub_state["remoteNodes"],
            "subscriptionQuotas": subscription_quotas,
        }))
    }

    pub fn set_provider_key(
        &self,
        app: &mut LocalApp,
        provider_id: &str,
        api_key: Option<&str>,
        clear_key: bool,
    ) -> Result<Value, &'static str> {
        let pid = provider_id.trim();
        if pid.is_empty() {
            return Err("PROVIDER_ID_REQUIRED");
        }
        let slot = provider_slot(pid);
        let alias_slot = match pid {
            "tavily" => Some(provider_slot("TAVILY_API_KEY")),
            "TAVILY_API_KEY" => Some(provider_slot("tavily")),
            "tinyfish" => Some(provider_slot("TINYFISH_API_KEY")),
            "TINYFISH_API_KEY" => Some(provider_slot("tinyfish")),
            _ => None,
        };
        if clear_key {
            self.secrets.clear(&slot)?;
            if let Some(ref a) = alias_slot {
                let _ = self.secrets.clear(a);
            }
        } else if let Some(raw) = api_key {
            if raw.trim().is_empty() {
                self.secrets.clear(&slot)?;
                if let Some(ref a) = alias_slot {
                    let _ = self.secrets.clear(a);
                }
            } else {
                self.secrets.set(&slot, raw.trim())?;
                if let Some(ref a) = alias_slot {
                    let _ = self.secrets.set(a, raw.trim());
                }
            }
        }
        let mut hub = self.load_hub_state();
        let stamp = now_millis();
        if !hub["credentialTimestamps"].is_object() {
            hub["credentialTimestamps"] = json!({});
        }
        hub["credentialTimestamps"][pid] = json!(stamp);
        hub["updatedAt"] = json!(stamp);
        self.save_hub_state(&hub)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn assign_role(
        &self,
        app: &mut LocalApp,
        role: &str,
        model_ref: &str,
    ) -> Result<Value, &'static str> {
        let mut hub = self.load_hub_state();
        if !hub["activeRoles"].is_object() {
            hub["activeRoles"] = json!({});
        }
        let mref = model_ref.trim();
        match role.trim() {
            "clerk" | "flash" => {
                hub["activeRoles"]["flash"] = json!(mref);
                hub["activeRoles"]["clerk"] = json!(mref);
            }
            "maker" | "main" => {
                hub["activeRoles"]["main"] = json!(mref);
                hub["activeRoles"]["maker"] = json!(mref);
            }
            other => {
                hub["activeRoles"][other] = json!(mref);
            }
        }
        hub["updatedAt"] = json!(now_millis());
        self.save_hub_state(&hub)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn has_any_provider_key(&self) -> bool {
        if self.secrets.has(DEFAULT_SLOT) {
            return true;
        }
        let registry = std::fs::read_to_string(self.data_dir.join("model_providers.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .filter(|val| val.get("providers").and_then(Value::as_array).is_some())
            .unwrap_or_else(|| {
                serde_json::from_str::<Value>(EMBEDDED_MODEL_REGISTRY)
                    .unwrap_or_else(|_| json!({ "$schema_version": 4, "providers": [] }))
            });
        if let Some(providers) = registry.get("providers").and_then(Value::as_array) {
            for prov in providers {
                let pid = prov.get("id").and_then(Value::as_str).unwrap_or("").trim();
                if pid.is_empty()
                    || pid == "offline"
                    || pid == "tavily"
                    || pid == "tinyfish"
                    || TOOL_KEY_IDS.contains(&pid)
                {
                    continue;
                }
                if self.secrets.has(&provider_slot(pid)) {
                    return true;
                }
            }
        }
        let hub_path = self.data_dir.join("model_hub_state.json");
        if hub_path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&hub_path) {
                if let Ok(hub) = serde_json::from_str::<Value>(&raw) {
                    if let Some(custom_models) = hub.get("customModels").and_then(Value::as_array) {
                        for cm in custom_models {
                            let cid = cm.get("id").and_then(Value::as_str).unwrap_or("").trim();
                            if !cid.is_empty() && self.secrets.has(&provider_slot(cid)) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }

    pub fn apply_provider_dual_preset(
        &self,
        app: &mut LocalApp,
        provider_id: &str,
        api_key: Option<&str>,
        clerk_override: Option<&str>,
        maker_override: Option<&str>,
    ) -> Result<Value, &'static str> {
        self.apply_provider_dual_preset_with_base_url(
            app,
            provider_id,
            api_key,
            None,
            clerk_override,
            maker_override,
        )
    }

    pub fn apply_provider_dual_preset_with_base_url(
        &self,
        app: &mut LocalApp,
        provider_id: &str,
        api_key: Option<&str>,
        base_url_override: Option<&str>,
        clerk_override: Option<&str>,
        maker_override: Option<&str>,
    ) -> Result<Value, &'static str> {
        let pid = provider_id.trim();
        if pid.is_empty() || pid == "offline" {
            return Err("PROVIDER_ID_REQUIRED");
        }

        let mut registry = self.load_or_init_registry();
        let mut hub = self.load_hub_state();

        let preset_opt = model_presets::find_dual_preset(pid);
        let custom_opt = hub
            .get("customModels")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|c| c.get("id").and_then(Value::as_str) == Some(pid))
                    .cloned()
            });
        let reg_prov_opt = registry
            .get("providers")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|p| p.get("id").and_then(Value::as_str) == Some(pid))
                    .cloned()
            });

        if preset_opt.is_none() && custom_opt.is_none() && reg_prov_opt.is_none() {
            return Err("UNKNOWN_PROVIDER");
        }

        let (default_clerk, default_maker) = if let Some(ref preset) = preset_opt {
            (preset.clerk_model.clone(), preset.maker_model.clone())
        } else if let Some(ref cm) = custom_opt {
            let m = cm
                .get("modelName")
                .and_then(Value::as_str)
                .unwrap_or("custom-model")
                .to_owned();
            (m.clone(), m)
        } else if let Some(ref prov) = reg_prov_opt {
            let models = prov
                .get("models")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let first = models
                .iter()
                .find(|m| m.get("default").and_then(Value::as_bool) == Some(true))
                .or_else(|| models.first())
                .and_then(|m| m.get("id").and_then(Value::as_str))
                .unwrap_or("")
                .to_owned();
            (first.clone(), first)
        } else {
            return Err("UNKNOWN_PROVIDER");
        };

        let clerk_model = clerk_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(default_clerk);
        let maker_model = maker_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(default_maker);

        if clerk_model.is_empty() || maker_model.is_empty() {
            return Err("MODEL_ID_REQUIRED");
        }

        let stamp = now_millis();
        if let Some(raw) = api_key {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                self.secrets.set(&provider_slot(pid), trimmed)?;
                if !hub["credentialTimestamps"].is_object() {
                    hub["credentialTimestamps"] = json!({});
                }
                hub["credentialTimestamps"][pid] = json!(stamp);
            }
        }

        // Ensure both clerk and maker models are marked visible in model_providers.json if present
        let mut registry_changed = false;
        let clean_base_override = base_url_override.map(str::trim).filter(|s| !s.is_empty());
        if let Some(providers) = registry.get_mut("providers").and_then(Value::as_array_mut) {
            if let Some(prov) = providers
                .iter_mut()
                .find(|p| p.get("id").and_then(Value::as_str) == Some(pid))
            {
                if let Some(override_url) = clean_base_override {
                    if prov.get("base_url").and_then(Value::as_str) != Some(override_url) {
                        prov["base_url"] = json!(override_url);
                        registry_changed = true;
                    }
                }
                if let Some(models) = prov.get_mut("models").and_then(Value::as_array_mut) {
                    for target_mid in [&clerk_model, &maker_model] {
                        if let Some(m) = models
                            .iter_mut()
                            .find(|m| m.get("id").and_then(Value::as_str) == Some(target_mid.as_str()))
                        {
                            if m.get("visible").and_then(Value::as_bool) != Some(true) {
                                m["visible"] = json!(true);
                                registry_changed = true;
                            }
                        }
                    }
                }
            }
        }
        if registry_changed {
            self.save_registry(&registry)?;
        }

        if !hub["activeRoles"].is_object() {
            hub["activeRoles"] = json!({});
        }
        let clerk_ref = format!("{pid}::{clerk_model}");
        let maker_ref = format!("{pid}::{maker_model}");
        hub["activeRoles"]["flash"] = json!(clerk_ref);
        hub["activeRoles"]["clerk"] = json!(clerk_ref);
        hub["activeRoles"]["main"] = json!(maker_ref);
        hub["activeRoles"]["maker"] = json!(maker_ref);
        hub["updatedAt"] = json!(stamp);
        self.save_hub_state(&hub)?;

        self.build_snapshot_and_sync(app)
    }

    pub fn set_provider_variant(
        &self,
        app: &mut LocalApp,
        provider_id: &str,
        variant: &str,
    ) -> Result<Value, &'static str> {
        let mut hub = self.load_hub_state();
        if !hub["providerVariants"].is_object() {
            hub["providerVariants"] = json!({});
        }
        hub["providerVariants"][provider_id.trim()] = json!(variant.trim());
        hub["updatedAt"] = json!(now_millis());
        self.save_hub_state(&hub)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn set_catalog_sync_settings(
        &self,
        app: &mut LocalApp,
        enabled: bool,
        custom_url: &str,
    ) -> Result<Value, &'static str> {
        let trimmed = custom_url.trim();
        if !trimmed.is_empty()
            && !trimmed.starts_with("https://")
            && !trimmed.starts_with("http://")
        {
            return Err("INVALID_CATALOG_URL");
        }
        let mut hub = self.load_hub_state();
        hub["catalogSyncEnabled"] = json!(enabled);
        hub["customCatalogUrl"] = json!(trimmed);
        hub["updatedAt"] = json!(now_millis());
        self.save_hub_state(&hub)?;
        if enabled {
            let _ = self.sync_registry_from_curated_catalog();
        }
        self.build_snapshot_and_sync(app)
    }

    pub fn save_custom_model(
        &self,
        app: &mut LocalApp,
        id: Option<String>,
        name: &str,
        model_name: &str,
        base_url: &str,
        api_key: Option<&str>,
        vision: bool,
    ) -> Result<Value, &'static str> {
        let mut hub = self.load_hub_state();
        let cid = id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("custom-{}", now_millis()));
        if let Some(raw) = api_key {
            if !raw.trim().is_empty() {
                self.secrets.set(&provider_slot(&cid), raw.trim())?;
            }
        }
        let mut list = hub
            .get("customModels")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let entry = json!({
            "id": cid,
            "name": name.trim(),
            "modelName": model_name.trim(),
            "baseUrl": base_url.trim(),
            "vision": vision
        });
        if let Some(existing) = list
            .iter_mut()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(&cid))
        {
            *existing = entry;
        } else {
            list.push(entry);
        }
        hub["customModels"] = json!(list);
        hub["updatedAt"] = json!(now_millis());
        self.save_hub_state(&hub)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn delete_custom_model(
        &self,
        app: &mut LocalApp,
        id: &str,
    ) -> Result<Value, &'static str> {
        let mut hub = self.load_hub_state();
        let _ = self.secrets.clear(&provider_slot(id));
        let mut list = hub
            .get("customModels")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        list.retain(|item| item.get("id").and_then(Value::as_str) != Some(id.trim()));
        hub["customModels"] = json!(list);
        hub["updatedAt"] = json!(now_millis());
        self.save_hub_state(&hub)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn dsh_client(&self, id: &str) -> Result<dsh_transport::DshClient, &'static str> {
        let hub=self.load_hub_state();
        let node=hub["remoteNodes"].as_array().and_then(|items|items.iter().find(|n|n["id"]==id && n["enabled"]==true)).ok_or("DSH_CONNECTION_NOT_FOUND")?;
        let url=node["url"].as_str().ok_or("DSH_ADDRESS_INVALID")?;
        // Optional operator-only candidate reference: one connection, no credential copying.
        let token=if std::env::var("BOB_DSH_CREDENTIAL_CONNECTION").ok().as_deref()==Some(id){
            let source=std::env::var_os("BOB_DSH_CREDENTIAL_SOURCE").ok_or("SECRET_STORE_UNAVAILABLE")?;
            let vault_dir=PathBuf::from(source).join("vault");
            let active_dir = FileVaultSecretStore::resolve_active(&vault_dir)?;
            let seed = std::fs::read(active_dir.join(".vault_seed")).map_err(|_| "SECRET_STORE_UNAVAILABLE")?;
            let master_key = derive_master_key(&seed);
            FileVaultSecretStore { vault_dir, active_dir, master_key }.get(&remote_node_token_slot(id)).ok()
        }else{self.secrets.get(&remote_node_token_slot(id)).ok()};
        let log_source=node["logPath"].as_str().map(PathBuf::from).or_else(||std::env::var_os("BOB_DSH_LOG_PATH").map(PathBuf::from));
        if token.is_none() && log_source.is_none() && dsh_transport::load_cached_cookie(&self.data_dir, url).is_none() {
            return Err("SECRET_NOT_CONFIGURED");
        }
        dsh_transport::DshClient::connect_or_recover(url, token.as_deref(), &self.data_dir, log_source.as_deref())
    }

    pub fn save_remote_node(
        &self,
        app: &mut LocalApp,
        id: Option<String>,
        name: &str,
        url: &str,
        token: Option<&str>,
        clear_token: bool,
        remark: Option<&str>,
        enabled: bool,
    ) -> Result<Value, &'static str> {
        self.save_remote_node_for_device(app, id, name, url, token, clear_token, remark, enabled, None)
    }

    pub fn save_remote_node_for_device(
        &self,
        app: &mut LocalApp,
        id: Option<String>,
        name: &str,
        url: &str,
        token: Option<&str>,
        clear_token: bool,
        remark: Option<&str>,
        enabled: bool,
        device_id: Option<&str>,
    ) -> Result<Value, &'static str> {
        let mut hub = self.load_hub_state();
        let old_nodes = hub.get("remoteNodes").and_then(Value::as_array);
        let same_address = old_nodes.and_then(|nodes| nodes.iter().find(|n| {
            n.get("baseUrl").or_else(|| n.get("url")).and_then(Value::as_str)
                .is_some_and(|u| u.trim().trim_end_matches('/') == url.trim().trim_end_matches('/'))
        })).and_then(|n| n["id"].as_str()).map(str::to_owned);
        let nid = id.filter(|s| !s.trim().is_empty()).or(same_address)
            .unwrap_or_else(|| format!("node-{}", now_millis()));
        let existing_device = old_nodes.and_then(|nodes| nodes.iter().find(|n| n["id"].as_str() == Some(&nid)))
            .and_then(|n| n["deviceId"].as_str());
        let resolved_device = device_id.filter(|s| !s.trim().is_empty())
            .or(existing_device).unwrap_or(&nid).trim().to_owned();
        let slot = remote_node_token_slot(&nid);
        if clear_token {
            let _ = self.secrets.clear(&slot);
        } else if let Some(tok) = token {
            if tok.trim().is_empty() {
                let _ = self.secrets.clear(&slot);
            } else {
                self.secrets.set(&slot, tok.trim())?;
            }
        }
        let mut list = hub
            .get("remoteNodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut entry = list.iter().find(|n| n["id"].as_str() == Some(&nid))
            .cloned().unwrap_or_else(|| json!({}));
        let saved_remark = remark.map(str::to_owned)
            .or_else(|| entry["remark"].as_str().map(str::to_owned)).unwrap_or_default();
        let update = json!({
            "id": nid,
            "deviceId": resolved_device,
            "name": name.trim(),
            "label": name.trim(),
            "url": url.trim(),
            "baseUrl": url.trim(),
            "remark": saved_remark.trim(),
            "enabled": enabled,
            "updatedAt": now_millis()
        });
        let fields = entry.as_object_mut().ok_or("INVALID_REMOTE_NODE")?;
        fields.remove("token");
        fields.remove("accessToken");
        fields.extend(update.as_object().unwrap().clone());
        if let Some(existing) = list
            .iter_mut()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(&nid))
        {
            *existing = entry;
        } else {
            list.push(entry);
        }
        hub["remoteNodes"] = json!(list);
        hub["updatedAt"] = json!(now_millis());
        self.save_hub_state(&hub)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn delete_remote_node(
        &self,
        app: &mut LocalApp,
        id: &str,
    ) -> Result<Value, &'static str> {
        let mut hub = self.load_hub_state();
        let _ = self.secrets.clear(&remote_node_token_slot(id));
        let mut list = hub
            .get("remoteNodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        list.retain(|item| item.get("id").and_then(Value::as_str) != Some(id.trim()));
        hub["remoteNodes"] = json!(list);
        hub["updatedAt"] = json!(now_millis());
        self.save_hub_state(&hub)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn set_model_visibility(
        &self,
        app: &mut LocalApp,
        provider_id: &str,
        model_id: &str,
        visible: bool,
    ) -> Result<Value, &'static str> {
        let mut registry = self.load_or_init_registry();
        if let Some(providers) = registry.get_mut("providers").and_then(Value::as_array_mut) {
            if let Some(prov) = providers
                .iter_mut()
                .find(|p| p.get("id").and_then(Value::as_str) == Some(provider_id.trim()))
            {
                if let Some(models) = prov.get_mut("models").and_then(Value::as_array_mut) {
                    if let Some(model) = models
                        .iter_mut()
                        .find(|m| m.get("id").and_then(Value::as_str) == Some(model_id.trim()))
                    {
                        model["visible"] = json!(visible);
                    }
                }
            }
        }
        self.save_registry(&registry)?;
        self.build_snapshot_and_sync(app)
    }

    pub fn invoke_direct_model(
        &self,
        profile: &DirectProviderProfile,
        history: &[DirectChatTurn],
        prompt: &str,
    ) -> Result<String, &'static str> {
        let api_key = self.secrets.get(&profile.api_key_slot)?;
        invoke_provider_http(profile, &api_key, history, prompt)
    }

    pub fn resolve_profile_for_model_ref(
        &self,
        model_ref: &str,
    ) -> Result<DirectProviderProfile, &'static str> {
        let (pid, mid) = model_ref.split_once("::").ok_or("INVALID_MODEL_REF")?;
        let registry = self.load_or_init_registry();
        let hub_state = self.load_hub_state();
        let providers = registry
            .get("providers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let custom_models = hub_state
            .get("customModels")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let variants = hub_state
            .get("providerVariants")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let mut resolved_base_url = "https://api.deepseek.com/v1".to_owned();
        let mut resolved_protocol = "openai_compatible".to_owned();
        let mut resolved_label = pid.to_owned();
        let mut resolved_slot = provider_slot(pid);
        let mut key_present = false;

        if let Some(cm) = custom_models
            .iter()
            .find(|c| c.get("id").and_then(Value::as_str) == Some(pid))
        {
            resolved_base_url = cm
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or("https://api.openai.com/v1")
                .to_owned();
            resolved_label = cm
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(pid)
                .to_owned();
            resolved_protocol =
                infer_provider_protocol(pid, &resolved_base_url).to_owned();
            resolved_slot = provider_slot(pid);
            key_present = self.secrets.has(&resolved_slot);
        } else if let Some(prov) = providers
            .iter()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(pid))
        {
            resolved_base_url = resolve_provider_base_url(prov, &variants);
            resolved_label = prov
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(pid)
                .to_owned();
            resolved_protocol =
                infer_provider_protocol(pid, &resolved_base_url).to_owned();
            resolved_slot = provider_slot(pid);
            key_present = self.secrets.has(&resolved_slot);
        }

        if !key_present && self.secrets.has(DEFAULT_SLOT) {
            resolved_slot = DEFAULT_SLOT.to_owned();
            key_present = true;
        }

        if !key_present {
            return Err("PROVIDER_KEY_NOT_CONFIGURED");
        }

        Ok(DirectProviderProfile {
            id: format!("role-{pid}-{mid}"),
            provider_kind: resolved_protocol,
            label: resolved_label,
            base_url: resolved_base_url,
            model_id: mid.to_owned(),
            api_key_slot: resolved_slot,
            api_key_configured: true,
            enabled: true,
            last_check_status: "ok".to_owned(),
            last_check_reason: String::new(),
            last_checked_at: Some(now_millis()),
            updated_at: now_millis(),
        })
    }

    pub fn resolve_role_profile(&self, role: &str) -> Result<DirectProviderProfile, &'static str> {
        let hub = self.load_hub_state();
        let active_roles = &hub["activeRoles"];
        let pick_non_empty = |keys: &[&str]| -> Option<String> {
            for k in keys {
                if let Some(s) = active_roles.get(*k).and_then(Value::as_str) {
                    let t = s.trim();
                    if !t.is_empty() {
                        return Some(t.to_owned());
                    }
                }
            }
            None
        };

        let model_ref = match role.trim() {
            "clerk" => pick_non_empty(&["clerk", "flash", "main", "maker"]),
            "flash" => pick_non_empty(&["flash", "clerk", "main", "maker"]),
            "maker" => pick_non_empty(&["maker", "main"]),
            "main" => pick_non_empty(&["main", "maker"]),
            other => pick_non_empty(&[other, "main", "maker"]),
        }
        .unwrap_or_else(|| "deepseek::deepseek-flash".to_owned());

        self.resolve_profile_for_model_ref(&model_ref)
    }

    pub fn resolve_role_profile_with_key(
        &self,
        role: &str,
    ) -> Result<(DirectProviderProfile, String), &'static str> {
        let profile = self.resolve_role_profile(role)?;
        let api_key = self.secrets.get(&profile.api_key_slot)?;
        Ok((profile, api_key))
    }

    pub fn try_load_knowledge_feed() -> Option<Value> {
        let mut candidates = Vec::new();
        if let Ok(dir) = std::env::var("BOB_CLOUD_SYNC_DIR") {
            candidates.push(PathBuf::from(&dir).join("registry").join("models.json"));
            candidates.push(PathBuf::from(&dir).join("models.json"));
            candidates.push(PathBuf::from(&dir).join("registry").join("unified_model_registry.json"));
        }
        if let Ok(ws) = std::env::var("GEMINI_WORKSPACE") {
            candidates.push(PathBuf::from(&ws).join("cloud_sync").join("registry").join("models.json"));
            candidates.push(PathBuf::from(&ws).join("cloud_sync").join("registry").join("unified_model_registry.json"));
        }
        if let Ok(home) = std::env::var("HOME") {
            let ref_dir = PathBuf::from(&home)
                .join("common")
                .join("knowledge")
                .join("skills")
                .join("model-registry")
                .join("references");
            candidates.push(ref_dir.join("models.json"));
            candidates.push(ref_dir.join("unified_model_registry.json"));
        }
        candidates.push(PathBuf::from("cloud_sync/registry/models.json"));
        candidates.push(PathBuf::from("../cloud_sync/registry/models.json"));
        candidates.push(PathBuf::from("../../cloud_sync/registry/models.json"));
        candidates.push(PathBuf::from("cloud_sync/registry/unified_model_registry.json"));

        for p in candidates {
            if p.is_file() {
                if let Ok(content) = std::fs::read_to_string(&p) {
                    if let Ok(val) = serde_json::from_str::<Value>(&content) {
                        return Some(val);
                    }
                }
            }
        }
        None
    }

    pub fn get_tool_secret(&self, short_id: &str, env_id: &str) -> Option<String> {
        self.secrets
            .get(&provider_slot(short_id))
            .or_else(|_| self.secrets.get(&provider_slot(env_id)))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }

    pub fn discover_and_curate_models_io(
        &self,
        target_provider_id: Option<&str>,
    ) -> Result<(), &'static str> {
        let mut registry = self.load_or_init_registry();
        let mut hub = self.load_hub_state();
        let variants = hub
            .get("providerVariants")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let feed_opt = Self::try_load_knowledge_feed();

        let mut any_updated = false;
        let mut hub_updated = false;
        let catalog_opt = fetch_curated_catalog_for_hub(&hub);
        if let Some(ref catalog) = catalog_opt {
            if migrate_retired_alias_active_roles(&mut hub, catalog) {
                hub_updated = true;
            }
        }
        let preserved_ids = collect_preserved_model_ids(&hub);
        if let Some(ref catalog) = catalog_opt {
            if apply_curated_catalog_to_registry(&mut registry, catalog, &preserved_ids) {
                any_updated = true;
            }
        }
        let mut targets = Vec::new();
        if let Some(providers) = registry.get("providers").and_then(Value::as_array) {
            for p in providers {
                let pid = p.get("id").and_then(Value::as_str).unwrap_or("");
                if pid.is_empty() || pid == "offline" || pid == "vertex_ai" {
                    continue;
                }
                if let Some(target) = target_provider_id {
                    if pid != target {
                        continue;
                    }
                }
                let slot = provider_slot(pid);
                let api_key = self.secrets.get(&slot).unwrap_or_default().trim().to_owned();
                let base_url = resolve_provider_base_url(p, &variants);
                let existing_ids: Vec<String> = p
                    .get("models")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                targets.push((pid.to_owned(), base_url, api_key, existing_ids));
            }
        }

        // Parallelize per-provider live /models probes (6s timeout per provider) so total
        // runtime is bounded by a single network RTT instead of N sequential timeouts.
        let probe_results: Vec<Vec<String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = targets
                .iter()
                .map(|(pid, base_url, api_key, _)| {
                    let catalog_ref = catalog_opt.as_ref();
                    let preserved_ref = &preserved_ids;
                    scope.spawn(move || -> Vec<String> {
                        let mut live_ids = Vec::new();
                        if api_key.is_empty() || base_url.is_empty() {
                            return live_ids;
                        }
                        let cat_curated_ids = catalog_ref
                            .map(|c| curated_model_ids_for_provider(c, pid))
                            .unwrap_or_default();
                        let base_trimmed = base_url.trim_end_matches('/');
                        let auth_header = format!("Bearer {api_key}");
                        let (models_url, headers): (String, Vec<(&str, &str)>) = if pid == "gemini"
                            || base_trimmed.contains("generativelanguage.googleapis.com")
                        {
                            let native_base = base_trimmed.strip_suffix("/openai").unwrap_or(base_trimmed);
                            (
                                format!("{native_base}/models?pageSize=1000&key={api_key}"),
                                vec![("Accept", "application/json")],
                            )
                        } else if pid == "anthropic" || base_trimmed.contains("api.anthropic.com") {
                            let url = if base_trimmed.ends_with("/v1") {
                                format!("{base_trimmed}/models")
                            } else {
                                format!("{base_trimmed}/v1/models")
                            };
                            (
                                url,
                                vec![
                                    ("x-api-key", api_key.as_str()),
                                    ("anthropic-version", "2023-06-01"),
                                    ("Accept", "application/json"),
                                ],
                            )
                        } else {
                            let url = if base_trimmed.ends_with("/v1")
                                || base_trimmed.contains("/compatible-mode/")
                                || base_trimmed.contains("/api/v3")
                            {
                                format!("{base_trimmed}/models")
                            } else {
                                format!("{base_trimmed}/v1/models")
                            };
                            (
                                url,
                                vec![
                                    ("Authorization", auth_header.as_str()),
                                    ("Accept", "application/json"),
                                ],
                            )
                        };

                        if let Ok(body) = get_url_curl_with_timeout(&models_url, &headers, 6) {
                            if let Ok(parsed) = serde_json::from_str::<Value>(&body) {
                                let items = parsed
                                    .get("data")
                                    .and_then(Value::as_array)
                                    .or_else(|| parsed.get("models").and_then(Value::as_array));
                                if let Some(remote_list) = items {
                                    for rm in remote_list {
                                        let raw_id = rm
                                            .get("id")
                                            .or_else(|| rm.get("name"))
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .trim();
                                        if raw_id.is_empty() || !is_chat_model_id(raw_id) {
                                            continue;
                                        }
                                        let clean = if pid == "gemini" {
                                            raw_id.strip_prefix("models/").unwrap_or(raw_id)
                                        } else {
                                            raw_id
                                        };
                                        if is_deprecated_or_bloat_model(
                                            pid,
                                            clean,
                                            catalog_ref,
                                            &cat_curated_ids,
                                        ) && !is_model_preserved(pid, clean, preserved_ref)
                                        {
                                            continue;
                                        }
                                        if !live_ids.iter().any(|x| x == clean) {
                                            live_ids.push(clean.to_owned());
                                        }
                                    }
                                }
                            }
                        }
                        live_ids
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_default())
                .collect()
        });

        for ((pid, _base_url, api_key, existing_ids), live_ids) in
            targets.into_iter().zip(probe_results.into_iter())
        {
            let cat_curated_ids = catalog_opt
                .as_ref()
                .map(|c| curated_model_ids_for_provider(c, &pid))
                .unwrap_or_default();
            let mut candidate_ids: Vec<String> = live_ids.clone();

            // Merge with existing catalog models & optional knowledge feed, excluding deprecated/bloat models
            for eid in &existing_ids {
                if is_chat_model_id(eid)
                    && (!is_deprecated_or_bloat_model(&pid, eid, catalog_opt.as_ref(), &cat_curated_ids)
                        || is_model_preserved(&pid, eid, &preserved_ids))
                    && !candidate_ids.iter().any(|x| x == eid)
                {
                    candidate_ids.push(eid.clone());
                }
            }
            if let Some(ref feed) = feed_opt {
                let feed_key = if pid == "gemini" { "google" } else { pid.as_str() };
                if let Some(feed_models) = feed.get(feed_key).and_then(|fp| fp.get("models")).and_then(Value::as_object) {
                    for mid in feed_models.keys() {
                        if !is_deprecated_or_bloat_model(&pid, mid, catalog_opt.as_ref(), &cat_curated_ids)
                            && !candidate_ids.iter().any(|x| x == mid)
                        {
                            candidate_ids.push(mid.clone());
                        }
                    }
                }
            }

            if candidate_ids.is_empty() {
                continue;
            }

            let should_scout = !api_key.is_empty() || target_provider_id == Some(pid.as_str());
            if !should_scout {
                continue;
            }

            let chosen_flash = pick_best_tier_model(&candidate_ids, true, None);
            let chosen_main =
                pick_best_tier_model(&candidate_ids, false, chosen_flash.as_deref());

            if chosen_main.is_none() && chosen_flash.is_none() {
                continue;
            }

            let merge_pool: Vec<String> = if live_ids.is_empty() {
                candidate_ids.clone()
            } else {
                live_ids.clone()
            };
            if merge_curated_live_provider_models(
                &mut registry,
                &pid,
                &merge_pool,
                chosen_main.as_deref(),
                chosen_flash.as_deref(),
                catalog_opt.as_ref(),
                &preserved_ids,
            ) {
                any_updated = true;
            }

            // If activeRoles currently uses this provider, upgrade to the newly curated main/flash
            if hub["activeRoles"].is_object() {
                let current_main = hub["activeRoles"].get("main").and_then(Value::as_str).unwrap_or("");
                if current_main.starts_with(&format!("{pid}::")) {
                    if let Some(ref cm) = chosen_main {
                        hub["activeRoles"]["main"] = json!(format!("{pid}::{cm}"));
                        hub_updated = true;
                    }
                }
                let current_flash = hub["activeRoles"].get("flash").and_then(Value::as_str).unwrap_or("");
                if current_flash.starts_with(&format!("{pid}::")) {
                    if let Some(ref cf) = chosen_flash {
                        hub["activeRoles"]["flash"] = json!(format!("{pid}::{cf}"));
                        hub_updated = true;
                    }
                }
            }
        }

        if any_updated {
            let _ = self.save_registry(&registry);
        }
        if hub_updated {
            let _ = self.save_hub_state(&hub);
        }
        Ok(())
    }

    pub fn discover_and_curate_models(
        &self,
        app: &mut LocalApp,
        target_provider_id: Option<&str>,
    ) -> Result<Value, &'static str> {
        self.discover_and_curate_models_io(target_provider_id)?;
        self.build_snapshot_and_sync(app)
    }
}

fn extract_model_version_score(id: &str) -> i64 {
    let lower = id.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut best: i64 = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let token = &lower[i..j];
            let mut next_i = j;
            if !token.starts_with('0') && token.len() <= 2 {
                if let Ok(major) = token.parse::<i64>() {
                    if (1..=20).contains(&major) {
                        let mut minor: i64 = 0;
                        if j + 1 < bytes.len() && (bytes[j] == b'.' || bytes[j] == b'-') && bytes[j + 1].is_ascii_digit() {
                            let mut k = j + 1;
                            while k < bytes.len() && bytes[k].is_ascii_digit() {
                                k += 1;
                            }
                            let minor_tok = &lower[j + 1..k];
                            if !minor_tok.starts_with('0') && minor_tok.len() <= 2 {
                                if let Ok(m) = minor_tok.parse::<i64>() {
                                    minor = m;
                                    next_i = k;
                                }
                            }
                        }
                        best = best.max(major * 100 + minor);
                    }
                }
            }
            i = next_i;
        } else {
            i += 1;
        }
    }
    best
}

pub fn latest_generation_live_ids(_pid: &str, live_ids: &[String]) -> Vec<String> {
    if live_ids.is_empty() {
        return Vec::new();
    }
    let filtered: Vec<&String> = live_ids
        .iter()
        .filter(|id| {
            let l = id.to_ascii_lowercase();
            !l.contains("transcribe")
                && !l.contains("robotics")
                && !l.contains("computer-use")
                && !l.contains("live")
                && !l.contains("lyria")
                && !l.contains("veo")
                && !l.contains("gemma")
                && !l.contains("deep-research")
                && !l.contains("-healthcare")
                && !l.contains("nano-banana")
                && !l.contains("gemini-decision")
                && !l.ends_with("-latest")
        })
        .collect();
    let max_major = filtered
        .iter()
        .map(|id| extract_model_version_score(id) / 100)
        .max()
        .unwrap_or(0);
    if max_major == 0 {
        return filtered.into_iter().take(6).cloned().collect();
    }
    filtered
        .into_iter()
        .filter(|id| {
            let score = extract_model_version_score(id);
            score == 0 || (score / 100) >= max_major
        })
        .take(16)
        .cloned()
        .collect()
}

fn extract_snapshot_date_score(id: &str) -> i64 {
    let bytes = id.as_bytes();
    let mut best: i64 = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let tok = &id[i..j];
            if tok.len() == 4 {
                if let Ok(val) = tok.parse::<i64>() {
                    let mm = val / 100;
                    let dd = val % 100;
                    if (25..=35).contains(&mm) && (1..=12).contains(&dd) {
                        // YYMM snapshot (e.g. 2602 -> 20260200)
                        best = best.max((2000 + mm) * 10000 + dd * 100);
                    } else if (1..=12).contains(&mm) && (1..=31).contains(&dd) {
                        // MMDD snapshot (e.g. 1214 > 1017 -> 20261214)
                        best = best.max(20260000 + val);
                    }
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    best
}

pub fn merge_curated_live_provider_models(
    registry: &mut Value,
    pid: &str,
    raw_live_ids: &[String],
    chosen_main: Option<&str>,
    chosen_flash: Option<&str>,
    catalog_opt: Option<&Value>,
    preserved_ids: &[String],
) -> bool {
    let cat_curated_ids = catalog_opt
        .map(|c| curated_model_ids_for_provider(c, pid))
        .unwrap_or_default();
    let mut clean_pool: Vec<String> = Vec::new();
    for raw in raw_live_ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !is_chat_model_id(trimmed) {
            continue;
        }
        let clean = normalize_model_id_for_provider(pid, trimmed);
        if is_deprecated_or_bloat_model(pid, &clean, catalog_opt, &cat_curated_ids)
            && !is_model_preserved(pid, &clean, preserved_ids)
        {
            continue;
        }
        if !clean_pool.iter().any(|x| x == &clean) {
            clean_pool.push(clean);
        }
    }
    let live_latest_ids: Vec<String> = latest_generation_live_ids(pid, &clean_pool)
        .into_iter()
        .filter(|id| !is_deprecated_or_bloat_model(pid, id, catalog_opt, &cat_curated_ids))
        .take(if pid == "openrouter" { 12 } else { 8 })
        .collect();
    let searchable_pool_cap = if pid == "openrouter" { 60 } else { 40 };

    let Some(providers) = registry.get_mut("providers").and_then(Value::as_array_mut) else {
        return false;
    };
    let Some(prov) = providers
        .iter_mut()
        .find(|p| p.get("id").and_then(Value::as_str) == Some(pid))
    else {
        return false;
    };
    let Some(models) = prov.get_mut("models").and_then(Value::as_array_mut) else {
        return false;
    };
    let before = models.clone();
    let main_clean = chosen_main.map(|s| normalize_model_id_for_provider(pid, s));
    let flash_clean = chosen_flash.map(|s| normalize_model_id_for_provider(pid, s));

    if !cat_curated_ids.is_empty() {
        let mut kept: Vec<Value> = Vec::new();
        let mut kept_non_preserved = 0usize;
        let vendor_cap = if pid == "openrouter" {
            usize::MAX
        } else {
            cat_curated_ids.len().max(4) + 4
        };

        for m in models.iter() {
            let mid = m.get("id").and_then(Value::as_str).unwrap_or("");
            let clean_mid = normalize_model_id_for_provider(pid, mid);
            let in_curated = cat_curated_ids
                .iter()
                .any(|c| normalize_model_id_for_provider(pid, c) == clean_mid);
            let is_pres = is_model_preserved(pid, mid, preserved_ids);
            let is_live_match = live_latest_ids.iter().any(|id| id == &clean_mid);
            if in_curated
                || (is_live_match
                    && !is_deprecated_or_bloat_model(pid, &clean_mid, catalog_opt, &cat_curated_ids))
            {
                if kept_non_preserved < vendor_cap {
                    let mut item = m.clone();
                    item["id"] = json!(clean_mid);
                    item["visible"] = json!(true);
                    kept.push(item);
                    kept_non_preserved += 1;
                }
            } else if is_pres {
                kept.push(m.clone());
            }
        }
        for lid in &live_latest_ids {
            if kept_non_preserved >= vendor_cap {
                break;
            }
            if !kept.iter().any(|m| {
                normalize_model_id_for_provider(pid, m.get("id").and_then(Value::as_str).unwrap_or(""))
                    == *lid
            }) {
                kept.push(json!({
                    "id": lid,
                    "name": lid,
                    "visible": true,
                    "vision": true,
                    "discovered": true,
                    "default": main_clean.as_deref() == Some(lid.as_str()),
                    "pricing": { "input": 0.0, "output": 0.0 }
                }));
                kept_non_preserved += 1;
            }
        }
        for cid in &clean_pool {
            if kept.len() >= searchable_pool_cap {
                break;
            }
            if !kept.iter().any(|m| {
                normalize_model_id_for_provider(pid, m.get("id").and_then(Value::as_str).unwrap_or(""))
                    == *cid
            }) {
                kept.push(json!({
                    "id": cid,
                    "name": cid,
                    "visible": false,
                    "vision": true,
                    "discovered": true,
                    "default": false,
                    "pricing": { "input": 0.0, "output": 0.0 }
                }));
            }
        }
        *models = kept;
    } else {
        for sel_id in main_clean
            .iter()
            .chain(flash_clean.iter())
            .chain(live_latest_ids.iter())
        {
            if !models.iter().any(|m| {
                normalize_model_id_for_provider(pid, m.get("id").and_then(Value::as_str).unwrap_or(""))
                    == *sel_id
            }) {
                models.insert(
                    0,
                    json!({
                        "id": sel_id,
                        "name": sel_id,
                        "visible": true,
                        "vision": true,
                        "discovered": true,
                        "default": main_clean.as_deref() == Some(sel_id.as_str()),
                        "pricing": { "input": 0.0, "output": 0.0 }
                    }),
                );
            }
        }
        models.retain(|m| {
            let mid = m.get("id").and_then(Value::as_str).unwrap_or("");
            let clean_mid = normalize_model_id_for_provider(pid, mid);
            !is_deprecated_or_bloat_model(pid, &clean_mid, catalog_opt, &cat_curated_ids)
                || is_model_preserved(pid, mid, preserved_ids)
        });
        for m in models.iter_mut() {
            let mid = m.get("id").and_then(Value::as_str).unwrap_or("");
            let clean_mid = normalize_model_id_for_provider(pid, mid);
            m["id"] = json!(clean_mid);
            let is_curated = main_clean.as_deref() == Some(clean_mid.as_str())
                || flash_clean.as_deref() == Some(clean_mid.as_str())
                || live_latest_ids.iter().any(|id| id == &clean_mid);
            m["visible"] = json!(is_curated);
            if is_curated {
                m["vision"] = json!(true);
            }
        }
        for cid in &clean_pool {
            if models.len() >= searchable_pool_cap {
                break;
            }
            if !models.iter().any(|m| {
                normalize_model_id_for_provider(pid, m.get("id").and_then(Value::as_str).unwrap_or(""))
                    == *cid
            }) {
                models.push(json!({
                    "id": cid,
                    "name": cid,
                    "visible": false,
                    "vision": true,
                    "discovered": true,
                    "default": false,
                    "pricing": { "input": 0.0, "output": 0.0 }
                }));
            }
        }
        if !models
            .iter()
            .any(|m| m.get("visible").and_then(Value::as_bool) == Some(true))
        {
            for m in models.iter_mut().take(3) {
                m["visible"] = json!(true);
            }
        }
    }
    *models != before
}

fn pick_best_tier_model(candidates: &[String], want_flash: bool, exclude: Option<&str>) -> Option<String> {
    let mut best: Option<(i64, String)> = None;
    for id in candidates {
        if Some(id.as_str()) == exclude {
            continue;
        }
        let l = id.to_ascii_lowercase();
        let is_flash_like = l.contains("flash") || l.contains("mini") || l.contains("haiku") || l.contains("lite");
        let is_main_like = l.contains("pro") || l.contains("max") || l.contains("sonnet") || l.contains("opus") || l.contains("plus") || l == "gpt-4o" || l.contains("ultra") || l.contains("carbon") || l.contains("astra");
        let mut score: i64 = 0;
        if want_flash {
            if is_flash_like { score += 10000; }
        } else if is_main_like && !is_flash_like {
            score += 10000;
        }
        score += extract_model_version_score(id) * 1000;
        score += extract_snapshot_date_score(id) / 1000;
        if l.contains("lite") && want_flash {
            score -= 50; // Prefer standard flash over flash-lite
        }
        if best.as_ref().map_or(true, |(b_score, _)| score > *b_score) {
            best = Some((score, id.clone()));
        }
    }
    best.map(|(_, id)| id)
}

#[allow(dead_code)]
fn query_tavily_search(api_key: &str, query: &str) -> Option<String> {
    let body = json!({
        "api_key": api_key,
        "query": query,
        "search_depth": "basic",
        "include_answer": true,
        "max_results": 4
    })
    .to_string();
    let raw = post_https_curl("https://api.tavily.com/search", "openai_compatible", api_key, &body).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let mut summary = String::new();
    if let Some(ans) = val.get("answer").and_then(Value::as_str) {
        if !ans.trim().is_empty() {
            summary.push_str(ans.trim());
            summary.push('\n');
        }
    }
    if let Some(results) = val.get("results").and_then(Value::as_array) {
        for r in results.iter().take(4) {
            let title = r.get("title").and_then(Value::as_str).unwrap_or("");
            let content = r.get("content").and_then(Value::as_str).unwrap_or("");
            if !title.is_empty() || !content.is_empty() {
                summary.push_str(&format!("- {title}: {content}\n"));
            }
        }
    }
    if summary.trim().is_empty() {
        None
    } else {
        Some(summary)
    }
}

pub fn is_chat_model_id(raw_id: &str) -> bool {
    let lower = raw_id.to_ascii_lowercase();
    !lower.contains("embedding")
        && !lower.contains("tts")
        && !lower.contains("whisper")
        && !lower.contains("audio")
        && !lower.contains("dall-e")
        && !lower.contains("realtime")
        && !lower.contains("moderation")
}

const CURATED_CATALOG_LOCAL_URL: &str = "http://127.0.0.1:3080/api/models/catalog";
pub const CURATED_CATALOG_PUBLIC_URL: &str = "https://bob.bobbik.org/catalog/models.json";
pub const CURATED_CATALOG_FALLBACK_URL: &str =
    "https://raw.githubusercontent.com/bobbik1984/bob-agent/main/catalog/models.json";
const CATALOG_PROVIDER_IDS: [&str; 11] = [
    "openai",
    "google",
    "anthropic",
    "deepseek",
    "qwen",
    "zhipu",
    "kimi",
    "minimax",
    "doubao",
    "xai",
    "openrouter",
];

fn catalog_to_registry_provider_id(cat_pid: &str) -> Option<&'static str> {
    match cat_pid.trim() {
        "google" => Some("gemini"),
        "openai" => Some("openai"),
        "deepseek" => Some("deepseek"),
        "anthropic" => Some("anthropic"),
        "qwen" => Some("qwen"),
        "zhipu" => Some("zhipu"),
        "kimi" => Some("kimi"),
        "minimax" => Some("minimax"),
        "doubao" => Some("doubao"),
        "xai" => Some("xai"),
        "openrouter" => Some("openrouter"),
        _ => None,
    }
}

fn registry_to_catalog_provider_id(reg_pid: &str) -> Option<&'static str> {
    match reg_pid.trim() {
        "gemini" => Some("google"),
        "openai" => Some("openai"),
        "deepseek" => Some("deepseek"),
        "anthropic" => Some("anthropic"),
        "qwen" => Some("qwen"),
        "zhipu" => Some("zhipu"),
        "kimi" => Some("kimi"),
        "minimax" => Some("minimax"),
        "doubao" => Some("doubao"),
        "xai" => Some("xai"),
        "openrouter" => Some("openrouter"),
        _ => None,
    }
}

pub fn normalize_model_id_for_provider(reg_pid: &str, mid: &str) -> String {
    let trimmed = mid.trim();
    if reg_pid == "gemini" {
        trimmed.strip_prefix("models/").unwrap_or(trimmed).to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn migrate_retired_alias_active_roles(hub: &mut Value, catalog: &Value) -> bool {
    let Some(roles_obj) = hub.get_mut("activeRoles").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut updates: Vec<(String, String)> = Vec::new();
    for (role, val) in roles_obj.iter() {
        let Some(spec) = val.as_str().map(str::trim) else {
            continue;
        };
        let Some((pid_raw, mid_raw)) = spec.split_once("::") else {
            continue;
        };
        let reg_pid = pid_raw.trim();
        let raw_mid = mid_raw.trim();
        let lower_raw = raw_mid.to_ascii_lowercase();
        let is_retired_alias = lower_raw.ends_with("-latest")
            || lower_raw.starts_with("models/")
            || lower_raw == "deepseek-v4.1-flash-1017";
        if !is_retired_alias {
            continue;
        }
        let Some(cat_pid) = registry_to_catalog_provider_id(reg_pid) else {
            continue;
        };
        let clean_mid = normalize_model_id_for_provider(reg_pid, raw_mid);
        let Some(newer) = catalog_replaces_target(catalog, cat_pid, &clean_mid) else {
            continue;
        };
        let curated_ids = curated_model_ids_for_provider(catalog, reg_pid);
        if curated_ids.iter().any(|id| id == &newer) {
            let next_spec = format!("{reg_pid}::{newer}");
            if next_spec != spec {
                updates.push((role.clone(), next_spec));
            }
        }
    }
    if updates.is_empty() {
        return false;
    }
    for (role, next_spec) in updates {
        roles_obj.insert(role, json!(next_spec));
    }
    true
}

pub fn collect_preserved_model_ids(hub: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(roles) = hub.get("activeRoles").and_then(Value::as_object) {
        for v in roles.values() {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                if !out.iter().any(|x| x == s) {
                    out.push(s.to_owned());
                }
            }
        }
    }
    if let Some(customs) = hub.get("customModels").and_then(Value::as_array) {
        for cm in customs {
            let cid = cm.get("id").and_then(Value::as_str).unwrap_or("").trim();
            let mid = cm.get("modelName").and_then(Value::as_str).unwrap_or("").trim();
            if !mid.is_empty() {
                let entry = if !cid.is_empty() {
                    format!("{cid}::{mid}")
                } else {
                    mid.to_owned()
                };
                if !out.iter().any(|x| x == &entry) {
                    out.push(entry);
                }
            }
        }
    }
    out
}

fn is_model_preserved(reg_pid: &str, mid: &str, preserved_ids: &[String]) -> bool {
    let clean_mid = normalize_model_id_for_provider(reg_pid, mid);
    if clean_mid.is_empty() {
        return false;
    }
    for item in preserved_ids {
        let trimmed = item.trim();
        if let Some((p_pid, p_mid)) = trimmed.split_once("::") {
            if p_pid.trim() == reg_pid
                && normalize_model_id_for_provider(reg_pid, p_mid) == clean_mid
            {
                return true;
            }
        } else if normalize_model_id_for_provider(reg_pid, trimmed) == clean_mid {
            return true;
        }
    }
    false
}

fn catalog_replaces_target(catalog: &Value, cat_pid: &str, mid: &str) -> Option<String> {
    let replaces = catalog.get("replaces").and_then(Value::as_object)?;
    let stripped = mid.trim().strip_prefix("models/").unwrap_or(mid.trim());
    let prefixed = format!("{cat_pid}/{stripped}");
    for key in [mid.trim(), stripped, prefixed.as_str()] {
        if let Some(target) = replaces.get(key).and_then(Value::as_str) {
            if !target.trim().is_empty() {
                return Some(target.trim().to_owned());
            }
        }
    }
    let lower_stripped = stripped.to_ascii_lowercase();
    let lower_prefixed = prefixed.to_ascii_lowercase();
    for (k, v) in replaces {
        let kl = k.to_ascii_lowercase();
        if kl == lower_stripped || kl == lower_prefixed {
            if let Some(target) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                return Some(target.to_owned());
            }
        }
    }
    None
}

pub fn curated_model_ids_for_provider(catalog: &Value, reg_pid: &str) -> Vec<String> {
    let Some(cat_pid) = registry_to_catalog_provider_id(reg_pid) else {
        return Vec::new();
    };
    catalog
        .get("providers")
        .and_then(|p| p.get(cat_pid))
        .and_then(|p| p.get("models"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn is_deprecated_or_bloat_model(
    reg_pid: &str,
    mid: &str,
    catalog: Option<&Value>,
    cat_curated_ids: &[String],
) -> bool {
    let clean = normalize_model_id_for_provider(reg_pid, mid);
    if clean.is_empty() {
        return true;
    }
    if cat_curated_ids
        .iter()
        .any(|c| normalize_model_id_for_provider(reg_pid, c) == clean)
    {
        return false;
    }
    if let Some(cat) = catalog {
        let cat_pid = registry_to_catalog_provider_id(reg_pid).unwrap_or(reg_pid);
        if catalog_replaces_target(cat, cat_pid, &clean).is_some() {
            return true;
        }
    }
    if !is_chat_model_id(&clean) {
        return true;
    }
    let l = clean.to_ascii_lowercase();
    l.contains("preview")
        || l.ends_with("-latest")
        || l.contains("-healthcare")
        || l.contains("nano-banana")
        || l.contains("-live")
        || l.contains("gemini-decision")
        || l.contains("happyhorse")
        || l.contains("-image")
        || l.contains("video")
        || l.contains("-i2v")
        || l.contains("-r2v")
        || l.contains("-t2v")
        || l.contains("transcribe")
        || l.contains("robotics")
        || l.contains("computer-use")
        || l.contains("deep-research")
        || l.contains("veo")
        || l.contains("lyria")
        || l.contains("gemma")
        || l.contains("omni")
        || l.starts_with("gpt-3.5")
        || l.starts_with("gpt-4")
        || l.starts_with("gpt-5")
        || l.starts_with("gpt-6-")
        || l == "gpt-6.2-astra"
        || l == "astra-6"
        || l == "chat-latest"
        || l.starts_with("o1")
        || l.starts_with("o3")
        || l.starts_with("o4")
        || l.starts_with("chatgpt-")
        || l.starts_with("gemini-1.")
        || l.starts_with("gemini-2.")
        || l.starts_with("gemini-3.")
        || l == "gemini-pro"
        || l == "gemini-pro-vision"
        || l == "gemini-4-argon"
        || l.starts_with("qwen2")
        || l.starts_with("qwen3.5")
        || l.starts_with("qwen3.6")
        || l.starts_with("qwen3.7")
        || l == "qwen3.8-max"
        || l == "qwen3.8-27b"
        || l == "qwen3-coder-next"
        || l.starts_with("glm-4")
        || l == "glm-5"
        || l == "glm-5-turbo"
        || l == "glm-5v-turbo"
        || l == "glm-5.1"
        || l == "glm-5.3"
        || l.starts_with("kimi-k2")
        || l == "kimi-k3"
        || l == "kimi-k3.1"
        || l.starts_with("moonshot-v1")
        || l.starts_with("minimax-m2")
        || l == "minimax-m3"
        || l.starts_with("abab")
        || l.starts_with("doubao-seed-1")
        || l.starts_with("doubao-seed-2-0-code")
        || l.starts_with("doubao-seed-2-0-lite")
        || l.starts_with("doubao-seed-2-0-mini")
        || l.starts_with("claude-3")
        || l.starts_with("claude-sonnet-4")
        || l.starts_with("claude-opus-4")
        || l.starts_with("claude-haiku-4")
        || l.starts_with("claude-fable")
        || l == "claude-opus-5"
        || l == "claude-sonnet-5"
        || l.starts_with("grok-2")
        || l.starts_with("grok-3")
        || l.starts_with("grok-4.3")
        || l.starts_with("grok-4.5")
        || l.starts_with("grok-4.6")
        || l.starts_with("grok-build")
}

fn get_url_curl_with_timeout(
    url: &str,
    headers: &[(&str, &str)],
    timeout_secs: u64,
) -> Result<String, &'static str> {
    let trimmed = url.trim();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err("PROVIDER_INVALID_URL");
    }
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut cmd = std::process::Command::new(curl_bin);
    let max_time = timeout_secs.max(1).to_string();
    let connect_timeout = timeout_secs.clamp(1, 2).to_string();
    cmd.args([
        "-fsS",
        "--connect-timeout",
        &connect_timeout,
        "--max-time",
        &max_time,
        "--noproxy",
        "127.0.0.1,localhost",
        "-X",
        "GET",
        trimmed,
    ]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    let output = cmd.output().map_err(|_| "PROVIDER_UNREACHABLE")?;
    if !output.status.success() {
        return Err("PROVIDER_UNREACHABLE");
    }
    String::from_utf8(output.stdout).map_err(|_| "PROVIDER_INVALID_RESPONSE")
}

fn project_knowledge_feed_to_catalog(feed: &Value) -> Option<Value> {
    if feed.get("providers").and_then(Value::as_object).is_some() {
        return Some(feed.clone());
    }
    let feed_obj = feed.as_object()?;
    let mut replaces = serde_json::Map::new();
    let mut providers = serde_json::Map::new();

    for cat_pid in CATALOG_PROVIDER_IDS {
        let Some(pobj) = feed_obj.get(cat_pid).and_then(Value::as_object) else {
            continue;
        };
        let models_obj = pobj.get("models").and_then(Value::as_object);
        if let Some(m_map) = models_obj {
            for (mid, minfo) in m_map {
                if let Some(target) = minfo.get("replaced_by").and_then(Value::as_str) {
                    let t = target.trim();
                    if !t.is_empty() {
                        replaces.insert(mid.clone(), json!(t));
                    }
                }
            }
        }

        let mut selected_ids: Vec<(String, &'static str)> = Vec::new();
        if let Some(curated) = pobj.get("curated_active").and_then(Value::as_object) {
            for tier_key in ["flagship", "pro", "flash"] {
                if let Some(mid) = curated.get(tier_key).and_then(Value::as_str).map(str::trim) {
                    if !mid.is_empty() && !selected_ids.iter().any(|(id, _)| id == mid) {
                        selected_ids.push((mid.to_owned(), tier_key));
                    }
                }
            }
        }
        if selected_ids.is_empty() {
            if let Some(m_map) = models_obj {
                for (mid, minfo) in m_map {
                    if selected_ids.len() >= 3 {
                        break;
                    }
                    let status = minfo.get("status").and_then(Value::as_str).unwrap_or("");
                    if status == "deprecated" || !is_chat_model_id(mid) {
                        continue;
                    }
                    selected_ids.push((mid.clone(), "curated"));
                }
            }
        }
        if selected_ids.is_empty() {
            continue;
        }

        let mut model_entries = Vec::new();
        for (mid, fallback_tier) in &selected_ids {
            let minfo = models_obj.and_then(|m| m.get(mid));
            let label = minfo
                .and_then(|m| m.get("display_name").or_else(|| m.get("label")))
                .and_then(Value::as_str)
                .unwrap_or(mid.as_str());
            let tier = minfo
                .and_then(|m| m.get("tier"))
                .and_then(Value::as_str)
                .unwrap_or(*fallback_tier);
            let input_usd = minfo
                .and_then(|m| m.get("input_usd").and_then(Value::as_f64))
                .or_else(|| {
                    minfo
                        .and_then(|m| m.get("input_price_cny_per_1m").and_then(Value::as_f64))
                        .map(|c| (c / 7.2 * 1000.0).round() / 1000.0)
                })
                .unwrap_or(0.0);
            let output_usd = minfo
                .and_then(|m| m.get("output_usd").and_then(Value::as_f64))
                .or_else(|| {
                    minfo
                        .and_then(|m| m.get("output_price_cny_per_1m").and_then(Value::as_f64))
                        .map(|c| (c / 7.2 * 1000.0).round() / 1000.0)
                })
                .unwrap_or(0.0);
            let mut entry = json!({
                "id": mid,
                "label": label,
                "tier": tier,
                "input_usd": input_usd,
                "output_usd": output_usd,
            });
            if let Some(cw) = minfo.and_then(|m| m.get("context_window")).and_then(Value::as_u64) {
                entry["context_window"] = json!(cw);
            }
            if let Some(mt) = minfo
                .and_then(|m| m.get("max_output_tokens").or_else(|| m.get("max_tokens")))
                .and_then(Value::as_u64)
            {
                entry["max_tokens"] = json!(mt);
            }
            if let Some(caps) = minfo.and_then(|m| m.get("capabilities")).and_then(Value::as_array) {
                entry["capabilities"] = Value::Array(caps.clone());
            }
            model_entries.push(entry);
        }

        let default_model = pobj
            .get("curated_active")
            .and_then(|c| c.get("flash").or_else(|| c.get("pro")))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| selected_ids[0].0.clone());
        let base_url = pobj
            .get("api_base_openai_compat")
            .or_else(|| pobj.get("api_base"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end_matches('/')
            .to_owned();
        let name = pobj
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or(cat_pid);

        providers.insert(
            cat_pid.to_owned(),
            json!({
                "id": cat_pid,
                "name": name,
                "base_url": base_url,
                "default_model": default_model,
                "models": model_entries,
            }),
        );
    }

    if providers.is_empty() {
        return None;
    }
    let verified_date = feed_obj
        .get("_last_global_verified")
        .and_then(Value::as_str)
        .unwrap_or("2026-12-12");
    Some(json!({
        "schema_version": "1.0.0",
        "verified_date": verified_date,
        "replaces": replaces,
        "providers": providers,
    }))
}

pub fn resolve_catalog_urls_for_hub(hub_state: &Value, include_local: bool) -> Vec<String> {
    if !hub_state
        .get("catalogSyncEnabled")
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        return Vec::new();
    }
    if let Some(custom) = hub_state
        .get("customCatalogUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
    {
        return vec![custom.to_owned()];
    }
    let mut urls = Vec::new();
    if let Ok(env_url) = std::env::var("BOB_MODEL_CATALOG_URL") {
        let trimmed = env_url.trim();
        if matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "off" | "none" | "disabled"
        ) {
            return Vec::new();
        }
        if !trimmed.is_empty() {
            urls.push(trimmed.to_owned());
        }
    }
    let defaults: &[&str] = if include_local {
        &[
            CURATED_CATALOG_LOCAL_URL,
            CURATED_CATALOG_PUBLIC_URL,
            CURATED_CATALOG_FALLBACK_URL,
        ]
    } else {
        &[CURATED_CATALOG_PUBLIC_URL, CURATED_CATALOG_FALLBACK_URL]
    };
    for fallback in defaults {
        if !urls.iter().any(|u| u == fallback) {
            urls.push((*fallback).to_owned());
        }
    }
    urls
}

pub fn fetch_curated_catalog_for_hub(hub_state: &Value) -> Option<Value> {
    let enabled = hub_state
        .get("catalogSyncEnabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !enabled {
        return None;
    }
    let urls = resolve_catalog_urls_for_hub(hub_state, true);
    for url in urls {
        if let Ok(body) = get_url_curl_with_timeout(&url, &[("Accept", "application/json")], 5) {
            if let Ok(val) = serde_json::from_str::<Value>(&body) {
                if val.get("providers").and_then(Value::as_object).is_some() {
                    return Some(val);
                }
            }
        }
    }
    ModelHubRuntime::try_load_knowledge_feed()
        .and_then(|feed| project_knowledge_feed_to_catalog(&feed))
}

pub fn fetch_curated_catalog() -> Option<Value> {
    fetch_curated_catalog_for_hub(&json!({}))
}

pub fn apply_curated_catalog_to_registry(
    registry: &mut Value,
    catalog: &Value,
    preserved_ids: &[String],
) -> bool {
    let Some(cat_providers) = catalog.get("providers").and_then(Value::as_object) else {
        return false;
    };
    let before = registry.clone();
    if !registry.is_object() {
        *registry = json!({ "$schema_version": 4, "providers": [] });
    }
    if !registry["providers"].is_array() {
        registry["providers"] = json!([]);
    }

    for (cat_pid, cat_prov) in cat_providers {
        let Some(reg_pid) = catalog_to_registry_provider_id(cat_pid) else {
            continue;
        };
        let Some(cat_models) = cat_prov.get("models").and_then(Value::as_array) else {
            continue;
        };
        let default_model = cat_prov
            .get("default_model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut curated_models: Vec<Value> = Vec::with_capacity(cat_models.len());
        for (idx, cm) in cat_models.iter().enumerate() {
            let Some(mid) = cm.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let label = cm
                .get("label")
                .or_else(|| cm.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(mid);
            let tier = cm.get("tier").and_then(Value::as_str).unwrap_or("");
            let input_usd = cm
                .get("input_usd")
                .or_else(|| cm.get("input_price_usd_per_1m"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let output_usd = cm
                .get("output_usd")
                .or_else(|| cm.get("output_price_usd_per_1m"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let has_vision = cm
                .get("capabilities")
                .and_then(Value::as_array)
                .map(|caps| caps.iter().any(|c| c.as_str() == Some("vision")))
                .unwrap_or(false);
            let is_default = default_model.map_or(idx == 0, |dm| dm == mid);

            let is_cn_cny_provider = matches!(
                reg_pid,
                "deepseek" | "qwen" | "zhipu" | "kimi" | "minimax" | "doubao"
            );
            let (pricing_in, pricing_out) = if is_cn_cny_provider {
                (
                    (input_usd * 7.2 * 100.0).round() / 100.0,
                    (output_usd * 7.2 * 100.0).round() / 100.0,
                )
            } else {
                (input_usd, output_usd)
            };

            let mut entry = json!({
                "id": mid,
                "name": label,
                "label": label,
                "tier": tier,
                "visible": true,
                "vision": has_vision,
                "default": is_default,
                "pricing": { "input": pricing_in, "output": pricing_out },
                "input_price_usd_per_1m": input_usd,
                "output_price_usd_per_1m": output_usd,
            });
            if let Some(cw) = cm.get("context_window").and_then(Value::as_u64) {
                entry["context_window"] = json!(cw);
            }
            if let Some(mt) = cm.get("max_tokens").and_then(Value::as_u64) {
                entry["max_tokens"] = json!(mt);
            }
            curated_models.push(entry);
        }
        if curated_models.is_empty() {
            continue;
        }

        let catalog_base_url = if reg_pid == "deepseek" {
            cat_prov
                .get("openai_base_url")
                .and_then(Value::as_str)
                .unwrap_or("https://api.deepseek.com")
        } else {
            cat_prov
                .get("openai_base_url")
                .or_else(|| cat_prov.get("base_url"))
                .and_then(Value::as_str)
                .unwrap_or("")
        }
        .trim()
        .to_owned();

        let providers_arr = registry["providers"].as_array_mut().unwrap();
        if let Some(existing_prov) = providers_arr
            .iter_mut()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(reg_pid))
        {
            if let Some(existing_models) = existing_prov.get("models").and_then(Value::as_array) {
                for em in existing_models {
                    let em_id = em.get("id").and_then(Value::as_str).unwrap_or("").trim();
                    if em_id.is_empty() {
                        continue;
                    }
                    let clean_em_id = normalize_model_id_for_provider(reg_pid, em_id);
                    let already_curated = curated_models.iter().any(|cm| {
                        let cid = cm.get("id").and_then(Value::as_str).unwrap_or("");
                        normalize_model_id_for_provider(reg_pid, cid) == clean_em_id
                    });
                    if !already_curated && is_model_preserved(reg_pid, em_id, preserved_ids) {
                        let mut preserved_entry = em.clone();
                        if let Some(newer) = catalog_replaces_target(catalog, cat_pid, em_id) {
                            preserved_entry["replaced_by"] = json!(newer);
                        }
                        curated_models.push(preserved_entry);
                    }
                }
            }
            existing_prov["models"] = Value::Array(curated_models);
            if let Some(dm) = default_model {
                existing_prov["default_model"] = json!(dm);
            }
            let current_base = existing_prov
                .get("base_url")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if (current_base.is_empty()
                || (current_base.starts_with("http://") && catalog_base_url.starts_with("https://")))
                && !catalog_base_url.is_empty()
            {
                existing_prov["base_url"] = json!(catalog_base_url);
            }
        } else {
            let pname = cat_prov
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(reg_pid);
            let mut new_prov = json!({
                "id": reg_pid,
                "name": pname,
                "base_url": catalog_base_url,
                "supports_model_list": true,
                "models": curated_models,
            });
            if let Some(dm) = default_model {
                new_prov["default_model"] = json!(dm);
            }
            providers_arr.push(new_prov);
        }
    }

    if let Some(verified) = catalog
        .get("verified_date")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        registry["last_updated"] = json!(verified);
    }

    *registry != before
}

pub fn merge_registry_with_embedded_defaults(mut disk_val: Value, embedded_val: &Value) -> Value {
    let Some(emb_providers) = embedded_val.get("providers").and_then(Value::as_array) else {
        return disk_val;
    };
    let Some(disk_providers) = disk_val.get_mut("providers").and_then(Value::as_array_mut) else {
        return embedded_val.clone();
    };
    for emb_p in emb_providers {
        let Some(pid) = emb_p.get("id").and_then(Value::as_str) else {
            continue;
        };
        if let Some(disk_p) = disk_providers
            .iter_mut()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(pid))
        {
            if let (Some(emb_models), Some(disk_models)) = (
                emb_p.get("models").and_then(Value::as_array),
                disk_p.get_mut("models").and_then(Value::as_array_mut),
            ) {
                let mut merged_models = Vec::new();
                for em in emb_models {
                    if let Some(em_id) = em.get("id").and_then(Value::as_str) {
                        if let Some(existing) = disk_models
                            .iter()
                            .find(|dm| dm.get("id").and_then(Value::as_str) == Some(em_id))
                        {
                            let mut updated = existing.clone();
                            if let Some(name) = em.get("name") {
                                updated["name"] = name.clone();
                            }
                            if em.get("default").and_then(Value::as_bool) == Some(true) {
                                updated["default"] = json!(true);
                                updated["visible"] = json!(true);
                            } else if let Some(obj) = updated.as_object_mut() {
                                obj.remove("default");
                            }
                            if em.get("visible").and_then(Value::as_bool) == Some(true) {
                                updated["visible"] = json!(true);
                            }
                            merged_models.push(updated);
                        } else {
                            merged_models.push(em.clone());
                        }
                    }
                }
                for dm in disk_models.iter() {
                    if let Some(dm_id) = dm.get("id").and_then(Value::as_str) {
                        let dm_lower = dm_id.to_ascii_lowercase();
                        if is_deprecated_or_bloat_model(pid, dm_id, None, &[])
                            || dm_id.starts_with("models/")
                            || dm_lower.contains("2.5")
                        {
                            continue;
                        }
                        if !merged_models
                            .iter()
                            .any(|m| m.get("id").and_then(Value::as_str) == Some(dm_id))
                        {
                            let mut extra = dm.clone();
                            if let Some(obj) = extra.as_object_mut() {
                                obj.remove("default");
                                obj.insert("visible".to_owned(), json!(false));
                            }
                            merged_models.push(extra);
                        }
                    }
                }
                disk_p["models"] = json!(merged_models);
            }
        } else {
            disk_providers.push(emb_p.clone());
        }
    }
    disk_val["$schema_version"] = embedded_val
        .get("$schema_version")
        .cloned()
        .unwrap_or_else(|| json!(5));
    disk_val["last_updated"] = embedded_val
        .get("last_updated")
        .cloned()
        .unwrap_or_else(|| json!("2026-12-18"));
    disk_val
}

fn registry_has_model(reg: &Value, pid: &str, mid: &str) -> bool {
    let clean_target = normalize_model_id_for_provider(pid, mid);
    if clean_target.is_empty() {
        return false;
    }
    reg.get("providers")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find(|p| p.get("id").and_then(Value::as_str) == Some(pid)))
        .and_then(|p| p.get("models").and_then(Value::as_array))
        .is_some_and(|models| {
            models.iter().any(|m| {
                m.get("id").and_then(Value::as_str).is_some_and(|id| {
                    id == mid || normalize_model_id_for_provider(pid, id) == clean_target
                })
            })
        })
}

fn fallback_model_for_provider(reg: &Value, pid: &str) -> Option<String> {
    let prov = reg
        .get("providers")
        .and_then(Value::as_array)?
        .iter()
        .find(|p| p.get("id").and_then(Value::as_str) == Some(pid))?;
    let models = prov.get("models").and_then(Value::as_array)?;
    if let Some(dm) = prov
        .get("default_model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if models
            .iter()
            .any(|m| m.get("id").and_then(Value::as_str) == Some(dm))
        {
            return Some(dm.to_owned());
        }
    }
    models
        .iter()
        .find(|m| m.get("visible").and_then(Value::as_bool) != Some(false))
        .or_else(|| models.first())
        .and_then(|m| m.get("id").and_then(Value::as_str))
        .map(str::to_owned)
}

fn is_retired_model_ref(mid: &str) -> bool {
    let trimmed = mid.trim();
    let lower = trimmed.to_ascii_lowercase();
    trimmed.starts_with("models/")
        || lower.ends_with("-latest")
        || lower.contains("2.5")
        || lower == "deepseek-v4.1-flash-1017"
}

fn write_json_atomic(path: &Path, value: &Value) -> bool {
    let Ok(raw) = serde_json::to_string_pretty(value) else {
        return false;
    };
    let tmp_path = path.with_extension("json.tmp");
    if std::fs::write(&tmp_path, raw).is_err() {
        return false;
    }
    if std::fs::rename(&tmp_path, path).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    true
}

pub fn apply_authoritative_registry_mirror(
    data_dir: &Path,
    remote_reg: &Value,
    remote_active_roles: Option<&Value>,
) -> bool {
    if !remote_reg
        .get("providers")
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty())
    {
        return false;
    }
    if !write_json_atomic(&data_dir.join("model_providers.json"), remote_reg) {
        return false;
    }
    let hub_path = data_dir.join("model_hub_state.json");
    let mut hub = std::fs::read_to_string(&hub_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            json!({
                "activeRoles": {
                    "main": "deepseek::deepseek-flash",
                    "flash": "deepseek::deepseek-flash"
                },
                "providerVariants": {},
                "customModels": [],
                "remoteNodes": [],
                "credentialTimestamps": {},
                "updatedAt": 0
            })
        });
    let mut hub_changed = false;
    if let Some(roles_obj) = hub.get_mut("activeRoles").and_then(Value::as_object_mut) {
        let remote_roles_obj = remote_active_roles.and_then(Value::as_object);
        for role in ["main", "flash", "clerk", "vision"] {
            let Some(cur_spec) = roles_obj
                .get(role)
                .and_then(Value::as_str)
                .map(str::trim)
                .map(str::to_owned)
            else {
                continue;
            };
            let Some((pid, mid)) = cur_spec.split_once("::") else {
                continue;
            };
            let pid = pid.trim();
            let mid = mid.trim();
            if !is_retired_model_ref(mid) && registry_has_model(remote_reg, pid, mid) {
                continue;
            }
            let mut replacement: Option<String> = None;
            if let Some(r_obj) = remote_roles_obj {
                let candidate_key = if r_obj.contains_key(role) {
                    Some(role)
                } else if role == "clerk" && r_obj.contains_key("flash") {
                    Some("flash")
                } else if role == "flash" && r_obj.contains_key("clerk") {
                    Some("clerk")
                } else {
                    None
                };
                if let Some(ck) = candidate_key {
                    if let Some(r_spec) = r_obj.get(ck).and_then(Value::as_str).map(str::trim) {
                        if let Some((r_pid, r_mid)) = r_spec.split_once("::") {
                            if !is_retired_model_ref(r_mid)
                                && registry_has_model(remote_reg, r_pid.trim(), r_mid.trim())
                            {
                                replacement = Some(format!("{}::{}", r_pid.trim(), r_mid.trim()));
                            }
                        }
                    }
                }
            }
            if replacement.is_none() {
                if let Some(fallback_mid) = fallback_model_for_provider(remote_reg, pid) {
                    replacement = Some(format!("{pid}::{fallback_mid}"));
                }
            }
            if let Some(next_spec) = replacement {
                if next_spec != cur_spec {
                    roles_obj.insert(role.to_owned(), json!(next_spec));
                    hub_changed = true;
                }
            }
        }
    }
    if hub_changed || !hub_path.exists() {
        let _ = write_json_atomic(&hub_path, &hub);
    }
    true
}

#[allow(dead_code)]
fn get_https_curl(
    url: &str,
    headers: &[(&str, &str)],
) -> Result<String, &'static str> {
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut cmd = std::process::Command::new(curl_bin);
    cmd.args(["-sS", "--max-time", "15", "-X", "GET", url]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    let output = cmd.output().map_err(|_| "PROVIDER_UNREACHABLE")?;
    if !output.status.success() {
        return Err("PROVIDER_UNREACHABLE");
    }
    String::from_utf8(output.stdout).map_err(|_| "PROVIDER_INVALID_RESPONSE")
}

pub fn infer_provider_protocol(provider_id: &str, base_url: &str) -> &'static str {
    let pid = provider_id.trim().to_ascii_lowercase();
    let url = base_url.trim().to_ascii_lowercase();
    if pid == "anthropic" || url.contains("api.anthropic.com") {
        "anthropic_messages"
    } else if (pid == "gemini" || url.contains("generativelanguage.googleapis.com"))
        && !url.contains("/openai")
    {
        "gemini_generate_content"
    } else {
        "openai_compatible"
    }
}

pub fn resolve_provider_base_url(provider: &Value, variants: &Value) -> String {
    let pid = provider.get("id").and_then(Value::as_str).unwrap_or("");
    let default_url = provider
        .get("base_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let selected_variant = variants
        .get(pid)
        .and_then(Value::as_str)
        .unwrap_or("default");
    if selected_variant != "default" {
        if let Some(variant_url) = provider
            .get("base_url_variants")
            .and_then(|v| v.get(selected_variant))
            .and_then(Value::as_str)
        {
            if !variant_url.trim().is_empty() {
                return variant_url.to_owned();
            }
        }
    }
    default_url
}

pub fn invoke_provider_http(
    profile: &DirectProviderProfile,
    api_key: &str,
    history: &[DirectChatTurn],
    prompt: &str,
) -> Result<String, &'static str> {
    let base = profile.base_url.trim().trim_end_matches('/');
    let endpoint = match profile.provider_kind.as_str() {
        "anthropic_messages" => {
            if base.ends_with("/messages") {
                base.to_owned()
            } else if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            }
        }
        "gemini_generate_content" => {
            let clean_mid = profile.model_id.strip_prefix("models/").unwrap_or(&profile.model_id);
            if base.contains(":generateContent") {
                base.to_owned()
            } else if base.ends_with("/v1beta") || base.ends_with("/v1") {
                format!("{base}/models/{clean_mid}:generateContent")
            } else {
                format!("{base}/v1beta/models/{clean_mid}:generateContent")
            }
        }
        _ => {
            if base.ends_with("/chat/completions") {
                base.to_owned()
            } else {
                format!("{base}/chat/completions")
            }
        }
    };

    let body = build_request_body(profile, history, prompt);
    let raw_response = if let Some(rest) = endpoint.strip_prefix("http://") {
        let (host_port, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        let addr: SocketAddr = host_port.parse().map_err(|_| "PROVIDER_INVALID_URL")?;
        if !addr.ip().is_loopback() {
            return Err("PROVIDER_INSECURE_HTTP_FORBIDDEN");
        }
        post_loopback_http(addr, host_port, path, &profile.provider_kind, api_key, &body)?
    } else if endpoint.starts_with("https://") {
        post_https_curl(&endpoint, &profile.provider_kind, api_key, &body)?
    } else {
        return Err("PROVIDER_INVALID_URL");
    };

    extract_reply_text(&profile.provider_kind, &raw_response)
}

fn build_request_body(
    profile: &DirectProviderProfile,
    history: &[DirectChatTurn],
    prompt: &str,
) -> String {
    let mut turns: Vec<DirectChatTurn> = history.to_vec();
    if turns.last().map(|t| t.content.as_str()) != Some(prompt) {
        turns.push(DirectChatTurn {
            message_id: "prompt-turn".to_owned(),
            role: "user".to_owned(),
            content: prompt.to_owned(),
        });
    }
    match profile.provider_kind.as_str() {
        "anthropic_messages" => {
            let messages: Vec<Value> = turns
                .into_iter()
                .map(|t| {
                    let role = if t.role == "assistant" {
                        "assistant"
                    } else {
                        "user"
                    };
                    json!({ "role": role, "content": t.content })
                })
                .collect();
            json!({
                "model": profile.model_id,
                "max_tokens": 8192,
                "temperature": 0.3,
                "messages": messages,
            })
            .to_string()
        }
        "gemini_generate_content" => {
            let contents: Vec<Value> = turns
                .into_iter()
                .map(|t| {
                    let role = if t.role == "assistant" {
                        "model"
                    } else {
                        "user"
                    };
                    json!({ "role": role, "parts": [{ "text": t.content }] })
                })
                .collect();
            let mut gen_cfg = json!({
                "temperature": 0.3,
                "maxOutputTokens": 8192,
            });
            if profile.model_id.contains("2.5-flash") {
                gen_cfg["thinkingConfig"] = json!({ "thinkingBudget": 0 });
            }
            json!({
                "contents": contents,
                "generationConfig": gen_cfg,
            })
            .to_string()
        }
        _ => {
            let messages: Vec<Value> = turns
                .into_iter()
                .map(|t| json!({ "role": t.role, "content": t.content }))
                .collect();
            let wire_model = if profile.base_url.contains("api.deepseek.com") {
                if profile.model_id.contains("reasoner") || profile.model_id.contains("-r1") || profile.model_id.contains("-r2") {
                    "deepseek-reasoner"
                } else if profile.model_id.starts_with("deepseek-") {
                    "deepseek-chat"
                } else {
                    profile.model_id.as_str()
                }
            } else if profile.base_url.contains("dashscope.aliyuncs.com") && profile.model_id.starts_with("qwen3.") {
                if profile.model_id.contains("flash") {
                    "qwen-plus"
                } else {
                    "qwen-max"
                }
            } else {
                profile.model_id.as_str()
            };
            json!({
                "model": wire_model,
                "messages": messages,
                "temperature": 0.3,
                "max_tokens": 8192,
                "stream": false,
            })
            .to_string()
        }
    }
}

fn post_loopback_http(
    addr: SocketAddr,
    host_header: &str,
    path: &str,
    protocol: &str,
    api_key: &str,
    body: &str,
) -> Result<String, &'static str> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|_| "PROVIDER_UNREACHABLE")?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let auth_header = match protocol {
        "anthropic_messages" => format!("x-api-key: {api_key}\r\nanthropic-version: 2023-06-01"),
        "gemini_generate_content" => format!("x-goog-api-key: {api_key}"),
        _ => format!("Authorization: Bearer {api_key}"),
    };
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nContent-Type: application/json\r\n{auth_header}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|_| "PROVIDER_WRITE_FAILED")?;
    let mut buf = Vec::new();
    let start = Instant::now();
    let mut chunk = [0u8; 4096];
    loop {
        if start.elapsed() > Duration::from_secs(60) {
            return Err("PROVIDER_TIMEOUT");
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_RESPONSE_BYTES {
                    return Err("PROVIDER_RESPONSE_TOO_LARGE");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(_) => return Err("PROVIDER_READ_FAILED"),
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let (headers, payload) = text
        .split_once("\r\n\r\n")
        .ok_or("PROVIDER_INVALID_RESPONSE")?;
    let status_line = headers.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    if status_code == 401 || status_code == 403 {
        return Err("PROVIDER_AUTH_FAILED");
    }
    if status_code == 429 {
        return Err("PROVIDER_RATE_LIMITED");
    }
    if !(200..300).contains(&status_code) {
        return Err("PROVIDER_HTTP_ERROR");
    }
    Ok(payload.to_owned())
}

fn post_https_curl(
    endpoint: &str,
    protocol: &str,
    api_key: &str,
    body: &str,
) -> Result<String, &'static str> {
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut cmd = std::process::Command::new(curl_bin);
    cmd.args([
        "-sS",
        "--max-time",
        "120",
        "-X",
        "POST",
        endpoint,
        "-H",
        "Content-Type: application/json",
    ]);
    match protocol {
        "anthropic_messages" => {
            cmd.args([
                "-H",
                &format!("x-api-key: {api_key}"),
                "-H",
                "anthropic-version: 2023-06-01",
            ]);
        }
        "gemini_generate_content" => {
            cmd.args(["-H", &format!("x-goog-api-key: {api_key}")]);
        }
        _ => {
            cmd.args(["-H", &format!("Authorization: Bearer {api_key}")]);
        }
    }
    cmd.args(["--data-binary", "@-"]);
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|_| "PROVIDER_UNREACHABLE")?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.as_bytes());
    }
    let output = child.wait_with_output().map_err(|_| "PROVIDER_UNREACHABLE")?;
    if !output.status.success() {
        return Err("PROVIDER_UNREACHABLE");
    }
    String::from_utf8(output.stdout).map_err(|_| "PROVIDER_INVALID_RESPONSE")
}

fn extract_reply_text(protocol: &str, raw_json: &str) -> Result<String, &'static str> {
    let parsed: Value =
        serde_json::from_str(raw_json).map_err(|_| "PROVIDER_INVALID_RESPONSE")?;
    if parsed.get("error").is_some() {
        return Err("PROVIDER_HTTP_ERROR");
    }
    let reply = match protocol {
        "anthropic_messages" => parsed
            .get("content")
            .and_then(Value::as_array)
            .and_then(|arr| {
                let mut joined = String::new();
                for item in arr {
                    if let Some(t) = item.get("text").and_then(Value::as_str) {
                        joined.push_str(t);
                    }
                }
                if joined.trim().is_empty() {
                    None
                } else {
                    Some(joined)
                }
            }),
        "gemini_generate_content" => parsed
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .and_then(|parts| {
                let mut joined = String::new();
                for p in parts {
                    if p.get("thought").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    if let Some(t) = p.get("text").and_then(Value::as_str) {
                        joined.push_str(t);
                    }
                }
                if joined.trim().is_empty() {
                    None
                } else {
                    Some(joined)
                }
            }),
        _ => parsed
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .map(str::to_owned),
    };
    let text = reply.ok_or("PROVIDER_EMPTY_REPLY")?;
    if text.trim().is_empty() {
        return Err("PROVIDER_EMPTY_REPLY");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotate_master_seed_uses_versioned_generation_and_preserves_recovery_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = FileVaultSecretStore::open(temp.path()).unwrap();
        let root = store.vault_dir.clone();
        store.set("first", "old").unwrap();
        store.set("first", "alpha").unwrap();
        store.set("second", "beta").unwrap();
        let flat_seed = std::fs::read(root.join(".vault_seed")).unwrap();
        assert_eq!(store.rotate_master_seed(), Ok(2));
        let first = store.active_dir.clone();
        assert_eq!(store.rotate_master_seed(), Ok(2));
        let second = store.active_dir.clone();
        assert!(first.is_dir());
        assert_eq!(store.rotate_master_seed(), Ok(2));
        assert!(!first.exists());
        assert!(second.is_dir());
        assert_eq!(std::fs::read(root.join(".vault_seed")).unwrap(), flat_seed);
        let reopened = FileVaultSecretStore::open(temp.path()).unwrap();
        assert_eq!(reopened.active_dir, store.active_dir);
        assert_eq!(reopened.get("first").unwrap(), "alpha");
        assert_eq!(reopened.get("second").unwrap(), "beta");
        std::fs::write(store.active_dir.join(".vault_seed"), []).unwrap();
        let recovered = FileVaultSecretStore::open(temp.path()).unwrap();
        assert_eq!(recovered.active_dir, second);
        assert_eq!(recovered.get("second").unwrap(), "beta");
        std::fs::write(root.join(".vault_prev_gen"), "../outside").unwrap();
        assert!(FileVaultSecretStore::open(temp.path()).is_err());
    }

    #[test]
    fn rotate_master_seed_aborts_cleanly_on_fault_before_pointer_swap() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = FileVaultSecretStore::open(temp.path()).unwrap();
        store.set("first", "alpha").unwrap();
        store.set("second", "beta").unwrap();
        let result = store.rotate_master_seed_with_hook(Some(|dir| {
            std::fs::write(dir.join("second.bin"), b"v2:broken").unwrap();
            Ok(())
        }));
        assert_eq!(result, Err("VAULT_ROTATION_VERIFICATION_FAILED"));
        assert!(!store.vault_dir.join(".vault_active_gen").exists());
        assert!(!std::fs::read_dir(&store.vault_dir).unwrap().any(|entry| {
            entry.unwrap().file_name().to_string_lossy().starts_with("gen-")
        }));
        let reopened = FileVaultSecretStore::open(temp.path()).unwrap();
        assert_eq!(reopened.master_key, store.master_key);
        assert_eq!(reopened.get("first").unwrap(), "alpha");
        assert_eq!(reopened.get("second").unwrap(), "beta");
    }

    #[test]
    fn subscription_quotas_do_not_fabricate_data() {
        let quotas = probe_subscription_quotas_cached();
        for provider in ["codex", "antigravity", "claude"] {
            assert_eq!(quotas[provider]["status"], "unavailable");
            assert!(quotas[provider].get("remaining_weekly_pct").is_none());
            assert!(quotas[provider].get("reset_time_pct").is_none());
        }
    }

    #[test]
    fn device_paths_preserve_tokens_ids_and_membership() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = LocalApp::open(&dir.path().join("kernel.sqlite")).unwrap();
        let runtime = ModelHubRuntime::with_file_vault(dir.path().to_path_buf()).unwrap();
        runtime.save_remote_node_for_device(&mut app, Some("public".into()), "Desktop",
            "https://node.example", Some("public-token"), false, None, true, Some("machine")).unwrap();
        runtime.save_remote_node_for_device(&mut app, Some("vpn".into()), "Desktop VPN",
            "http://node.internal", Some("vpn-token"), false, None, true, Some("machine")).unwrap();
        let mut saved = runtime.load_hub_state();
        saved["remoteNodes"][1]["transportHint"] = json!("keep");
        saved["remoteNodes"][1]["token"] = json!("legacy-plaintext");
        runtime.save_hub_state(&saved).unwrap();
        // Legacy callers must retain explicit membership and keep credential slots separate.
        let snap = runtime.save_remote_node(&mut app, Some("vpn".into()), "Renamed",
            "http://node.internal", None, false, None, true).unwrap();
        let nodes = snap["remoteNodes"].as_array().unwrap();
        assert_eq!(nodes.len(), 2);
        assert!(nodes.iter().all(|n| n["deviceId"] == "machine"));
        assert_eq!(nodes[1]["transportHint"], "keep");
        assert!(nodes[1].get("token").is_none());
        assert_eq!(runtime.secrets.get(&remote_node_token_slot("public")).unwrap(), "public-token");
        assert_eq!(runtime.secrets.get(&remote_node_token_slot("vpn")).unwrap(), "vpn-token");
        let snap = runtime.save_remote_node(&mut app, None, "Updated",
            "https://node.example/", None, false, None, true).unwrap();
        assert_eq!(snap["remoteNodes"].as_array().unwrap().len(), 2);
        node_pairing::merge_topology(dir.path(), &mut app, &runtime, &json!({
            "remoteNodes": [{"id":"imported", "deviceId":"machine", "label":"Alias",
                "url":"http://alias.internal", "enabled":true}]
        })).unwrap();
        let hub = runtime.load_hub_state();
        let imported = hub["remoteNodes"].as_array().unwrap().iter()
            .find(|n| n["id"] == "imported").unwrap();
        assert_eq!(imported["deviceId"], "machine");
    }

    #[test]
    fn file_vault_secret_store_roundtrip_and_redaction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = LocalApp::open(&dir.path().join("kernel.sqlite")).expect("open kernel");
        let runtime = ModelHubRuntime::with_file_vault(dir.path().to_path_buf()).expect("runtime");

        let snap = runtime
            .set_provider_key(&mut app, "deepseek", Some("sk-secret-key-999"), false)
            .expect("set provider key");
        assert_eq!(snap["providerKeys"]["deepseek"], json!(true));
        let dump = serde_json::to_string(&snap).unwrap();
        assert!(
            !dump.contains("sk-secret-key-999"),
            "snapshot must never leak raw secret"
        );

        let snap2 = runtime
            .save_remote_node(
                &mut app,
                Some("node-1".to_owned()),
                "Online VPS",
                "http://127.0.0.1:53020",
                Some("tok-super-secret"),
                false,
                Some("VPS2"),
                true,
            )
            .expect("save remote node");
        let dump2 = serde_json::to_string(&snap2).unwrap();
        assert!(
            !dump2.contains("tok-super-secret"),
            "remote node snapshot must never leak bearer token"
        );
        let nodes = snap2["remoteNodes"].as_array().unwrap();
        assert_eq!(nodes[0]["hasToken"], json!(true));
        assert!(nodes[0].get("token").is_none());

        let snap3 = runtime
            .save_remote_node(
                &mut app,
                Some("node-1".to_owned()),
                "Online VPS",
                "http://127.0.0.1:53020",
                None,
                true,
                Some("VPS2"),
                true,
            )
            .expect("clear remote node token");
        let nodes3 = snap3["remoteNodes"].as_array().unwrap();
        assert_eq!(nodes3[0]["hasToken"], json!(false));
    }

    #[test]
    fn curated_catalog_prunes_bloat_and_retains_preserved_active_roles() {
        let mut registry = json!({
            "$schema_version": 4,
            "last_updated": "2026-10-30",
            "providers": [
                {
                    "id": "openai",
                    "name": "OpenAI",
                    "base_url": "https://api.openai.com/v1",
                    "models": [
                        { "id": "gpt-3.5-turbo", "name": "gpt-3.5-turbo", "visible": false },
                        { "id": "gpt-4o", "name": "GPT-4o", "visible": true },
                        { "id": "gpt-6.2-astra", "name": "GPT 6.2 Astra", "visible": true }
                    ]
                },
                {
                    "id": "gemini",
                    "name": "Google Gemini",
                    "base_url": "https://generativelanguage.googleapis.com/v1beta/openai",
                    "models": [
                        { "id": "models/gemini-2.5-flash", "name": "Gemini 2.5 Flash", "visible": true },
                        { "id": "gemini-4-argon", "name": "Gemini 4 Argon", "visible": true },
                        { "id": "gemini-3.8-flash", "name": "Gemini 3.8 Flash", "visible": true }
                    ]
                },
                {
                    "id": "qwen",
                    "name": "阿里云百炼",
                    "base_url": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                    "models": [
                        { "id": "happyhorse-1.0-i2v", "name": "HappyHorse", "visible": true },
                        { "id": "qwen3.5-plus", "name": "Qwen 3.5 Plus", "visible": true },
                        { "id": "qwen3.8-max", "name": "Qwen 3.8 Max", "visible": true }
                    ]
                }
            ]
        });

        let catalog = json!({
            "schema_version": "1.0.0",
            "verified_date": "2026-12-12",
            "replaces": {
                "gpt-6.2-astra": "gpt-6.3-astra",
                "gpt-4o": "gpt-6.2-sol",
                "gemini-4-argon": "gemini-4-neon",
                "gemini-2.5-flash": "gemini-4-hydrogen",
                "gemini-3.8-flash": "gemini-4-hydrogen",
                "happyhorse-1.0-i2v": "qwen3.8-flash",
                "qwen3.5-plus": "qwen3.8-flash"
            },
            "providers": {
                "openai": {
                    "id": "openai",
                    "name": "OpenAI",
                    "base_url": "https://api.openai.com/v1",
                    "default_model": "gpt-6.2-sol",
                    "models": [
                        {
                            "id": "gpt-6.3-astra",
                            "label": "OpenAI Astra 6.3",
                            "tier": "pro",
                            "input_usd": 8.0,
                            "output_usd": 40.0,
                            "context_window": 1050000,
                            "max_tokens": 128000,
                            "capabilities": ["chat", "code", "vision"]
                        },
                        {
                            "id": "gpt-6.2-sol",
                            "label": "OpenAI Sol 6.2",
                            "tier": "flash",
                            "input_usd": 1.5,
                            "output_usd": 6.0,
                            "context_window": 1000000,
                            "max_tokens": 64000,
                            "capabilities": ["chat", "code", "vision"]
                        }
                    ]
                },
                "google": {
                    "id": "google",
                    "name": "Google Gemini",
                    "base_url": "https://generativelanguage.googleapis.com/v1beta/openai",
                    "default_model": "gemini-4-neon",
                    "models": [
                        {
                            "id": "gemini-4-neon",
                            "label": "Gemini 4 Neon",
                            "tier": "pro",
                            "input_usd": 0.8,
                            "output_usd": 3.0,
                            "context_window": 1048576,
                            "max_tokens": 65536,
                            "capabilities": ["chat", "code", "vision"]
                        },
                        {
                            "id": "gemini-4-hydrogen",
                            "label": "Gemini 4 Hydrogen",
                            "tier": "flash",
                            "input_usd": 0.5,
                            "output_usd": 2.0,
                            "context_window": 1048576,
                            "max_tokens": 65536,
                            "capabilities": ["chat", "code", "vision"]
                        }
                    ]
                },
                "qwen": {
                    "id": "qwen",
                    "name": "Qwen",
                    "base_url": "https://dashscope.aliyuncs.com/compatible-mode/v1",
                    "default_model": "qwen3.8-flash",
                    "models": [
                        {
                            "id": "qwen4-max",
                            "label": "Qwen4 Max",
                            "tier": "pro",
                            "input_usd": 2.0,
                            "output_usd": 6.0,
                            "context_window": 1000000,
                            "max_tokens": 32768,
                            "capabilities": ["chat", "code", "vision"]
                        },
                        {
                            "id": "qwen3.8-flash",
                            "label": "Qwen3.8 Flash",
                            "tier": "flash",
                            "input_usd": 0.15,
                            "output_usd": 0.469,
                            "context_window": 1000000,
                            "max_tokens": 16384,
                            "capabilities": ["chat", "code"]
                        }
                    ]
                }
            }
        });

        let preserved = vec!["gemini::gemini-3.8-flash".to_owned()];
        let changed = apply_curated_catalog_to_registry(&mut registry, &catalog, &preserved);
        assert!(changed);
        assert_eq!(registry["last_updated"], "2026-12-12");

        let providers = registry["providers"].as_array().unwrap();
        let openai_ids: Vec<&str> = providers
            .iter()
            .find(|p| p["id"] == "openai")
            .unwrap()["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(openai_ids, vec!["gpt-6.3-astra", "gpt-6.2-sol"]);

        let gemini_models = providers
            .iter()
            .find(|p| p["id"] == "gemini")
            .unwrap()["models"]
            .as_array()
            .unwrap();
        let gemini_ids: Vec<&str> = gemini_models
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            gemini_ids,
            vec!["gemini-4-neon", "gemini-4-hydrogen", "gemini-3.8-flash"]
        );
        let preserved_entry = gemini_models
            .iter()
            .find(|m| m["id"] == "gemini-3.8-flash")
            .unwrap();
        assert_eq!(preserved_entry["replaced_by"], "gemini-4-hydrogen");

        let qwen_ids: Vec<&str> = providers
            .iter()
            .find(|p| p["id"] == "qwen")
            .unwrap()["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(qwen_ids, vec!["qwen4-max", "qwen3.8-flash"]);

        // Idempotent second application returns false
        assert!(!apply_curated_catalog_to_registry(
            &mut registry,
            &catalog,
            &preserved
        ));
    }

    #[test]
    fn live_discovery_filters_aliases_allows_carbon_4_and_works_for_deepseek() {
        let curated_google = vec![
            "gemini-4-carbon".to_owned(),
            "gemini-4-neon".to_owned(),
            "gemini-4-hydrogen".to_owned(),
        ];
        assert!(!is_deprecated_or_bloat_model("gemini", "gemini-4-carbon", None, &curated_google));
        assert!(is_deprecated_or_bloat_model("gemini", "models/gemini-2.5-flash", None, &curated_google));
        assert!(is_deprecated_or_bloat_model("gemini", "gemini-flash-latest", None, &curated_google));
        assert!(is_deprecated_or_bloat_model("gemini", "gemini-flash-lite-latest", None, &curated_google));
        assert!(is_deprecated_or_bloat_model("openai", "gpt-6.3-astra-healthcare", None, &[]));

        let ds_live = latest_generation_live_ids(
            "deepseek",
            &["deepseek-flash".to_owned(), "deepseek-v4-pro".to_owned(), "deepseek-v5-flash".to_owned()],
        );
        assert_eq!(ds_live, vec!["deepseek-flash".to_owned(), "deepseek-v5-flash".to_owned()]);

        let mut reg = json!({
            "$schema_version": 4,
            "providers": [{
                "id": "gemini",
                "name": "Google Gemini",
                "base_url": "https://generativelanguage.googleapis.com/v1beta/openai",
                "models": [
                    { "id": "models/gemini-2.5-flash", "name": "Gemini 2.5 Flash", "visible": true },
                    { "id": "gemini-flash-latest", "name": "gemini-flash-latest", "visible": true },
                    { "id": "gemini-4-neon", "name": "Gemini 4 Neon", "visible": true },
                    { "id": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen", "visible": true }
                ]
            }]
        });
        let catalog = json!({
            "replaces": {
                "gemini-2.5-flash": "gemini-4-hydrogen",
                "gemini-flash-latest": "gemini-4-hydrogen"
            },
            "providers": {
                "google": {
                    "id": "google",
                    "name": "Google Gemini",
                    "default_model": "gemini-4-neon",
                    "models": [
                        { "id": "gemini-4-carbon", "label": "Gemini 4 Carbon", "tier": "flagship", "input_usd": 4.0, "output_usd": 20.0, "capabilities": ["chat", "vision"] },
                        { "id": "gemini-4-neon", "label": "Gemini 4 Neon", "tier": "pro", "input_usd": 3.0, "output_usd": 15.0, "capabilities": ["chat", "vision"] },
                        { "id": "gemini-4-hydrogen", "label": "Gemini 4 Hydrogen", "tier": "flash", "input_usd": 1.5, "output_usd": 7.5, "capabilities": ["chat", "vision"] }
                    ]
                }
            }
        });
        assert!(apply_curated_catalog_to_registry(&mut reg, &catalog, &[]));
        let live_raw = vec![
            "models/gemini-2.5-flash".to_owned(),
            "models/gemini-flash-latest".to_owned(),
            "models/gemini-4-carbon".to_owned(),
            "models/gemini-4-neon".to_owned(),
            "models/gemini-4-hydrogen".to_owned(),
            "models/gemini-5-flash".to_owned(),
        ];
        assert!(merge_curated_live_provider_models(&mut reg, "gemini", &live_raw, None, None, Some(&catalog), &[]));
        let ids: Vec<&str> = reg["providers"][0]["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen", "gemini-5-flash"]);
    }

    #[test]
    fn live_discovery_retains_versionless_codenames_and_searchable_overflow() {
        let gem_live = latest_generation_live_ids(
            "gemini",
            &[
                "gemini-2.5-flash".to_owned(),
                "gemini-4-carbon".to_owned(),
                "gemini-4-neon".to_owned(),
                "gemini-helium".to_owned(),
            ],
        );
        assert_eq!(
            gem_live,
            vec![
                "gemini-4-carbon".to_owned(),
                "gemini-4-neon".to_owned(),
                "gemini-helium".to_owned(),
            ]
        );
        assert!(is_deprecated_or_bloat_model("gemini", "gemini-pro", None, &[]));
        assert!(!is_deprecated_or_bloat_model("gemini", "gemini-helium", None, &[]));

        // Offline / catalog-disabled self-discovery must surface versionless codenames
        // as visible AND retain overflow live chat models as hidden searchable entries.
        let mut reg_offline = json!({
            "$schema_version": 6,
            "providers": [{
                "id": "gemini",
                "name": "Google Gemini",
                "base_url": "https://generativelanguage.googleapis.com/v1beta/openai",
                "models": [
                    { "id": "gemini-4-neon", "name": "Gemini 4 Neon", "visible": true }
                ]
            }]
        });
        let live_raw: Vec<String> = vec![
            "models/gemini-2.5-flash",
            "models/gemini-pro",
            "models/gemini-4-carbon",
            "models/gemini-4-neon",
            "models/gemini-4-hydrogen",
            "models/gemini-helium",
            "models/gemini-lithium",
            "models/gemini-beryllium",
            "models/gemini-boron",
            "models/gemini-nitrogen",
            "models/gemini-oxygen",
            "models/gemini-fluorine",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert!(merge_curated_live_provider_models(
            &mut reg_offline,
            "gemini",
            &live_raw,
            None,
            None,
            None,
            &[],
        ));
        let models = reg_offline["providers"][0]["models"].as_array().unwrap();
        let helium = models.iter().find(|m| m["id"] == "gemini-helium").expect("gemini-helium present");
        assert_eq!(helium["visible"], json!(true));
        let fluorine = models.iter().find(|m| m["id"] == "gemini-fluorine").expect("overflow model retained");
        assert_eq!(fluorine["visible"], json!(false));
        assert_eq!(fluorine["discovered"], json!(true));
        assert!(models.iter().all(|m| m["id"] != "gemini-2.5-flash" && m["id"] != "gemini-pro"));
    }

    #[test]
    fn sync_registry_from_curated_catalog_fetches_http_and_saves_atomically() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = json!({
            "schema_version": "1.0.0",
            "verified_date": "2026-12-12",
            "replaces": { "gpt-3.5-turbo": "gpt-6.2-sol" },
            "providers": {
                "openai": {
                    "id": "openai",
                    "name": "OpenAI",
                    "base_url": "https://api.openai.com/v1",
                    "default_model": "gpt-6.2-sol",
                    "models": [
                        { "id": "gpt-6.3-astra", "label": "OpenAI Astra 6.3", "tier": "pro", "input_usd": 8.0, "output_usd": 40.0, "context_window": 1050000, "max_tokens": 128000, "capabilities": ["chat", "vision"] },
                        { "id": "gpt-6.2-sol", "label": "OpenAI Sol 6.2", "tier": "flash", "input_usd": 1.5, "output_usd": 6.0, "context_window": 1000000, "max_tokens": 64000, "capabilities": ["chat", "vision"] }
                    ]
                }
            }
        })
        .to_string();

        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let runtime = ModelHubRuntime::with_file_vault(dir.path().to_path_buf()).unwrap();
        // Seed bloated registry on disk
        runtime
            .save_registry(&json!({
                "$schema_version": 4,
                "providers": [{
                    "id": "openai",
                    "name": "OpenAI",
                    "base_url": "https://api.openai.com/v1",
                    "models": [
                        { "id": "gpt-3.5-turbo", "name": "gpt-3.5-turbo", "visible": false },
                        { "id": "gpt-4o", "name": "GPT-4o", "visible": true }
                    ]
                }]
            }))
            .unwrap();

        let prev_env = std::env::var("BOB_MODEL_CATALOG_URL").ok();
        std::env::set_var("BOB_MODEL_CATALOG_URL", format!("http://{addr}/catalog"));
        let updated = runtime.sync_registry_from_curated_catalog();
        if let Some(prev) = prev_env {
            std::env::set_var("BOB_MODEL_CATALOG_URL", prev);
        } else {
            std::env::remove_var("BOB_MODEL_CATALOG_URL");
        }
        let _ = handle.join();

        assert!(updated);
        let saved: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("model_providers.json")).unwrap(),
        )
        .unwrap();
        let openai_models = saved["providers"][0]["models"].as_array().unwrap();
        assert_eq!(openai_models.len(), 2);
        assert_eq!(openai_models[0]["id"], "gpt-6.3-astra");
        assert_eq!(openai_models[1]["id"], "gpt-6.2-sol");
    }

    #[test]
    fn remote_session_titles_roundtrip_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_remote_session_titles(dir.path()).is_empty());
        let saved = set_remote_session_title(dir.path(), "node-x1t", "sess-1", "  Sea2 Render Fix  ").unwrap();
        assert_eq!(saved.get("node-x1t::sess-1").map(String::as_str), Some("Sea2 Render Fix"));
        let reloaded = read_remote_session_titles(dir.path());
        assert_eq!(reloaded.get("node-x1t::sess-1").map(String::as_str), Some("Sea2 Render Fix"));
        let cleared = set_remote_session_title(dir.path(), "node-x1t", "sess-1", "   ").unwrap();
        assert!(!cleared.contains_key("node-x1t::sess-1"));
        assert!(read_remote_session_titles(dir.path()).is_empty());
        assert!(set_remote_session_title(dir.path(), "", "sess-1", "Bad").is_err());

        let sid = "codex:01a29159-529a-7e71-a89d-22f3d4b794b2";
        set_remote_session_title(dir.path(), "node-vps2", sid, "Old Name").unwrap();
        let renamed = set_remote_session_title(dir.path(), "node-phone", sid, "New Name").unwrap();
        assert_eq!(renamed.len(), 1);
        assert_eq!(renamed.get(&format!("node-phone::{sid}")).map(String::as_str), Some("New Name"));
        assert!(!renamed.contains_key(&format!("node-vps2::{sid}")));
        let cleared_cross = set_remote_session_title(dir.path(), "node-desktop", sid, "").unwrap();
        assert!(cleared_cross.is_empty());
    }

    #[test]
    fn sync_registry_migrates_retired_latest_active_role_and_feed_keeps_flagship() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let feed = json!({
            "_last_global_verified": "2026-12-18",
            "google": {
                "display_name": "Google Gemini",
                "api_base_openai_compat": "https://generativelanguage.googleapis.com/v1beta/openai",
                "curated_active": {
                    "flagship": "gemini-4-carbon",
                    "pro": "gemini-4-neon",
                    "flash": "gemini-4-hydrogen"
                },
                "models": {
                    "gemini-4-carbon": { "display_name": "Gemini 4 Carbon", "tier": "flagship", "input_price_usd_per_1m": 4.0, "output_price_usd_per_1m": 20.0 },
                    "gemini-4-neon": { "display_name": "Gemini 4 Neon", "tier": "pro", "input_price_usd_per_1m": 3.0, "output_price_usd_per_1m": 15.0 },
                    "gemini-4-hydrogen": { "display_name": "Gemini 4 Hydrogen", "tier": "flash", "input_price_usd_per_1m": 1.5, "output_price_usd_per_1m": 7.5 },
                    "gemini-flash-latest": { "status": "deprecated", "replaced_by": "gemini-4-hydrogen" }
                }
            }
        });
        let catalog = project_knowledge_feed_to_catalog(&feed).expect("catalog projected");
        let google_ids: Vec<&str> = catalog["providers"]["google"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(google_ids, vec!["gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen"]);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = catalog.to_string();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let runtime = ModelHubRuntime::with_file_vault(dir.path().to_path_buf()).unwrap();
        runtime
            .save_hub_state(&json!({
                "activeRoles": {
                    "main": "gemini::gemini-4-neon",
                    "flash": "gemini::gemini-flash-latest"
                },
                "providerVariants": {},
                "customModels": [],
                "remoteNodes": [],
                "credentialTimestamps": {},
                "updatedAt": 1
            }))
            .unwrap();
        runtime
            .save_registry(&json!({
                "$schema_version": 4,
                "providers": [{
                    "id": "gemini",
                    "name": "Google Gemini",
                    "base_url": "https://generativelanguage.googleapis.com/v1beta/openai",
                    "models": [
                        { "id": "gemini-4-neon", "name": "Gemini 4 Neon", "visible": true },
                        { "id": "gemini-flash-latest", "name": "gemini-flash-latest", "discovered": true, "visible": true }
                    ]
                }]
            }))
            .unwrap();

        let prev_env = std::env::var("BOB_MODEL_CATALOG_URL").ok();
        std::env::set_var("BOB_MODEL_CATALOG_URL", format!("http://{addr}/catalog"));
        let updated = runtime.sync_registry_from_curated_catalog();
        if let Some(prev) = prev_env {
            std::env::set_var("BOB_MODEL_CATALOG_URL", prev);
        } else {
            std::env::remove_var("BOB_MODEL_CATALOG_URL");
        }
        let _ = handle.join();

        assert!(updated);
        let saved_hub = runtime.load_hub_state();
        assert_eq!(saved_hub["activeRoles"]["flash"], "gemini::gemini-4-hydrogen");
        let saved_reg: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("model_providers.json")).unwrap(),
        )
        .unwrap();
        let gem_ids: Vec<&str> = saved_reg["providers"][0]["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(gem_ids, vec!["gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen"]);
    }

    #[test]
    fn embedded_upgrade_v4_to_v5_drops_retired_and_keeps_carbon() {
        let stale_disk = json!({
            "$schema_version": 4,
            "last_updated": "2026-12-14",
            "providers": [{
                "id": "gemini",
                "name": "Google Gemini",
                "models": [
                    { "id": "gemini-4-neon", "name": "Gemini 4 Neon", "visible": true },
                    { "id": "models/gemini-2.5-flash", "name": "models/gemini-2.5-flash", "visible": true, "discovered": true },
                    { "id": "models/gemini-flash-lite-latest", "name": "models/gemini-flash-lite-latest", "visible": true, "discovered": true }
                ]
            }]
        });
        let embedded: Value = serde_json::from_str(include_str!(
            "../../../apps/bob-app/src-tauri/resources/model_providers.json"
        ))
        .unwrap();
        let upgraded = merge_registry_with_embedded_defaults(stale_disk, &embedded);
        assert_eq!(upgraded["$schema_version"], json!(5));
        let gem_ids: Vec<&str> = upgraded["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "gemini")
            .unwrap()["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(
            gem_ids,
            vec!["gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen"]
        );
    }

    #[test]
    fn apply_authoritative_registry_mirror_replaces_stale_disk_and_heals_active_roles() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = ModelHubRuntime::with_file_vault(dir.path().to_path_buf()).unwrap();
        runtime
            .save_registry(&json!({
                "$schema_version": 4,
                "providers": [{
                    "id": "gemini",
                    "name": "Google Gemini",
                    "models": [
                        { "id": "models/gemini-2.5-flash", "name": "Old 2.5", "visible": true },
                        { "id": "models/gemini-flash-lite-latest", "name": "Latest Lite", "visible": true }
                    ]
                }]
            }))
            .unwrap();
        runtime
            .save_hub_state(&json!({
                "activeRoles": {
                    "main": "gemini::gemini-4-neon",
                    "flash": "gemini::models/gemini-flash-lite-latest"
                },
                "providerVariants": {},
                "customModels": [],
                "remoteNodes": [],
                "updatedAt": 9999999999999i64
            }))
            .unwrap();

        let remote_reg = json!({
            "$schema_version": 5,
            "providers": [{
                "id": "gemini",
                "name": "Google Gemini",
                "default_model": "gemini-4-neon",
                "models": [
                    { "id": "gemini-4-carbon", "name": "Gemini 4 Carbon", "visible": true },
                    { "id": "gemini-4-neon", "name": "Gemini 4 Neon", "visible": true, "default": true },
                    { "id": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen", "visible": true }
                ]
            }]
        });
        let remote_roles = json!({
            "main": "gemini::gemini-4-neon",
            "flash": "gemini::gemini-4-hydrogen"
        });
        assert!(apply_authoritative_registry_mirror(
            dir.path(),
            &remote_reg,
            Some(&remote_roles)
        ));

        let saved_reg = runtime.load_or_init_registry();
        let gem_ids: Vec<&str> = saved_reg["providers"][0]["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert_eq!(
            gem_ids,
            vec!["gemini-4-carbon", "gemini-4-neon", "gemini-4-hydrogen"]
        );
        let saved_hub = runtime.load_hub_state();
        assert_eq!(
            saved_hub["activeRoles"]["flash"],
            json!("gemini::gemini-4-hydrogen")
        );
    }

    #[test]
    fn discover_and_curate_models_io_updates_registry_without_local_app() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let api_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api_addr = api_listener.local_addr().unwrap();
        let api_body = json!({
            "data": [
                { "id": "deepseek-flash" },
                { "id": "deepseek-v4-pro" }
            ]
        })
        .to_string();
        let api_handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = api_listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    api_body.len(),
                    api_body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let catalog_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let catalog_addr = catalog_listener.local_addr().unwrap();
        let cat_body = json!({
            "schema_version": "1.0.0",
            "verified_date": "2026-12-18",
            "replaces": {},
            "providers": {
                "deepseek": {
                    "id": "deepseek",
                    "name": "DeepSeek",
                    "base_url": format!("http://{api_addr}/v1"),
                    "openai_base_url": format!("http://{api_addr}/v1"),
                    "default_model": "deepseek-flash",
                    "models": [
                        { "id": "deepseek-v4-pro", "label": "deepseek-v4-pro", "tier": "pro" },
                        { "id": "deepseek-flash", "label": "DeepSeek V4.1 Flash (1214)", "tier": "flash" }
                    ]
                }
            }
        })
        .to_string();
        let cat_handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = catalog_listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    cat_body.len(),
                    cat_body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let runtime = ModelHubRuntime::with_file_vault(dir.path().to_path_buf()).unwrap();
        runtime
            .secrets
            .set(&provider_slot("deepseek"), "sk-test-deepseek")
            .unwrap();
        runtime
            .save_registry(&json!({
                "$schema_version": 5,
                "providers": [{
                    "id": "deepseek",
                    "name": "DeepSeek",
                    "base_url": format!("http://{api_addr}/v1"),
                    "models": [
                        { "id": "deepseek-v4-pro", "name": "deepseek-v4-pro", "visible": true },
                        { "id": "deepseek-flash", "name": "DeepSeek Old", "visible": true }
                    ]
                }]
            }))
            .unwrap();

        let prev_env = std::env::var("BOB_MODEL_CATALOG_URL").ok();
        std::env::set_var("BOB_MODEL_CATALOG_URL", format!("http://{catalog_addr}/catalog"));
        let res = runtime.discover_and_curate_models_io(Some("deepseek"));
        if let Some(prev) = prev_env {
            std::env::set_var("BOB_MODEL_CATALOG_URL", prev);
        } else {
            std::env::remove_var("BOB_MODEL_CATALOG_URL");
        }
        let _ = cat_handle.join();
        let _ = api_handle.join();

        assert!(res.is_ok());
        let saved = runtime.load_or_init_registry();
        let ds = saved["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "deepseek")
            .unwrap();
        let flash = ds["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "deepseek-flash")
            .unwrap();
        assert_eq!(flash["name"], json!("DeepSeek V4.1 Flash (1214)"));
    }
}

fn is_globally_unique_native_session_id(sid: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "codex:",
        "claude-jsonl:",
        "grok:",
        "agy:",
        "pi:",
        "copilot:",
        "kimi:",
        "qoder:",
        "zcode:",
        "workbuddy:",
        "goose:",
    ];
    for prefix in PREFIXES {
        if let Some(rest) = sid.strip_prefix(prefix) {
            return rest.len() >= 8;
        }
    }
    sid.starts_with("session-") && sid.len() >= 16
}

pub fn read_remote_session_titles(data_dir: &Path) -> std::collections::BTreeMap<String, String> {
    let path = data_dir.join("session_titles.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return std::collections::BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return std::collections::BTreeMap::new();
    };
    let Some(map) = parsed.get("titles").and_then(Value::as_object) else {
        return std::collections::BTreeMap::new();
    };
    let mut out = std::collections::BTreeMap::new();
    for (k, v) in map {
        if let Some(title) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.insert(k.clone(), title.to_owned());
        }
    }
    out
}

pub fn write_remote_session_titles(
    data_dir: &Path,
    titles: &std::collections::BTreeMap<String, String>,
) -> Result<(), &'static str> {
    let payload = json!({
        "version": 1,
        "titles": titles,
    });
    let encoded = serde_json::to_string_pretty(&payload).map_err(|_| "SESSION_TITLE_SAVE_FAILED")?;
    let path = data_dir.join("session_titles.json");
    let tmp = data_dir.join("session_titles.json.tmp");
    std::fs::write(&tmp, encoded).map_err(|_| "SESSION_TITLE_SAVE_FAILED")?;
    std::fs::rename(&tmp, &path).map_err(|_| "SESSION_TITLE_SAVE_FAILED")?;
    Ok(())
}

pub fn merge_remote_session_titles(
    data_dir: &Path,
    incoming: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    let mut titles = read_remote_session_titles(data_dir);
    for (k, v) in incoming {
        let clean = v.trim();
        if clean.is_empty() {
            continue;
        }
        if let Some((_, sid)) = k.split_once("::") {
            if is_globally_unique_native_session_id(sid) {
                let suffix = format!("::{sid}");
                titles.retain(|existing, _| !existing.ends_with(&suffix));
            }
        }
        titles.insert(k.clone(), clean.to_owned());
    }
    let _ = write_remote_session_titles(data_dir, &titles);
    titles
}

pub fn set_remote_session_title(
    data_dir: &Path,
    connection_id: &str,
    session_id: &str,
    title: &str,
) -> Result<std::collections::BTreeMap<String, String>, &'static str> {
    let cid = connection_id.trim();
    let sid = session_id.trim();
    if cid.is_empty()
        || cid.len() > 512
        || cid.contains('\0')
        || sid.is_empty()
        || sid.len() > 512
        || sid.contains('\0')
    {
        return Err("SESSION_TITLE_TARGET_INVALID");
    }
    let clean = title.trim();
    if clean.len() > 256 || clean.contains('\0') {
        return Err("SESSION_TITLE_INVALID");
    }
    let mut titles = read_remote_session_titles(data_dir);
    if is_globally_unique_native_session_id(sid) {
        let suffix = format!("::{sid}");
        titles.retain(|k, _| !k.ends_with(&suffix));
    }
    let key = format!("{cid}::{sid}");
    if clean.is_empty() {
        titles.remove(&key);
    } else {
        titles.insert(key, clean.to_owned());
    }
    write_remote_session_titles(data_dir, &titles)?;
    Ok(titles)
}

/// No authenticated provider quota feed is configured yet. Local token/step counts
/// and another process's session logs cannot establish the user's subscription quota.
pub fn probe_subscription_quotas_cached() -> Value {
    json!({
        "codex": { "status": "unavailable", "reason": "PROVIDER_QUOTA_NOT_CONNECTED" },
        "antigravity": { "status": "unavailable", "reason": "PROVIDER_QUOTA_NOT_CONNECTED" },
        "claude": { "status": "unavailable", "reason": "PROVIDER_QUOTA_NOT_CONNECTED" }
    })
}

pub mod assistant;
pub mod inbox_triage;

pub mod subscription_quota;

mod dsh_live;
