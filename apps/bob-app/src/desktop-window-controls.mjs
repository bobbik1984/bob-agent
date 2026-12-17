import { isBobNodeRuntime } from './http-bridge.mjs';

export const DESKTOP_WELCOME_STORAGE_KEY = 'bob.desktop-welcome-done.v1';

const NON_LLM_SERVICE_IDS = new Set(['tavily', 'tinyfish']);

export function isDesktopTauriWindow(win = globalThis.window, nav = globalThis.navigator) {
  if (!win || (!win.__TAURI_INTERNALS__ && !win.__TAURI__)) {
    return false;
  }
  if (win.__BOB_NODE_RUNTIME__ === true || isBobNodeRuntime()) {
    return false;
  }
  const ua = String(nav?.userAgent || '');
  if (/android|iphone|ipad|ipod/i.test(ua)) {
    return false;
  }
  return true;
}

export function isInteractiveDragTarget(target) {
  if (!target || typeof target.closest !== 'function') {
    return false;
  }
  return Boolean(
    target.closest(
      'button, a, input, textarea, select, summary, details, [role="button"], [data-no-drag]',
    ),
  );
}

export function loadDesktopWelcomeDismissed(storage = globalThis.localStorage) {
  try {
    return storage?.getItem(DESKTOP_WELCOME_STORAGE_KEY) === '1';
  } catch {
    return false;
  }
}

export function saveDesktopWelcomeDismissed(done, storage = globalThis.localStorage) {
  try {
    if (done) {
      storage?.setItem(DESKTOP_WELCOME_STORAGE_KEY, '1');
    } else {
      storage?.removeItem(DESKTOP_WELCOME_STORAGE_KEY);
    }
    return true;
  } catch {
    return false;
  }
}

export function hasAnyConfiguredModelKey(configuredKeys) {
  if (!configuredKeys || typeof configuredKeys !== 'object') {
    return false;
  }
  return Object.entries(configuredKeys).some(
    ([id, configured]) => Boolean(configured) && !NON_LLM_SERVICE_IDS.has(id),
  );
}

export function shouldShowDesktopWelcome({
  isDesktopTauri = false,
  loading = false,
  hasConfiguredProvider = false,
  homeConfigured = false,
  dismissed = false,
} = {}) {
  return Boolean(
    isDesktopTauri && !loading && !dismissed && !hasConfiguredProvider && !homeConfigured,
  );
}

let framelessClassRefCount = 0;

export function acquireFramelessClass(doc = globalThis.document) {
  framelessClassRefCount += 1;
  doc?.documentElement?.classList?.add('is-desktop-frameless');
  return framelessClassRefCount;
}

export function releaseFramelessClass(doc = globalThis.document) {
  framelessClassRefCount = Math.max(0, framelessClassRefCount - 1);
  if (framelessClassRefCount === 0) {
    doc?.documentElement?.classList?.remove('is-desktop-frameless');
  }
  return framelessClassRefCount;
}
