export const HOME_MODE_STORAGE_KEY = 'bob_home_mode_v1';
export const HOME_MODE_STANDALONE = 'standalone';
export const HOME_MODE_REMOTE = 'remote_home';
export const MIGRATION_KEEP_LOCAL = 'keep_local_readonly';
export const MIGRATION_PENDING_IMPORT = 'pending_import';
export const MIGRATION_IMPORTED = 'imported';

let memoryStorage = new Map();
const listeners = new Set();

const LOCAL_ONLY_EXACT = new Set([
  'app_system_bar_appearance',
  'app_open_external_url',
  'app_scan_pairing_code',
  'app_scan_code',
  'app_take_photo',
  'app_recognize_speech',
  'app_remote_home_rpc',
  'app_local_archive_export',
  'app_remote_home_import_archive',
  'app_remote_home_stream',
  'app_node_discover',
  'app_node_connect',
  'app_model_hub_get',
]);

const LOCAL_ONLY_PREFIXES = [
  'app_security_lock_',
  'app_pairing_',
  'app_remote_node_',
  'app_online_',
  'app_file_intake_',
  'app_share_intake_',
];

const REMOTE_HOME_EXACT = new Set([
  'app_bootstrap',
  'app_catalog',
  'app_history',
  'app_readiness',
  'app_accept',
  'app_prewarm',
  'app_personal_snapshot',
  'app_home_archive_import',
  'app_kb_search',
  'app_morning_brief',
  'app_dream_run',
  'app_paired_session_setup',
  'app_model_hub_snapshot',
  'app_model_role_assign',
  'app_models_discover',
  'app_model_visibility_set',
  'app_provider_variant_set',
  'app_provider_key_set',
  'app_custom_model_save',
  'app_custom_model_delete',
  'app_link_triage',
  'app_plugins_list',
  'app_cluster_compute_status',
  'app_node_project_status',
]);

const REMOTE_HOME_PREFIXES = [
  'app_assistant_',
  'app_orchestration_',
  'app_offload_',
  'app_jarvis_',
  'app_schedule_',
  'app_note_',
  'app_ticket_',
  'app_decision_',
  'app_capture_',
  'app_inbox_',
  'app_memory_',
  'app_routine_',
  'app_routines_',
  'app_feature_',
  'app_features_',
  'app_chief_',
  'app_proactivity_',
  'app_project_',
  'app_conversation_',
  'app_browser_',
  'app_dsh_',
  'app_native_',
  'app_claude_',
  'app_context_',
  'app_subagent_',
  'app_harness_',
  'app_attachment_',
  'app_push_',
  'app_host_',
  'app_html_review_',
  'app_plugin_',
];

function isPrivateOrLoopbackHostname(hostname) {
  const clean = String(hostname || '').trim().replace(/^\[|\]$/g, '').toLowerCase();
  if (!clean) return false;
  if (clean === 'localhost' || clean === '::1') return true;
  const m = clean.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (!m) return false;
  const octets = m.slice(1).map(Number);
  if (octets.some(o => Number.isNaN(o) || o < 0 || o > 255)) return false;
  const [a, b] = octets;
  if (a === 127 || a === 10) return true;
  if (a === 192 && b === 168) return true;
  if (a === 172 && b >= 16 && b <= 31) return true;
  if (a === 100 && b >= 64 && b <= 127) return true;
  return false;
}

export function normalizeRemoteOrigin(rawOrigin) {
  const trimmed = String(rawOrigin || '').trim().replace(/\/+$/g, '');
  if (!trimmed) throw new Error('ONLINE_ORIGIN_REQUIRED');
  const parsed = new URL(trimmed);
  if (
    parsed.protocol !== 'https:' &&
    !(parsed.protocol === 'http:' && isPrivateOrLoopbackHostname(parsed.hostname))
  ) {
    throw new Error('ONLINE_HTTPS_REQUIRED');
  }
  if (
    parsed.username ||
    parsed.password ||
    parsed.search ||
    parsed.hash ||
    (parsed.pathname !== '/' && parsed.pathname !== '')
  ) {
    throw new Error('REMOTE_HOME_ORIGIN_INVALID');
  }
  return parsed.origin;
}

export function defaultHomeModeState() {
  return {
    mode: HOME_MODE_STANDALONE,
    remoteOrigin: null,
    remoteLabel: null,
    remoteNodeId: null,
    migrationChoice: null,
    lastImportReport: null,
    dismissedOrigins: [],
    updatedAt: 0,
  };
}

function getStorage(explicitStorage) {
  if (explicitStorage) return explicitStorage;
  try {
    if (typeof globalThis.localStorage !== 'undefined') {
      return globalThis.localStorage;
    }
  } catch {}
  return {
    getItem: key => memoryStorage.get(key) ?? null,
    setItem: (key, val) => {
      memoryStorage.set(key, String(val));
    },
  };
}

function sanitizeState(raw) {
  const base = defaultHomeModeState();
  if (!raw || typeof raw !== 'object') return base;
  const mode = raw.mode === HOME_MODE_REMOTE ? HOME_MODE_REMOTE : HOME_MODE_STANDALONE;
  let remoteOrigin = null;
  if (mode === HOME_MODE_REMOTE && raw.remoteOrigin) {
    try {
      remoteOrigin = normalizeRemoteOrigin(raw.remoteOrigin);
    } catch {
      remoteOrigin = null;
    }
  }
  const effectiveMode = remoteOrigin ? mode : HOME_MODE_STANDALONE;
  const migrationChoice =
    raw.migrationChoice === MIGRATION_IMPORTED
      ? MIGRATION_IMPORTED
      : raw.migrationChoice === MIGRATION_PENDING_IMPORT
        ? MIGRATION_PENDING_IMPORT
        : raw.migrationChoice === MIGRATION_KEEP_LOCAL
          ? MIGRATION_KEEP_LOCAL
          : null;
  const rawReport =
    raw.lastImportReport && typeof raw.lastImportReport === 'object' ? raw.lastImportReport : null;
  const lastImportReport =
    effectiveMode === HOME_MODE_REMOTE && rawReport
      ? {
          total_imported: Number(rawReport.total_imported) || 0,
          total_skipped: Number(rawReport.total_skipped) || 0,
          schedules_imported: Number(rawReport.schedules_imported) || 0,
          notes_imported: Number(rawReport.notes_imported) || 0,
          captures_imported: Number(rawReport.captures_imported) || 0,
          conversations_imported: Number(rawReport.conversations_imported) || 0,
          messages_imported: Number(rawReport.messages_imported) || 0,
        }
      : null;
  const dismissedOrigins = Array.isArray(raw.dismissedOrigins)
    ? Array.from(
        new Set(
          raw.dismissedOrigins
            .map(item => {
              try {
                return normalizeRemoteOrigin(item);
              } catch {
                return null;
              }
            })
            .filter(Boolean),
        ),
      )
    : [];
  return {
    mode: effectiveMode,
    remoteOrigin: effectiveMode === HOME_MODE_REMOTE ? remoteOrigin : null,
    remoteLabel:
      effectiveMode === HOME_MODE_REMOTE && typeof raw.remoteLabel === 'string' && raw.remoteLabel.trim()
        ? raw.remoteLabel.trim()
        : null,
    remoteNodeId:
      effectiveMode === HOME_MODE_REMOTE && typeof raw.remoteNodeId === 'string' && raw.remoteNodeId.trim()
        ? raw.remoteNodeId.trim()
        : null,
    migrationChoice: effectiveMode === HOME_MODE_REMOTE ? migrationChoice : null,
    lastImportReport,
    dismissedOrigins,
    updatedAt: Number(raw.updatedAt) || 0,
  };
}

export function getHomeModeState(explicitStorage = null) {
  const store = getStorage(explicitStorage);
  try {
    const raw = store.getItem(HOME_MODE_STORAGE_KEY);
    if (!raw) return defaultHomeModeState();
    return sanitizeState(JSON.parse(raw));
  } catch {
    return defaultHomeModeState();
  }
}

function persistState(next, explicitStorage = null) {
  const clean = sanitizeState(next);
  const store = getStorage(explicitStorage);
  try {
    store.setItem(HOME_MODE_STORAGE_KEY, JSON.stringify(clean));
  } catch {}
  for (const fn of listeners) {
    try {
      fn(clean);
    } catch {}
  }
  return clean;
}

export function subscribeHomeMode(listener, explicitStorage = null) {
  if (typeof listener !== 'function') return () => {};
  listeners.add(listener);
  try {
    listener(getHomeModeState(explicitStorage));
  } catch {}
  return () => {
    listeners.delete(listener);
  };
}

export function isRemoteHomeEligible(capabilities) {
  if (!capabilities || typeof capabilities !== 'object') return false;
  if (capabilities.node_role === 'worker') return false;
  if (capabilities.node_role === 'home') return true;
  if (capabilities.capabilities?.jarvis_home === true) return true;
  return Boolean(
    capabilities.capabilities?.catalog === true &&
      capabilities.capabilities?.persistent_execution === true,
  );
}

export function shouldPromptRemoteHomeSwitch({
  isWebRuntime = false,
  currentMode = HOME_MODE_STANDALONE,
  remoteOrigin = '',
  capabilities = null,
  connected = false,
  dismissedOrigins = [],
} = {}) {
  if (isWebRuntime) return false;
  if (currentMode !== HOME_MODE_STANDALONE) return false;
  if (!connected || !remoteOrigin) return false;
  if (!isRemoteHomeEligible(capabilities)) return false;
  let normalized;
  try {
    normalized = normalizeRemoteOrigin(remoteOrigin);
  } catch {
    return false;
  }
  const dismissed = Array.isArray(dismissedOrigins) ? dismissedOrigins : [];
  return !dismissed.includes(normalized);
}

export function shouldRouteCommandToRemoteHome(command) {
  const cmd = String(command || '').trim();
  if (!/^[a-z0-9_]+$/.test(cmd)) return false;
  if (LOCAL_ONLY_EXACT.has(cmd)) return false;
  if (LOCAL_ONLY_PREFIXES.some(prefix => cmd.startsWith(prefix))) return false;
  if (REMOTE_HOME_EXACT.has(cmd)) return true;
  return REMOTE_HOME_PREFIXES.some(prefix => cmd.startsWith(prefix));
}

export function switchToRemoteHome(
  { origin, label = null, nodeId = null, migrationChoice = MIGRATION_KEEP_LOCAL } = {},
  explicitStorage = null,
) {
  const normalizedOrigin = normalizeRemoteOrigin(origin);
  const validMigration =
    migrationChoice === MIGRATION_KEEP_LOCAL || migrationChoice === MIGRATION_PENDING_IMPORT
      ? migrationChoice
      : null;
  if (!validMigration) {
    throw new Error('MIGRATION_CHOICE_REQUIRED');
  }
  const prev = getHomeModeState(explicitStorage);
  return persistState(
    {
      ...prev,
      mode: HOME_MODE_REMOTE,
      remoteOrigin: normalizedOrigin,
      remoteLabel: typeof label === 'string' && label.trim() ? label.trim() : normalizedOrigin,
      remoteNodeId: typeof nodeId === 'string' && nodeId.trim() ? nodeId.trim() : null,
      migrationChoice: validMigration,
      lastImportReport: null,
      dismissedOrigins: prev.dismissedOrigins.filter(item => item !== normalizedOrigin),
      updatedAt: Date.now(),
    },
    explicitStorage,
  );
}

export function markRemoteHomeImportCompleted(report = {}, explicitStorage = null) {
  const prev = getHomeModeState(explicitStorage);
  if (prev.mode !== HOME_MODE_REMOTE || !prev.remoteOrigin) {
    return prev;
  }
  return persistState(
    {
      ...prev,
      migrationChoice: MIGRATION_IMPORTED,
      lastImportReport: {
        total_imported: Number(report?.total_imported) || 0,
        total_skipped: Number(report?.total_skipped) || 0,
        schedules_imported: Number(report?.schedules_imported) || 0,
        notes_imported: Number(report?.notes_imported) || 0,
        captures_imported: Number(report?.captures_imported) || 0,
        conversations_imported: Number(report?.conversations_imported) || 0,
        messages_imported: Number(report?.messages_imported) || 0,
      },
      updatedAt: Date.now(),
    },
    explicitStorage,
  );
}

export function switchToStandalone(explicitStorage = null) {
  const prev = getHomeModeState(explicitStorage);
  return persistState(
    {
      ...prev,
      mode: HOME_MODE_STANDALONE,
      remoteOrigin: null,
      remoteLabel: null,
      remoteNodeId: null,
      migrationChoice: null,
      lastImportReport: null,
      updatedAt: Date.now(),
    },
    explicitStorage,
  );
}

export function dismissRemoteHomePrompt(origin, explicitStorage = null) {
  const normalizedOrigin = normalizeRemoteOrigin(origin);
  const prev = getHomeModeState(explicitStorage);
  const nextDismissed = prev.dismissedOrigins.includes(normalizedOrigin)
    ? prev.dismissedOrigins
    : [...prev.dismissedOrigins, normalizedOrigin];
  return persistState(
    {
      ...prev,
      dismissedOrigins: nextDismissed,
      updatedAt: Date.now(),
    },
    explicitStorage,
  );
}
