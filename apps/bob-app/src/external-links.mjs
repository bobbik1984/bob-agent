const DOWNLOAD_EXT_RE = /\.(?:apk|aab|exe|msi|zip|tar|gz|tgz|7z|rar|dmg|pkg|deb|rpm|pdf|docx|xlsx|pptx|glb|gltf|mp4|mov|webm)(?:$|[?#])/i;

export function isTauriWebviewRuntime(win = typeof window !== 'undefined' ? window : null) {
  return Boolean(win && typeof win.__TAURI_INTERNALS__ !== 'undefined');
}

export function resolveExternalHttpUrl(rawHref, baseHref = 'http://tauri.localhost/', options = {}) {
  const href = String(rawHref || '').trim();
  if (!href || href.startsWith('#')) return null;
  let parsed;
  let base;
  try {
    base = new URL(baseHref);
    parsed = new URL(href, base);
  } catch {
    return null;
  }
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return null;
  if (parsed.username || parsed.password) return null;
  const sameOrigin = parsed.origin === base.origin;
  if (!sameOrigin) return parsed.href;
  const forceExternal = Boolean(options.hasDownloadAttr) || DOWNLOAD_EXT_RE.test(parsed.pathname);
  return forceExternal ? parsed.href : null;
}

async function defaultInvokeOpenExternal(url) {
  const { invoke } = await import('@tauri-apps/api/core');
  await invoke('app_open_external_url', { url });
}

export async function openExternalUrl(rawUrl, deps = {}) {
  const win = deps.win ?? (typeof window !== 'undefined' ? window : null);
  const baseHref = deps.baseHref ?? win?.location?.href ?? 'http://tauri.localhost/';
  const targetUrl = resolveExternalHttpUrl(rawUrl, baseHref, { hasDownloadAttr: true });
  if (!targetUrl) return false;
  if (deps.isTauri ?? isTauriWebviewRuntime(win)) {
    const invokeOpen = deps.invokeOpen ?? defaultInvokeOpenExternal;
    try {
      await invokeOpen(targetUrl);
      return true;
    } catch {
      // Fall through to window.open if native opener fails unexpectedly.
    }
  }
  if (typeof win?.open === 'function') {
    win.open(targetUrl, '_blank', 'noopener,noreferrer');
    return true;
  }
  return false;
}

export function installExternalLinkInterceptor(deps = {}) {
  const doc = deps.doc ?? (typeof document !== 'undefined' ? document : null);
  const win = deps.win ?? (typeof window !== 'undefined' ? window : null);
  if (!doc || !win || typeof doc.addEventListener !== 'function') return () => {};

  const onClick = (event) => {
    if (!event || event.defaultPrevented) return;
    if (event.button !== undefined && event.button !== 0) return;
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    if (!(deps.isTauri ?? isTauriWebviewRuntime(win))) return;

    const target = event.target;
    const anchor = typeof target?.closest === 'function' ? target.closest('a[href]') : null;
    if (!anchor) return;
    if (anchor.hasAttribute?.('data-bob-internal-link')) return;

    const rawHref = anchor.getAttribute?.('href') ?? anchor.href ?? '';
    const hasDownloadAttr = Boolean(anchor.hasAttribute?.('download'));
    const baseHref = deps.baseHref ?? win.location?.href ?? 'http://tauri.localhost/';
    const resolved = resolveExternalHttpUrl(rawHref, baseHref, { hasDownloadAttr });
    if (!resolved) return;

    event.preventDefault();
    event.stopPropagation();
    void openExternalUrl(resolved, { ...deps, win, baseHref, isTauri: true });
  };

  doc.addEventListener('click', onClick, true);
  return () => doc.removeEventListener('click', onClick, true);
}
