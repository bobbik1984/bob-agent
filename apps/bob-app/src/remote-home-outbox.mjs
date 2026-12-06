import { normalizeRemoteOrigin } from './home-mode.mjs';

export const REMOTE_HOME_OUTBOX_STORAGE_KEY = 'bob_remote_home_outbox_v1';

export const OUTBOX_QUEUEABLE_COMMANDS = new Set([
  'app_accept',
  'app_inbox_capture',
  'app_capture_create',
  'app_schedule_create',
  'app_note_upsert',
]);

let memoryStorage = new Map();
const listeners = new Set();
const inFlightFlushes = new Map();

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

function errorMessageOf(err) {
  if (!err) return '';
  if (typeof err === 'string') return err;
  return String(err.message || err.code || err || '');
}

export function isOutboxQueueableCommand(command) {
  return OUTBOX_QUEUEABLE_COMMANDS.has(String(command || '').trim());
}

export function isRetryableRemoteHomeNetworkError(err) {
  const msg = errorMessageOf(err);
  if (!msg) return false;
  const upper = msg.toUpperCase();
  if (
    upper.includes('CLIENT_CREDENTIAL_INVALID') ||
    upper.includes('HTTP_401') ||
    upper.includes('HTTP_403') ||
    upper.includes('HTTP_400') ||
    upper.includes('ONLINE_AUTH_REQUIRED') ||
    upper.includes('REMOTE_HOME_ORIGIN_INVALID') ||
    upper.includes('REMOTE_HOME_COMMAND_FORBIDDEN') ||
    /\b40[013]\b/.test(upper)
  ) {
    return false;
  }
  return (
    upper.includes('REMOTE_HOME_UNREACHABLE') ||
    upper.includes('ONLINE_UNREACHABLE') ||
    upper.includes('NETWORK_ERROR') ||
    upper.includes('FAILED TO FETCH') ||
    upper.includes('FETCH FAILED') ||
    upper.includes('ECONNREFUSED') ||
    upper.includes('ENOTFOUND') ||
    upper.includes('ETIMEDOUT') ||
    upper.includes('TIMED OUT') ||
    upper.includes('TIMEOUT') ||
    upper.includes('HTTP_502') ||
    upper.includes('HTTP_503') ||
    upper.includes('HTTP_504') ||
    /\b50[234]\b/.test(upper)
  );
}

export function isIdempotentDuplicateError(err) {
  const upper = errorMessageOf(err).toUpperCase();
  return (
    upper.includes('ALREADY_EXISTS') ||
    upper.includes('UNIQUE CONSTRAINT') ||
    upper.includes('DUPLICATE') ||
    upper.includes('HTTP_409')
  );
}

function isAuthRejectionError(err) {
  const upper = errorMessageOf(err).toUpperCase();
  return (
    upper.includes('CLIENT_CREDENTIAL_INVALID') ||
    upper.includes('ONLINE_AUTH_REQUIRED') ||
    upper.includes('HTTP_401') ||
    upper.includes('HTTP_403') ||
    /\b40[13]\b/.test(upper)
  );
}

function sanitizeArgs(args) {
  if (!args || typeof args !== 'object' || Array.isArray(args)) return {};
  return JSON.parse(JSON.stringify(args));
}

function sanitizeEntry(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const command = String(raw.command || '').trim();
  if (!isOutboxQueueableCommand(command)) return null;
  let origin;
  try {
    origin = normalizeRemoteOrigin(raw.origin);
  } catch {
    return null;
  }
  const id = String(raw.id || '').trim();
  if (!id) return null;
  return {
    id,
    origin,
    command,
    args: sanitizeArgs(raw.args),
    createdAt: Number(raw.createdAt) || Date.now(),
    attempts: Math.max(0, Number(raw.attempts) || 0),
    lastError: typeof raw.lastError === 'string' && raw.lastError ? raw.lastError : null,
  };
}

function loadAllEntries(explicitStorage = null) {
  const store = getStorage(explicitStorage);
  try {
    const raw = store.getItem(REMOTE_HOME_OUTBOX_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.map(sanitizeEntry).filter(Boolean);
  } catch {
    return [];
  }
}

function saveAllEntries(entries, explicitStorage = null) {
  const clean = (Array.isArray(entries) ? entries : []).map(sanitizeEntry).filter(Boolean);
  const store = getStorage(explicitStorage);
  try {
    store.setItem(REMOTE_HOME_OUTBOX_STORAGE_KEY, JSON.stringify(clean));
  } catch {}
  for (const fn of listeners) {
    try {
      fn(clean);
    } catch {}
  }
  return clean;
}

export function subscribeRemoteHomeOutbox(listener, explicitStorage = null) {
  if (typeof listener !== 'function') return () => {};
  listeners.add(listener);
  try {
    listener(loadAllEntries(explicitStorage));
  } catch {}
  return () => {
    listeners.delete(listener);
  };
}

export function listRemoteHomeOutbox({ origin = null, storage = null } = {}) {
  const all = loadAllEntries(storage);
  if (!origin) return all;
  let normalized;
  try {
    normalized = normalizeRemoteOrigin(origin);
  } catch {
    return [];
  }
  return all.filter(item => item.origin === normalized);
}

export function enqueueRemoteHomeOutbox({ origin, command, args = {} } = {}, storage = null) {
  const cmd = String(command || '').trim();
  if (!isOutboxQueueableCommand(cmd)) {
    throw new Error('OUTBOX_COMMAND_NOT_QUEUEABLE');
  }
  const normalizedOrigin = normalizeRemoteOrigin(origin);
  const cleanArgs = sanitizeArgs(args);
  const derivedId = String(
    cleanArgs.requestId ||
      cleanArgs.id ||
      `${cmd}:${Date.now()}:${Math.random().toString(36).slice(2, 8)}`,
  ).trim();
  const entries = loadAllEntries(storage);
  const existing = entries.find(
    item => item.origin === normalizedOrigin && item.command === cmd && item.id === derivedId,
  );
  if (existing) {
    return existing;
  }
  const entry = sanitizeEntry({
    id: derivedId,
    origin: normalizedOrigin,
    command: cmd,
    args: cleanArgs,
    createdAt: Date.now(),
    attempts: 0,
    lastError: null,
  });
  entries.push(entry);
  saveAllEntries(entries, storage);
  return entry;
}

export function buildOfflineQueuedReceipt(command, args = {}) {
  const cmd = String(command || '').trim();
  if (cmd === 'app_accept') {
    return {
      request_id: args?.requestId ?? '',
      message_id: args?.messageId ?? '',
      send_state: 'queued_offline',
      offline_queued: true,
    };
  }
  return {
    id: args?.id ?? '',
    status: 'queued_offline',
    offline_queued: true,
  };
}

export async function flushRemoteHomeOutbox({ origin = null, invokeRemoteFn, storage = null } = {}) {
  if (typeof invokeRemoteFn !== 'function') {
    throw new Error('OUTBOX_INVOKE_FN_REQUIRED');
  }
  let targetOrigin = null;
  if (origin) {
    targetOrigin = normalizeRemoteOrigin(origin);
  }
  const lockKey = targetOrigin || '__all__';
  if (inFlightFlushes.has(lockKey)) {
    return inFlightFlushes.get(lockKey);
  }

  const run = (async () => {
    let entries = loadAllEntries(storage);
    let flushed = 0;
    let stoppedBy = null;
    let lastError = null;

    for (let i = 0; i < entries.length; i += 1) {
      const item = entries[i];
      if (targetOrigin && item.origin !== targetOrigin) continue;

      try {
        await invokeRemoteFn(item.origin, item.command, item.args);
        entries.splice(i, 1);
        i -= 1;
        flushed += 1;
        saveAllEntries(entries, storage);
      } catch (err) {
        const msg = errorMessageOf(err) || 'REMOTE_HOME_FLUSH_FAILED';
        if (isIdempotentDuplicateError(err)) {
          entries.splice(i, 1);
          i -= 1;
          flushed += 1;
          saveAllEntries(entries, storage);
          continue;
        }
        entries[i] = {
          ...item,
          attempts: item.attempts + 1,
          lastError: msg,
        };
        saveAllEntries(entries, storage);
        lastError = msg;
        if (isRetryableRemoteHomeNetworkError(err)) {
          stoppedBy = 'network';
        } else if (isAuthRejectionError(err)) {
          stoppedBy = 'auth';
        } else {
          stoppedBy = 'error';
        }
        break;
      }
    }

    const remaining = targetOrigin
      ? entries.filter(item => item.origin === targetOrigin).length
      : entries.length;
    return {
      flushed,
      remaining,
      stoppedBy,
      lastError,
    };
  })();

  inFlightFlushes.set(lockKey, run);
  try {
    return await run;
  } finally {
    if (inFlightFlushes.get(lockKey) === run) {
      inFlightFlushes.delete(lockKey);
    }
  }
}
