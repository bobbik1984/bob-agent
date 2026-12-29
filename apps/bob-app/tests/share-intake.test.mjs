import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  SHARE_DELEGATION_ONCE,
  SHARE_DELEGATION_SAVED,
  SHARE_INTAKE_MAX_FILE_BYTES,
  SHARE_INTAKE_MAX_ITEMS,
  SHARE_INTAKE_WINDOW_EVENT,
  buildEphemeralShareDraft,
  buildSharePreviewSummary,
  createEphemeralShareBuffer,
  createShareIntakeController,
  formatShareByteSize,
  sanitizeShareFilename,
  subscribeShareIntakeEvent,
  validateShareIntakePayload,
} from '../src/share-intake-controller.mjs';
import { createKernelBridge } from '../src/kernel-bridge.mjs';
import { shouldRouteCommandToRemoteHome } from '../src/home-mode.mjs';

const ROOT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function samplePayload(overrides = {}) {
  return {
    batch_id: 'share-1735440000000-ab12cd34',
    received_at_ms: 1735440000000,
    source_hint: 'android_share_sheet',
    items: [
      {
        item_id: 'item-1',
        kind: 'image',
        mime_type: 'image/jpeg',
        display_name: 'facade_ref.jpg',
        text_content: null,
        staged_path: '/data/user/0/org.bobagent.nextdev/cache/share-intake-staging/share-1/item-1_facade_ref.jpg',
        size_bytes: 123456,
      },
      {
        item_id: 'item-2',
        kind: 'url',
        mime_type: 'text/plain',
        display_name: 'https://example.com/design',
        text_content: 'https://example.com/design',
        staged_path: null,
        size_bytes: 26,
      },
    ],
    ...overrides,
  };
}

test('WP-P1.4 sanitizeShareFilename strips traversal, separators, NUL bytes, and caps length', () => {
  assert.equal(sanitizeShareFilename('../../etc/passwd'), 'passwd');
  assert.equal(sanitizeShareFilename('..\\..\\secret\\facade\u0000ref.jpg'), 'facade_ref.jpg');
  assert.equal(sanitizeShareFilename('...'), 'shared_item');
  assert.equal(sanitizeShareFilename('   '), 'shared_item');
  assert.equal(sanitizeShareFilename('a:b*c?d|e.pdf'), 'a_b_c_d_e.pdf');
  const longName = `${'a'.repeat(180)}.webp`;
  const clean = sanitizeShareFilename(longName);
  assert.ok(clean.length <= 120);
  assert.ok(clean.endsWith('.webp'));
});

test('WP-P1.4 validateShareIntakePayload enforces item count, byte cap, kind, and path safety', () => {
  const valid = validateShareIntakePayload(samplePayload());
  assert.equal(valid.items.length, 2);
  assert.equal(valid.items[0].display_name, 'facade_ref.jpg');

  const tooMany = samplePayload({
    items: Array.from({ length: SHARE_INTAKE_MAX_ITEMS + 1 }, (_, i) => ({
      item_id: `item-${i + 1}`,
      kind: 'text',
      mime_type: 'text/plain',
      display_name: 'note.txt',
      text_content: 'hi',
      staged_path: null,
      size_bytes: 2,
    })),
  });
  assert.throws(() => validateShareIntakePayload(tooMany), /SHARE_INTAKE_TOO_MANY_ITEMS/);

  const tooBig = samplePayload({
    items: [
      {
        item_id: 'item-1',
        kind: 'file',
        mime_type: 'application/pdf',
        display_name: 'huge.pdf',
        text_content: null,
        staged_path: null,
        size_bytes: SHARE_INTAKE_MAX_FILE_BYTES + 1,
      },
    ],
  });
  assert.throws(() => validateShareIntakePayload(tooBig), /SHARE_INTAKE_FILE_TOO_LARGE/);

  const badPath = samplePayload({
    items: [
      {
        item_id: 'item-1',
        kind: 'file',
        mime_type: 'application/pdf',
        display_name: 'doc.pdf',
        text_content: null,
        staged_path: '/cache/share-intake-staging/../../etc/passwd',
        size_bytes: 12,
      },
    ],
  });
  assert.throws(() => validateShareIntakePayload(badPath), /SHARE_INTAKE_INVALID_PATH/);

  const badBatch = samplePayload({ batch_id: '../escape' });
  assert.throws(() => validateShareIntakePayload(badBatch), /SHARE_INTAKE_INVALID_BATCH/);

  const badKind = samplePayload({
    items: [
      {
        item_id: 'item-1',
        kind: 'binary_exec',
        mime_type: 'application/octet-stream',
        display_name: 'x.bin',
        text_content: null,
        staged_path: null,
        size_bytes: 10,
      },
    ],
  });
  assert.throws(() => validateShareIntakePayload(badKind), /SHARE_INTAKE_INVALID_KIND/);
});

test('WP-P1.4 controller never auto-saves on peek and enforces explicit saved / once / discard flows', async () => {
  const calls = [];
  let pending = samplePayload();
  const bridge = {
    available: () => true,
    shareIntakePeek: async () => {
      calls.push({ cmd: 'peek' });
      return pending;
    },
    shareIntakeConsume: async args => {
      calls.push({ cmd: 'consume', args });
      const current = pending;
      pending = null;
      if (args.delegationMode === SHARE_DELEGATION_SAVED) {
        return {
          batch_id: current.batch_id,
          delegation_mode: 'saved',
          project_id: args.projectId,
          allow_cloud_llm: false,
          local_only: true,
          sync_eligible: false,
          persisted_locally: true,
          sent_to_cloud: false,
          saved_capture_ids: ['localshare-1', 'localshare-2'],
          ephemeral_prompt_text: null,
          ephemeral_paths: [],
          items: current.items,
          cleaned_staged_files: 1,
        };
      }
      return {
        batch_id: current.batch_id,
        delegation_mode: 'once',
        project_id: null,
        allow_cloud_llm: false,
        local_only: true,
        sync_eligible: false,
        persisted_locally: false,
        sent_to_cloud: false,
        saved_capture_ids: [],
        ephemeral_prompt_text: '[facade_ref.jpg · image/jpeg · 123456 B]\nhttps://example.com/design',
        ephemeral_paths: ['/data/ephemeral-share-once/share-once-2/item-1_facade_ref.jpg'],
        items: current.items,
        cleaned_staged_files: 1,
      };
    },
    shareIntakeDiscard: async args => {
      calls.push({ cmd: 'discard', args });
      pending = null;
      return {
        batch_id: args.batchId,
        discarded: true,
        cleaned_staged_files: 1,
      };
    },
  };

  let savedReceipts = 0;
  let onceCalls = [];
  let discardedCount = 0;
  const ctrl = createShareIntakeController({
    bridge,
    onSaved: () => {
      savedReceipts += 1;
    },
    onUseOnce: payload => {
      onceCalls.push(payload);
    },
    onDiscarded: () => {
      discardedCount += 1;
    },
  });

  // 1. Peek populates sheet state ONLY — never auto-saves or auto-consumes.
  await ctrl.checkPending();
  assert.deepEqual(calls.map(c => c.cmd), ['peek']);
  assert.equal(ctrl.snapshot().pending.batch_id, 'share-1735440000000-ab12cd34');
  assert.equal(ctrl.snapshot().summary.count, 2);
  assert.equal(savedReceipts, 0);

  // 2. Explicit "Save for me" with optional project sends allowCloudLlm: false, local_only: true, sync_eligible: false.
  ctrl.setSelectedProjectId('proj-mall');
  const saveReceipt = await ctrl.chooseSave();
  await new Promise(r => setImmediate(r));
  assert.equal(saveReceipt.persisted_locally, true);
  assert.equal(saveReceipt.local_only, true);
  assert.equal(saveReceipt.sync_eligible, false);
  assert.equal(saveReceipt.sent_to_cloud, false);
  const consumeCalls = calls.filter(c => c.cmd === 'consume');
  assert.deepEqual(consumeCalls[0].args, {
    batchId: 'share-1735440000000-ab12cd34',
    delegationMode: 'saved',
    projectId: 'proj-mall',
    allowCloudLlm: false,
  });
  assert.equal(ctrl.snapshot().pending, null);
  assert.equal(ctrl.snapshot().statusNotice.kind, 'saved');
  assert.equal(ctrl.snapshot().statusNotice.sentToCloud, false);
  assert.equal(savedReceipts, 1);

  // 3. Explicit "Just this once" routes ephemeral text + ephemeralPaths without saving or syncing.
  pending = samplePayload({ batch_id: 'share-once-2' });
  await ctrl.checkPending();
  const onceResult = await ctrl.chooseOnce();
  await new Promise(r => setImmediate(r));
  assert.equal(onceResult.receipt.persisted_locally, false);
  assert.equal(onceResult.receipt.sent_to_cloud, false);
  assert.equal(onceResult.receipt.sync_eligible, false);
  const onceConsume = calls.filter(c => c.cmd === 'consume')[1];
  assert.equal(onceConsume.args.delegationMode, 'once');
  assert.equal(onceConsume.args.allowCloudLlm, false);
  assert.equal(onceConsume.args.projectId, null);
  assert.equal(onceCalls.length, 1);
  assert.ok(onceCalls[0].text.includes('https://example.com/design'));
  assert.equal(onceCalls[0].summaryLabel, 'facade_ref.jpg');
  assert.deepEqual(onceCalls[0].ephemeralPaths, ['/data/ephemeral-share-once/share-once-2/item-1_facade_ref.jpg']);
  assert.equal(ctrl.snapshot().pending, null);

  // 4. Explicit "Cancel / Discard" cleans up staged files and clears pending state.
  pending = samplePayload({ batch_id: 'share-discard-3' });
  await ctrl.checkPending();
  const discReceipt = await ctrl.chooseDiscard();
  await new Promise(r => setImmediate(r));
  assert.equal(discReceipt.discarded, true);
  assert.equal(discReceipt.cleaned_staged_files, 1);
  assert.equal(ctrl.snapshot().pending, null);
  assert.equal(discardedCount, 1);
});

test('WP-P1.4 P1-4 regression: failed save preserves pending batch for retry and rejects sync_eligible=true', async () => {
  let failOnce = true;
  let pending = samplePayload({ batch_id: 'share-retry-1' });
  const bridge = {
    available: () => true,
    shareIntakePeek: async () => pending,
    shareIntakeConsume: async () => {
      if (failOnce) {
        failOnce = false;
        throw new Error('SHARE_INTAKE_STORAGE_UNAVAILABLE');
      }
      const cur = pending;
      pending = null;
      return {
        batch_id: cur.batch_id,
        delegation_mode: 'saved',
        project_id: null,
        allow_cloud_llm: false,
        local_only: true,
        sync_eligible: false,
        persisted_locally: true,
        sent_to_cloud: false,
        saved_capture_ids: ['localshare-1'],
        ephemeral_prompt_text: null,
        ephemeral_paths: [],
        items: cur.items,
        cleaned_staged_files: 1,
      };
    },
    shareIntakeDiscard: async () => ({ batch_id: 'share-retry-1', discarded: true, cleaned_staged_files: 1 }),
  };

  const ctrl = createShareIntakeController({ bridge });
  await ctrl.checkPending();
  await assert.rejects(() => ctrl.chooseSave(), /SHARE_INTAKE_STORAGE_UNAVAILABLE/);
  assert.equal(ctrl.snapshot().pending?.batch_id, 'share-retry-1', 'failed save must retain pending batch for retry');
  assert.equal(ctrl.snapshot().error, 'SHARE_INTAKE_STORAGE_UNAVAILABLE');

  // Retrying succeeds cleanly
  const receipt = await ctrl.chooseSave();
  await new Promise(r => setImmediate(r));
  assert.equal(receipt.persisted_locally, true);
  assert.equal(ctrl.snapshot().pending, null);
  assert.equal(ctrl.snapshot().error, null);

  // Defensive P0-1 guard: reject any receipt claiming sync_eligible: true
  const leakyBridge = {
    available: () => true,
    shareIntakePeek: async () => samplePayload({ batch_id: 'share-leaky' }),
    shareIntakeConsume: async () => ({
      batch_id: 'share-leaky',
      delegation_mode: 'saved',
      sync_eligible: true,
      sent_to_cloud: false,
      persisted_locally: true,
    }),
  };
  const leakyCtrl = createShareIntakeController({ bridge: leakyBridge });
  await leakyCtrl.checkPending();
  await assert.rejects(() => leakyCtrl.chooseSave(), /SHARE_INTAKE_UNEXPECTED_CLOUD_EGRESS/);
  assert.equal(leakyCtrl.snapshot().pending?.batch_id, 'share-leaky');
});

test('WP-P1.4 P0-5 regression: "once" handoff stays strictly in memory, never enters SQLite draft or localStorage busy-queue, and clears on new/switch/close', async () => {
  const persistedDraftCalls = [];
  const persistedLocalStorageQueue = [];
  let draftValue = '';
  const ephemeral = createEphemeralShareBuffer();

  const simulateSaveViewState = (convId, draft) => {
    persistedDraftCalls.push({ convId, draft });
  };
  const simulateSwitchConversation = nextConvId => {
    simulateSaveViewState(nextConvId, draftValue);
    ephemeral.clear();
  };
  const simulateBusySend = () => {
    // Mirrors useChatSession.mjs busy-turn guard: if ephemeral share is active, refuse localStorage queue!
    if (ephemeral.get()?.text) {
      return { queued: false, fault: 'shareIntakeOnceBusyNotice' };
    }
    persistedLocalStorageQueue.push(draftValue);
    return { queued: true, fault: null };
  };

  const bridge = {
    available: () => true,
    shareIntakePeek: async () => samplePayload({ batch_id: 'share-once-ephemeral' }),
    shareIntakeConsume: async () => ({
      batch_id: 'share-once-ephemeral',
      delegation_mode: 'once',
      project_id: null,
      allow_cloud_llm: false,
      local_only: true,
      sync_eligible: false,
      persisted_locally: false,
      sent_to_cloud: false,
      saved_capture_ids: [],
      ephemeral_prompt_text: 'Confidential shared snippet for one turn only',
      ephemeral_paths: ['/data/ephemeral-share-once/share-once-ephemeral/item-1_ref.jpg'],
      items: [],
      cleaned_staged_files: 1,
    }),
  };

  const ctrl = createShareIntakeController({
    bridge,
    onUseOnce: ({ text, batch, summaryLabel, itemCount, ephemeralPaths }) => {
      ephemeral.set({ batchId: batch.batch_id, text, summaryLabel, itemCount, ephemeralPaths });
    },
  });

  await ctrl.checkPending();
  await ctrl.chooseOnce();

  // Ordinary draft MUST remain empty and zero SQLite draft saves occurred.
  assert.equal(draftValue, '');
  assert.equal(persistedDraftCalls.length, 0);
  assert.equal(ephemeral.get()?.text, 'Confidential shared snippet for one turn only');
  assert.equal(
    ephemeral.composeForTurn('Summarize this'),
    'Summarize this\n\nConfidential shared snippet for one turn only',
  );

  // Busy-turn submission MUST NOT persist one-time shared content to localStorage queue!
  const busyRes = simulateBusySend();
  assert.equal(busyRes.queued, false);
  assert.equal(busyRes.fault, 'shareIntakeOnceBusyNotice');
  assert.equal(persistedLocalStorageQueue.length, 0, 'localStorage busy queue must never store once share content');

  // Switching conversation flushes empty ordinary draft and wipes ephemeral buffer.
  simulateSwitchConversation('conv-2');
  assert.deepEqual(persistedDraftCalls, [{ convId: 'conv-2', draft: '' }]);
  assert.equal(ephemeral.get(), null);
  assert.equal(ephemeral.composeForTurn(''), '');

  // Static wiring checks on ShareIntakeSheet.vue & useChatSession.mjs:
  const sheetSrc = fs.readFileSync(path.join(ROOT_DIR, 'src', 'components', 'ShareIntakeSheet.vue'), 'utf8');
  const sessionSrc = fs.readFileSync(path.join(ROOT_DIR, 'src', 'composables', 'useChatSession.mjs'), 'utf8');
  assert.equal(sheetSrc.includes('shell.draft'), false, 'ShareIntakeSheet must never mutate persistent shell.draft');
  assert.equal(sheetSrc.includes('setDraft('), false, 'ShareIntakeSheet must never call setDraft');
  assert.ok(sheetSrc.includes('setEphemeralShareContext'), 'ShareIntakeSheet must route once handoffs to setEphemeralShareContext');

  // Verify busy-turn guard prevents enqueueQueuedMessage when ephemeralBlock is set.
  const busyIdx = sessionSrc.indexOf('if (!fromQueue && isMainTurnBusy.value)');
  assert.ok(busyIdx > 0);
  const busyWindow = sessionSrc.slice(busyIdx, busyIdx + 360);
  assert.ok(busyWindow.includes('if (ephemeralBlock)'), 'busy-turn path must guard ephemeralBlock before enqueueQueuedMessage');
  assert.ok(busyWindow.includes('shareIntakeOnceBusyNotice'));

  // Verify new local conversation creation (`submitLocalCreation`) clears ephemeralShareContext.
  const createIdx = sessionSrc.indexOf('async function submitLocalCreation');
  assert.ok(createIdx > 0);
  const createWindow = sessionSrc.slice(createIdx, createIdx + 1600);
  assert.ok(createWindow.includes('clearEphemeralShareContext()'), 'new conversation creation must clear ephemeralShareContext');

  // Verify clearEphemeralShareContext invokes shareIntakeClearEphemeral for ephemeral file cleanup.
  assert.ok(sessionSrc.includes('shareIntakeClearEphemeral'), 'clearEphemeralShareContext must clean up ephemeral-share-once files');

  // Verify queued/isolated sends do NOT clear an unrelated unsent ephemeralShareContext.
  const receiptIdx = sessionSrc.indexOf('const receipt = await controller.send();');
  assert.ok(receiptIdx > 0);
  const receiptWindow = sessionSrc.slice(receiptIdx, receiptIdx + 520);
  assert.ok(
    receiptWindow.includes('if (!isolatedPrompt)') && receiptWindow.includes('clearEphemeralShareContext()'),
    'queued/direct sends (isolatedPrompt) must not clear an unsent ephemeralShareContext',
  );
});

test('WP-P1.4 P1-5 regression: mid-peek notification rechecks reliably and second queued batch surfaces immediately after consuming batch 1', async () => {
  const queue = [
    samplePayload({ batch_id: 'share-batch-1' }),
    samplePayload({ batch_id: 'share-batch-2' }),
  ];

  // Part A: Notification arriving mid-peek must trigger a follow-up peek instead of being dropped.
  let peekCount = 0;
  let releaseFirstPeek;
  let midPeekQueue = [];
  const midPeekBridge = {
    available: () => true,
    shareIntakePeek: async () => {
      peekCount += 1;
      if (peekCount === 1) {
        return new Promise(resolve => {
          releaseFirstPeek = () => resolve(null);
        });
      }
      return midPeekQueue[0] ?? null;
    },
  };
  const midCtrl = createShareIntakeController({ bridge: midPeekBridge });
  const firstPromise = midCtrl.checkPending();
  // While first peek is in-flight, a new share arrives and triggers checkPending()!
  midPeekQueue.push(samplePayload({ batch_id: 'share-arrived-mid-peek' }));
  await midCtrl.checkPending();
  releaseFirstPeek();
  await firstPromise;
  await new Promise(r => setImmediate(r));
  assert.equal(peekCount, 2, 'notification during in-flight peek must trigger a follow-up peek');
  assert.equal(midCtrl.snapshot().pending?.batch_id, 'share-arrived-mid-peek');

  // Part B: Consuming batch 1 automatically triggers follow-up peek and surfaces batch 2!
  const seqBridge = {
    available: () => true,
    shareIntakePeek: async () => queue[0] ?? null,
    shareIntakeConsume: async ({ batchId }) => {
      const idx = queue.findIndex(b => b.batch_id === batchId);
      const removed = idx >= 0 ? queue.splice(idx, 1)[0] : null;
      return {
        batch_id: removed.batch_id,
        delegation_mode: 'saved',
        project_id: null,
        allow_cloud_llm: false,
        local_only: true,
        sync_eligible: false,
        persisted_locally: true,
        sent_to_cloud: false,
        saved_capture_ids: ['localshare-1'],
        ephemeral_prompt_text: null,
        ephemeral_paths: [],
        items: removed.items,
        cleaned_staged_files: 1,
      };
    },
  };

  const seqCtrl = createShareIntakeController({ bridge: seqBridge });
  await seqCtrl.checkPending();
  assert.equal(seqCtrl.snapshot().pending?.batch_id, 'share-batch-1');

  await seqCtrl.chooseSave();
  await new Promise(r => setImmediate(r));
  assert.equal(
    seqCtrl.snapshot().pending?.batch_id,
    'share-batch-2',
    'second queued batch must surface immediately after batch 1 is consumed',
  );
});

test('WP-P1.4 P1-5 regression: foreground event listener receives window events and cleans up async listen race after unmount', async () => {
  const listeners = new Map();
  const fakeWindow = {
    addEventListener(name, fn) {
      listeners.set(name, fn);
    },
    removeEventListener(name, fn) {
      if (listeners.get(name) === fn) listeners.delete(name);
    },
    dispatch(name) {
      listeners.get(name)?.();
    },
  };

  let received = 0;
  let resolveListen;
  let tauriUnlistened = 0;
  const dispose = subscribeShareIntakeEvent({
    win: fakeWindow,
    listenFn: () =>
      new Promise(resolve => {
        resolveListen = resolve;
      }),
    onReceive: () => {
      received += 1;
    },
  });

  fakeWindow.dispatch(SHARE_INTAKE_WINDOW_EVENT);
  assert.equal(received, 1);

  dispose();
  assert.equal(listeners.has(SHARE_INTAKE_WINDOW_EVENT), false);

  resolveListen(() => {
    tauriUnlistened += 1;
  });
  await new Promise(r => setImmediate(r));
  assert.equal(tauriUnlistened, 1, 'late-resolving Tauri listener must be unlistened immediately after unmount');

  fakeWindow.dispatch(SHARE_INTAKE_WINDOW_EVENT);
  assert.equal(received, 1);
});

test('WP-P1.4 kernelBridge maps share-intake commands and home-mode locks them strictly local-only', async () => {
  assert.equal(shouldRouteCommandToRemoteHome('app_share_intake_peek'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_share_intake_consume'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_share_intake_discard'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_share_intake_clear_ephemeral'), false);
  assert.equal(shouldRouteCommandToRemoteHome('app_share_intake_list_saved'), false);

  const calls = [];
  const bridge = createKernelBridge(
    async (command, args) => {
      calls.push({ command, args });
      return { ok: true };
    },
    () => true,
  );
  await bridge.shareIntakePeek();
  await bridge.shareIntakeConsume({
    batchId: 'share-1',
    delegationMode: 'saved',
    projectId: 'proj-1',
  });
  await bridge.shareIntakeDiscard({ batchId: 'share-1' });
  await bridge.shareIntakeClearEphemeral({ batchId: 'share-1' });
  await bridge.shareIntakeListSaved();

  assert.deepEqual(calls, [
    { command: 'app_share_intake_peek', args: {} },
    {
      command: 'app_share_intake_consume',
      args: {
        batchId: 'share-1',
        delegationMode: 'saved',
        projectId: 'proj-1',
        allowCloudLlm: false,
      },
    },
    { command: 'app_share_intake_discard', args: { batchId: 'share-1' } },
    { command: 'app_share_intake_clear_ephemeral', args: { batchId: 'share-1' } },
    { command: 'app_share_intake_list_saved', args: {} },
  ]);

  const summary = buildSharePreviewSummary(samplePayload());
  assert.equal(summary.items[0].size_label, formatShareByteSize(123456));
  const draft = buildEphemeralShareDraft(samplePayload());
  assert.ok(draft.includes('facade_ref.jpg'));
  assert.ok(draft.includes('https://example.com/design'));
});

test('WP-P1.4 ShareIntakeSheet.vue, controller, and locales enforce CSS variables only, zero emojis, and ZH/EN key parity', () => {
  const sheetSrc = fs.readFileSync(path.join(ROOT_DIR, 'src', 'components', 'ShareIntakeSheet.vue'), 'utf8');
  const ctrlSrc = fs.readFileSync(path.join(ROOT_DIR, 'src', 'share-intake-controller.mjs'), 'utf8');
  const kotlinSrc = fs.readFileSync(path.join(ROOT_DIR, 'src-tauri', 'android', 'ShareIntakePlugin.kt'), 'utf8');
  const zh = JSON.parse(fs.readFileSync(path.join(ROOT_DIR, 'src', 'locales', 'zh-CN.json'), 'utf8'));
  const en = JSON.parse(fs.readFileSync(path.join(ROOT_DIR, 'src', 'locales', 'en-US.json'), 'utf8'));

  // P1-3 cleanup check: legacy consumePendingShare must be removed from ShareIntakePlugin.kt
  assert.equal(kotlinSrc.includes('consumePendingShare'), false, 'Legacy consumePendingShare command must be removed');
  assert.ok(kotlinSrc.includes('truncateUtf8Boundary'), 'ShareIntakePlugin must truncate UTF-8 on Unicode codepoint boundaries');

  const styleBlock = sheetSrc.split('<style')[1] || '';
  assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(styleBlock), false, 'ShareIntakeSheet must not hardcode hex colors');
  assert.equal(/rgba?\(/.test(styleBlock), false, 'ShareIntakeSheet must not hardcode rgb/rgba colors');
  assert.equal(/:\s*(?:white|black|red|blue|green|gray|grey)\b/i.test(styleBlock), false, 'ShareIntakeSheet must not hardcode named colors');

  const emojiRe = /[\u{1F300}-\u{1FAFF}]/u;
  assert.equal(emojiRe.test(sheetSrc), false, 'ShareIntakeSheet must contain zero decorative emojis');
  assert.equal(emojiRe.test(ctrlSrc), false, 'share-intake-controller must contain zero decorative emojis');

  const zhKeys = Object.keys(zh).filter(k => k.startsWith('shareIntake')).sort();
  const enKeys = Object.keys(en).filter(k => k.startsWith('shareIntake')).sort();
  assert.deepEqual(zhKeys, enKeys);
  assert.ok(zhKeys.length >= 17);
  for (const key of zhKeys) {
    assert.ok(zh[key] && en[key], `Missing translation for ${key}`);
    assert.equal(emojiRe.test(zh[key]), false);
    assert.equal(emojiRe.test(en[key]), false);
  }
});
