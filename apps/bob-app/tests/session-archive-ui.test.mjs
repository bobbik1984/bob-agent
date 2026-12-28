import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createKernelBridge } from '../src/kernel-bridge.mjs';

const ROOT = path.resolve(import.meta.dirname, '..');

test('kernelBridge maps session archive scan, compact, list, and get RPC commands', async () => {
  const calls = [];
  const bridge = createKernelBridge(
    async (cmd, args) => {
      calls.push({ cmd, args });
      return { ok: true };
    },
    () => true,
  );
  await bridge.sessionArchiveScan('vps3', 'VPS3');
  await bridge.sessionArchiveCompact({ connectionId: 'vps3', sessionId: 'codex:123', generateDigest: true });
  await bridge.sessionArchiveList({ projectId: 'longhua_3d_models' });
  await bridge.sessionArchiveGet('codex:123');

  assert.deepEqual(
    calls.map(c => c.cmd),
    [
      'app_session_archive_scan',
      'app_session_archive_compact',
      'app_session_archive_list',
      'app_session_archive_get',
    ],
  );
});

test('NodeStorageManagerModal and DshSessions archive overview satisfy design constraints and i18n parity', () => {
  const modalSrc = fs.readFileSync(path.join(ROOT, 'src/components/NodeStorageManagerModal.vue'), 'utf8');
  const dshSrc = fs.readFileSync(path.join(ROOT, 'src/components/DshSessions.vue'), 'utf8');
  const homeSrc = fs.readFileSync(path.join(ROOT, 'src/HomeConnection.vue'), 'utf8');
  const zh = JSON.parse(fs.readFileSync(path.join(ROOT, 'src/locales/zh-CN.json'), 'utf8'));
  const en = JSON.parse(fs.readFileSync(path.join(ROOT, 'src/locales/en-US.json'), 'utf8'));

  const hexColorRe = /#[0-9a-fA-F]{3,8}\b/;
  const rgbColorRe = /\brgba?\s*\(/i;
  const emojiRe = /[\u{1F300}-\u{1FAFF}]/u;

  assert.equal(hexColorRe.test(modalSrc), false, 'NodeStorageManagerModal must not hardcode hex colors');
  assert.equal(rgbColorRe.test(modalSrc), false, 'NodeStorageManagerModal must not hardcode rgb/rgba colors');
  assert.equal(emojiRe.test(modalSrc), false, 'NodeStorageManagerModal must not contain decorative emojis');

  assert.match(dshSrc, /dsh-archive-confirm-card/);
  assert.match(dshSrc, /dsh-archive-overview-card/);
  assert.match(dshSrc, /archiveAlsoCompact = ref\(true\)/);
  assert.match(dshSrc, /\/api\/session-archive\/media\//);
  assert.match(homeSrc, /NodeStorageManagerModal/);

  for (const key of [
    'sessionArchiveConfirmTitle',
    'sessionArchiveConfirmCheck',
    'sessionArchiveBadge',
    'sessionArchiveArtifactsTitle',
    'sessionArchiveGalleryTitle',
    'sessionArchiveContinueBtn',
    'storageManagerTitle',
    'storageManagerOpenBtn',
    'storageManagerCompactSelectedBtn',
    'storageManagerSafetyNote',
  ]) {
    assert.ok(zh[key], `Missing zh-CN key: ${key}`);
    assert.ok(en[key], `Missing en-US key: ${key}`);
    assert.equal(emojiRe.test(zh[key]), false, `Emoji in zh-CN ${key}`);
    assert.equal(emojiRe.test(en[key]), false, `Emoji in en-US ${key}`);
  }
});
