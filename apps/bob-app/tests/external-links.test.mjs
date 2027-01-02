import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  resolveExternalHttpUrl,
  openExternalUrl,
  installExternalLinkInterceptor,
} from '../src/external-links.mjs';

test('resolveExternalHttpUrl opens cross-origin http(s) and apk download links while rejecting unsafe schemes', () => {
  assert.equal(
    resolveExternalHttpUrl('https://example.com/star-tracker/', 'http://tauri.localhost/'),
    'https://example.com/star-tracker/',
  );
  assert.equal(
    resolveExternalHttpUrl('https://example.com/downloads/star-tracker-0.2.1.apk', 'http://tauri.localhost/'),
    'https://example.com/downloads/star-tracker-0.2.1.apk',
  );
  assert.equal(
    resolveExternalHttpUrl('/settings', 'http://tauri.localhost/'),
    null,
  );
  assert.equal(
    resolveExternalHttpUrl('#section-1', 'http://tauri.localhost/'),
    null,
  );
  assert.equal(
    resolveExternalHttpUrl('/downloads/app.apk', 'http://tauri.localhost/'),
    'http://tauri.localhost/downloads/app.apk',
  );
  assert.equal(resolveExternalHttpUrl('javascript:alert(1)', 'http://tauri.localhost/'), null);
  assert.equal(resolveExternalHttpUrl('file:///etc/passwd', 'http://tauri.localhost/'), null);
  assert.equal(resolveExternalHttpUrl('blob:http://tauri.localhost/abc', 'http://tauri.localhost/'), null);
  assert.equal(resolveExternalHttpUrl('https://user:pass@example.com/a', 'http://tauri.localhost/'), null);
});

test('installExternalLinkInterceptor hands off external clicks in Tauri runtime and leaves web browsers untouched', async () => {
  const listeners = [];
  const doc = {
    addEventListener(type, fn, capture) {
      listeners.push({ type, fn, capture });
    },
    removeEventListener() {},
  };
  const opened = [];
  const win = {
    __TAURI_INTERNALS__: {},
    location: { href: 'http://tauri.localhost/' },
    open() {
      throw new Error('should not fall back when native opener succeeds');
    },
  };

  installExternalLinkInterceptor({
    doc,
    win,
    invokeOpen: async (u) => { opened.push(u); },
  });
  assert.equal(listeners.length, 1);
  assert.equal(listeners[0].type, 'click');
  assert.equal(listeners[0].capture, true);

  let prevented = false;
  let stopped = false;
  const fakeAnchor = {
    getAttribute(name) {
      return name === 'href' ? 'https://example.com/app-v0.2.1.apk' : null;
    },
    hasAttribute() {
      return false;
    },
  };
  listeners[0].fn({
    button: 0,
    defaultPrevented: false,
    target: { closest: (sel) => (sel === 'a[href]' ? fakeAnchor : null) },
    preventDefault() { prevented = true; },
    stopPropagation() { stopped = true; },
  });
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(prevented, true);
  assert.equal(stopped, true);
  assert.deepEqual(opened, ['https://example.com/app-v0.2.1.apk']);

  // Non-Tauri web browser runtime must NOT intercept native anchor clicks
  const webListeners = [];
  installExternalLinkInterceptor({
    doc: { addEventListener: (t, fn) => webListeners.push(fn), removeEventListener() {} },
    win: { location: { href: 'https://app.example.com/' } },
    invokeOpen: async () => { throw new Error('must not invoke outside tauri'); },
  });
  let webPrevented = false;
  webListeners[0]({
    button: 0,
    defaultPrevented: false,
    target: { closest: () => fakeAnchor },
    preventDefault() { webPrevented = true; },
    stopPropagation() {},
  });
  assert.equal(webPrevented, false);

  // openExternalUrl falls back to window.open in web browser mode
  const fallbackUrls = [];
  const ok = await openExternalUrl('https://example.com/page', {
    win: {
      location: { href: 'https://app.example.com/' },
      open: (u) => fallbackUrls.push(u),
    },
    isTauri: false,
  });
  assert.equal(ok, true);
  assert.deepEqual(fallbackUrls, ['https://example.com/page']);
});

test('Android DeviceVaultPlugin exposes openExternalUrl and registers WebView DownloadListener', () => {
  const ktPath = path.resolve('src-tauri/android/DeviceVaultPlugin.kt');
  const src = fs.readFileSync(ktPath, 'utf-8');
  assert.match(src, /fun openExternalUrl\(/);
  assert.match(src, /Intent\.ACTION_VIEW/);
  assert.match(src, /CATEGORY_BROWSABLE/);
  assert.match(src, /setDownloadListener/);
});
