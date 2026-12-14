import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  HOME_MODE_REMOTE,
  HOME_MODE_STANDALONE,
  MIGRATION_IMPORTED,
  MIGRATION_KEEP_LOCAL,
  MIGRATION_PENDING_IMPORT,
  defaultHomeModeState,
  dismissRemoteHomePrompt,
  getHomeModeState,
  isRemoteHomeEligible,
  markRemoteHomeImportCompleted,
  shouldPromptRemoteHomeSwitch,
  shouldRouteCommandToRemoteHome,
  switchToRemoteHome,
  switchToStandalone,
} from '../src/home-mode.mjs';
import { createUnifiedInvoker, flushActiveRemoteHomeOutbox } from '../src/native-bridge.mjs';
import { createKernelBridge } from '../src/kernel-bridge.mjs';
import { createSendController } from '../src/send-controller.mjs';
import {
  isOutboxQueueableCommand,
  isRetryableRemoteHomeNetworkError,
  listRemoteHomeOutbox,
} from '../src/remote-home-outbox.mjs';
import { useJarvisHome } from '../src/composables/useJarvisHome.mjs';

const ROOT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function makeMemoryStorage() {
  const map = new Map();
  return {
    getItem: key => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => {
      map.set(key, String(value));
    },
  };
}

test('default mode is standalone and routes all commands locally', async () => {
  const store = makeMemoryStorage();
  const state = getHomeModeState(store);
  assert.equal(state.mode, HOME_MODE_STANDALONE);
  assert.equal(state.remoteOrigin, null);

  const calls = [];
  const invoke = createUnifiedInvoker({
    isTauriFn: () => true,
    invokeFn: async (cmd, args) => {
      calls.push({ cmd, args });
      return { ok: true };
    },
    httpInvokeFn: () => assert.fail('must not use web httpInvoke under Tauri'),
    getHomeModeFn: () => getHomeModeState(store),
  });

  await invoke('app_jarvis_chat', { message: 'hello' });
  await invoke('app_bootstrap', {});
  await invoke('app_model_hub_get', {});
  assert.deepEqual(
    calls.map(c => c.cmd),
    ['app_jarvis_chat', 'app_bootstrap', 'app_model_hub_get'],
  );
});

test('isRemoteHomeEligible distinguishes Home nodes from Worker-only nodes', () => {
  assert.equal(isRemoteHomeEligible({ node_role: 'home', capabilities: {} }), true);
  assert.equal(isRemoteHomeEligible({ capabilities: { jarvis_home: true } }), true);
  assert.equal(
    isRemoteHomeEligible({ capabilities: { catalog: true, persistent_execution: true } }),
    true,
  );
  assert.equal(
    isRemoteHomeEligible({
      node_role: 'worker',
      capabilities: { catalog: true, persistent_execution: true, jarvis_home: true },
    }),
    false,
  );
  assert.equal(isRemoteHomeEligible(null), false);
  assert.equal(isRemoteHomeEligible({ capabilities: { catalog: true } }), false);
});

test('shouldPromptRemoteHomeSwitch gates on runtime, connection, role, and dismissal', () => {
  const caps = { node_role: 'home', capabilities: { jarvis_home: true } };
  assert.equal(
    shouldPromptRemoteHomeSwitch({
      isWebRuntime: false,
      currentMode: HOME_MODE_STANDALONE,
      remoteOrigin: 'https://bob.example.com/',
      capabilities: caps,
      connected: true,
      dismissedOrigins: [],
    }),
    true,
  );
  assert.equal(
    shouldPromptRemoteHomeSwitch({
      isWebRuntime: true,
      currentMode: HOME_MODE_STANDALONE,
      remoteOrigin: 'https://bob.example.com',
      capabilities: caps,
      connected: true,
      dismissedOrigins: [],
    }),
    false,
  );
  assert.equal(
    shouldPromptRemoteHomeSwitch({
      isWebRuntime: false,
      currentMode: HOME_MODE_STANDALONE,
      remoteOrigin: 'https://bob.example.com',
      capabilities: { node_role: 'worker', capabilities: { catalog: true } },
      connected: true,
      dismissedOrigins: [],
    }),
    false,
  );
  assert.equal(
    shouldPromptRemoteHomeSwitch({
      isWebRuntime: false,
      currentMode: HOME_MODE_STANDALONE,
      remoteOrigin: 'https://bob.example.com',
      capabilities: caps,
      connected: true,
      dismissedOrigins: ['https://bob.example.com'],
    }),
    false,
  );
  assert.equal(
    shouldPromptRemoteHomeSwitch({
      isWebRuntime: false,
      currentMode: HOME_MODE_REMOTE,
      remoteOrigin: 'https://bob.example.com',
      capabilities: caps,
      connected: true,
      dismissedOrigins: [],
    }),
    false,
  );
});

test('switching to Remote Home routes Home commands via app_remote_home_rpc while keeping device/vault local', async () => {
  const store = makeMemoryStorage();
  assert.throws(
    () =>
      switchToRemoteHome(
        { origin: 'https://bob.example.com', migrationChoice: 'invalid_choice' },
        store,
      ),
    /MIGRATION_CHOICE_REQUIRED/,
  );

  const remoteState = switchToRemoteHome(
    {
      origin: 'https://bob.example.com/',
      label: 'VPS2 Home',
      nodeId: 'node-home-1',
      migrationChoice: MIGRATION_PENDING_IMPORT,
    },
    store,
  );
  assert.equal(remoteState.mode, HOME_MODE_REMOTE);
  assert.equal(remoteState.remoteOrigin, 'https://bob.example.com');
  assert.equal(remoteState.migrationChoice, MIGRATION_PENDING_IMPORT);

  const calls = [];
  const invoke = createUnifiedInvoker({
    isTauriFn: () => true,
    invokeFn: async (cmd, args) => {
      calls.push({ cmd, args });
      return { ok: true };
    },
    getHomeModeFn: () => getHomeModeState(store),
  });

  await invoke('app_bootstrap', {});
  await invoke('app_jarvis_chat', { text: 'plan week' });
  await invoke('app_schedule_create', { title: 'standup' });
  await invoke('app_personal_snapshot', {});
  await invoke('app_note_upsert', { id: 'n1', title: 't' });
  await invoke('app_home_archive_import', { bundle: {} });

  await invoke('app_model_hub_get', {});
  await invoke('app_model_hub_snapshot', {});
  await invoke('app_model_role_assign', { role: 'main', modelEntryId: 'openai::gpt-6.3-astra' });
  await invoke('app_models_discover', { providerId: null });
  await invoke('app_provider_key_set', { providerId: 'openai', apiKey: null, clearKey: false });
  await invoke('app_remote_node_save', { label: 'test' });
  await invoke('app_security_lock_status', {});
  await invoke('app_pairing_status', {});
  await invoke('app_online_sync', { origin: 'https://bob.example.com' });
  await invoke('app_local_archive_export', {});
  await invoke('app_remote_home_import_archive', { origin: 'https://bob.example.com' });
  await invoke('app_remote_home_stream', { origin: 'https://bob.example.com', payload: {} });

  assert.equal(calls[0].cmd, 'app_remote_home_rpc');
  assert.deepEqual(calls[0].args, {
    origin: 'https://bob.example.com',
    command: 'app_bootstrap',
    args: {},
  });
  assert.equal(calls[1].cmd, 'app_remote_home_rpc');
  assert.equal(calls[1].args.command, 'app_jarvis_chat');
  assert.equal(calls[2].cmd, 'app_remote_home_rpc');
  assert.equal(calls[2].args.command, 'app_schedule_create');
  assert.equal(calls[3].args.command, 'app_personal_snapshot');
  assert.equal(calls[4].args.command, 'app_note_upsert');
  assert.equal(calls[5].args.command, 'app_home_archive_import');

  assert.deepEqual(
    calls.slice(6).map(c => (c.cmd === 'app_remote_home_rpc' ? `remote:${c.args.command}` : c.cmd)),
    [
      'app_model_hub_get',
      'remote:app_model_hub_snapshot',
      'remote:app_model_role_assign',
      'remote:app_models_discover',
      'remote:app_provider_key_set',
      'app_remote_node_save',
      'app_security_lock_status',
      'app_pairing_status',
      'app_online_sync',
      'app_local_archive_export',
      'app_remote_home_import_archive',
      'app_remote_home_stream',
    ],
  );

  const completed = markRemoteHomeImportCompleted(
    { total_imported: 4, total_skipped: 1, messages_imported: 2 },
    store,
  );
  assert.equal(completed.mode, HOME_MODE_REMOTE);
  assert.equal(completed.migrationChoice, MIGRATION_IMPORTED);
  assert.equal(completed.lastImportReport.total_imported, 4);
  assert.equal(completed.lastImportReport.total_skipped, 1);
  assert.equal(completed.lastImportReport.messages_imported, 2);

  const reverted = switchToStandalone(store);
  assert.equal(reverted.mode, HOME_MODE_STANDALONE);
  assert.equal(reverted.remoteOrigin, null);

  calls.length = 0;
  await invoke('app_bootstrap', {});
  assert.deepEqual(calls, [{ cmd: 'app_bootstrap', args: {} }]);
});

test('dismissRemoteHomePrompt records origin and switchToRemoteHome clears dismissal', () => {
  const store = makeMemoryStorage();
  const s1 = dismissRemoteHomePrompt('https://bob.example.com/', store);
  assert.deepEqual(s1.dismissedOrigins, ['https://bob.example.com']);
  const s2 = switchToRemoteHome(
    { origin: 'https://bob.example.com', migrationChoice: MIGRATION_KEEP_LOCAL },
    store,
  );
  assert.deepEqual(s2.dismissedOrigins, []);
  assert.equal(defaultHomeModeState().mode, HOME_MODE_STANDALONE);
  assert.equal(shouldRouteCommandToRemoteHome('app_remote_home_rpc'), false);
  assert.equal(shouldRouteCommandToRemoteHome('../etc/passwd'), false);
});

test('HomeConnection.vue, home-mode.mjs, remote-home-outbox.mjs, and locale files satisfy CSS variable, zero-emoji, and i18n parity constraints', () => {
  const homeConn = fs.readFileSync(path.join(ROOT_DIR, 'src', 'HomeConnection.vue'), 'utf8');
  const homeModeJs = fs.readFileSync(path.join(ROOT_DIR, 'src', 'home-mode.mjs'), 'utf8');
  const outboxJs = fs.readFileSync(path.join(ROOT_DIR, 'src', 'remote-home-outbox.mjs'), 'utf8');
  const zh = JSON.parse(fs.readFileSync(path.join(ROOT_DIR, 'src', 'locales', 'zh-CN.json'), 'utf8'));
  const en = JSON.parse(fs.readFileSync(path.join(ROOT_DIR, 'src', 'locales', 'en-US.json'), 'utf8'));

  const styleBlock = homeConn.split('<style')[1] || '';
  assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(styleBlock), false, 'HomeConnection style must not hardcode hex colors');
  assert.equal(/rgba?\(/.test(styleBlock), false, 'HomeConnection style must not hardcode rgb/rgba colors');

  const emojiRe = /[\u{1F300}-\u{1FAFF}]/u;
  assert.equal(emojiRe.test(homeConn), false);
  assert.equal(emojiRe.test(homeModeJs), false);
  assert.equal(emojiRe.test(outboxJs), false);

  const zhHomeKeys = Object.keys(zh).filter(k => k.startsWith('homeMode')).sort();
  const enHomeKeys = Object.keys(en).filter(k => k.startsWith('homeMode')).sort();
  assert.deepEqual(zhHomeKeys, enHomeKeys);
  assert.ok(zhHomeKeys.length >= 20);
  for (const k of zhHomeKeys) {
    assert.ok(zh[k] && en[k], `locale key ${k} must be non-empty in both zh and en`);
    assert.equal(emojiRe.test(zh[k]), false);
    assert.equal(emojiRe.test(en[k]), false);
  }
});

test('useJarvisHome runJarvisTurn uses remoteHomeStream in Tauri Remote Home mode and falls back to jarvisChat', async () => {
  const store = makeMemoryStorage();
  switchToRemoteHome(
    { origin: 'https://bob.example.com', migrationChoice: MIGRATION_KEEP_LOCAL },
    store,
  );

  const deltas = [];
  let chatCalled = 0;
  const home = useJarvisHome({
    getHomeModeState: () => getHomeModeState(store),
    kernelBridge: {
      remoteHomeStream: async (origin, payload) => {
        assert.equal(origin, 'https://bob.example.com');
        assert.equal(payload.content, 'check server');
        return {
          ok: true,
          events: [
            { type: 'text_delta', text: 'Checking ' },
            { type: 'text_delta', text: 'VPS2.' },
            { type: 'done', message_id: 'm-srv-1', ok: true },
          ],
          done: { type: 'done', message_id: 'm-srv-1', ok: true },
        };
      },
      jarvisChat: async () => {
        chatCalled += 1;
        return { ok: true };
      },
    },
  });

  const res = await home.runJarvisTurn({
    sessionId: 'sess-1',
    requestId: 'req-1',
    messageId: 'msg-1',
    content: 'check server',
    onDelta: d => deltas.push(d),
  });
  assert.equal(chatCalled, 0);
  assert.deepEqual(deltas, ['Checking ', 'Checking VPS2.']);
  assert.equal(res.message_id, 'm-srv-1');

  const homeFallback = useJarvisHome({
    getHomeModeState: () => getHomeModeState(store),
    kernelBridge: {
      remoteHomeStream: async () => {
        throw new Error('HTTP_404');
      },
      jarvisChat: async args => {
        chatCalled += 1;
        assert.equal(args.content, 'fallback msg');
        return { ok: true, id: args.requestId, fallback: true };
      },
    },
  });

  const fbRes = await homeFallback.runJarvisTurn({
    sessionId: 'sess-1',
    requestId: 'req-2',
    messageId: 'msg-2',
    content: 'fallback msg',
  });
  assert.equal(chatCalled, 1);
  assert.equal(fbRes.fallback, true);
});

test('WP-H1.3 offline outbox queues network failures, keeps sendController draft clean, and never queues auth or non-queueable errors', async () => {
  const modeStore = makeMemoryStorage();
  const outboxStore = makeMemoryStorage();
  switchToRemoteHome(
    { origin: 'https://bob.example.com', migrationChoice: MIGRATION_KEEP_LOCAL },
    modeStore,
  );

  assert.equal(isOutboxQueueableCommand('app_accept'), true);
  assert.equal(isOutboxQueueableCommand('app_inbox_capture'), true);
  assert.equal(isOutboxQueueableCommand('app_jarvis_chat'), false);
  assert.equal(isOutboxQueueableCommand('app_bootstrap'), false);
  assert.equal(isRetryableRemoteHomeNetworkError(new Error('REMOTE_HOME_UNREACHABLE')), true);
  assert.equal(isRetryableRemoteHomeNetworkError(new Error('HTTP_503')), true);
  assert.equal(isRetryableRemoteHomeNetworkError(new Error('CLIENT_CREDENTIAL_INVALID')), false);
  assert.equal(isRetryableRemoteHomeNetworkError(new Error('HTTP_401')), false);
  assert.equal(isRetryableRemoteHomeNetworkError(new Error('HTTP_400')), false);

  let modeError = 'REMOTE_HOME_UNREACHABLE';
  const invoke = createUnifiedInvoker({
    isTauriFn: () => true,
    invokeFn: async () => {
      throw new Error(modeError);
    },
    getHomeModeFn: () => getHomeModeState(modeStore),
    outboxStorage: outboxStore,
  });

  const bridge = createKernelBridge(invoke, () => true);
  const controller = createSendController({
    bridge,
    createIntent: content => ({
      request_id: 'req-offline-1',
      message_id: 'msg-offline-1',
      session_id: 'sess-home',
      content,
      expected_draft_revision: 1,
    }),
  });
  controller.setDraft('buy milk on the way home');
  const receipt = await controller.send();
  assert.equal(receipt.request_id, 'req-offline-1');
  assert.equal(receipt.message_id, 'msg-offline-1');
  assert.equal(receipt.send_state, 'queued_offline');
  assert.equal(receipt.offline_queued, true);
  assert.equal(controller.snapshot().draft, '', 'draft must clear once durably queued offline');

  modeError = 'HTTP_503';
  const captureReceipt = await bridge.inboxCapture({ id: 'cap-offline-1', content: 'offline note' });
  assert.equal(captureReceipt.offline_queued, true);
  assert.equal(captureReceipt.id, 'cap-offline-1');

  const queued = listRemoteHomeOutbox({ origin: 'https://bob.example.com', storage: outboxStore });
  assert.equal(queued.length, 2);
  assert.deepEqual(
    queued.map(q => q.command),
    ['app_accept', 'app_inbox_capture'],
  );

  // Zero secrets persisted in outbox payload
  const rawJson = outboxStore.getItem('bob_remote_home_outbox_v1');
  assert.equal(rawJson.includes('Bearer'), false);
  assert.equal(rawJson.includes('apiKey'), false);

  // Auth / 400 errors must reject immediately and NOT enqueue
  modeError = 'CLIENT_CREDENTIAL_INVALID';
  await assert.rejects(
    () => bridge.inboxCapture({ id: 'cap-auth-fail', content: 'should fail' }),
    /CLIENT_CREDENTIAL_INVALID/,
  );
  modeError = 'HTTP_400';
  await assert.rejects(
    () => bridge.scheduleCreate({ id: 'sched-400', title: 'bad' }),
    /HTTP_400/,
  );

  // Non-queueable commands must reject even on network errors
  modeError = 'REMOTE_HOME_UNREACHABLE';
  await assert.rejects(() => bridge.bootstrap(), /REMOTE_HOME_UNREACHABLE/);
  await assert.rejects(
    () => bridge.jarvisChat({ sessionId: 'sess-home', requestId: 'r-j', content: 'hi' }),
    /REMOTE_HOME_UNREACHABLE/,
  );
  assert.equal(
    listRemoteHomeOutbox({ origin: 'https://bob.example.com', storage: outboxStore }).length,
    2,
  );
});

test('WP-H1.3 flushActiveRemoteHomeOutbox replays FIFO, clears duplicate-ID conflicts, and preserves remaining on failure', async () => {
  const modeStore = makeMemoryStorage();
  const outboxStore = makeMemoryStorage();
  switchToRemoteHome(
    { origin: 'https://bob.example.com', migrationChoice: MIGRATION_KEEP_LOCAL },
    modeStore,
  );

  const offlineInvoker = createUnifiedInvoker({
    isTauriFn: () => true,
    invokeFn: async () => {
      throw new Error('Failed to fetch');
    },
    getHomeModeFn: () => getHomeModeState(modeStore),
    outboxStorage: outboxStore,
  });

  await offlineInvoker('app_accept', {
    requestId: 'req-1',
    messageId: 'msg-1',
    sessionId: 's1',
    content: 'first',
  });
  await offlineInvoker('app_inbox_capture', {
    id: 'cap-2',
    content: 'second',
  });
  await offlineInvoker('app_note_upsert', {
    id: 'note-3',
    title: 'third',
    bodyMarkdown: 'body',
  });
  assert.equal(
    listRemoteHomeOutbox({ origin: 'https://bob.example.com', storage: outboxStore }).length,
    3,
  );

  // Flush: item 1 succeeds, item 2 hits idempotent ALREADY_EXISTS (should clear), item 3 hits auth error (must stop & retain)
  const replayed = [];
  const res1 = await flushActiveRemoteHomeOutbox({
    getHomeModeFn: () => getHomeModeState(modeStore),
    storage: outboxStore,
    invokeFn: async (_rpcCmd, payload) => {
      replayed.push(`${payload.command}:${payload.args.requestId || payload.args.id}`);
      if (payload.command === 'app_inbox_capture') {
        throw new Error('ALREADY_EXISTS');
      }
      if (payload.command === 'app_note_upsert') {
        throw new Error('CLIENT_CREDENTIAL_INVALID');
      }
      return { ok: true };
    },
  });
  assert.deepEqual(replayed, ['app_accept:req-1', 'app_inbox_capture:cap-2', 'app_note_upsert:note-3']);
  assert.equal(res1.flushed, 2);
  assert.equal(res1.remaining, 1);
  assert.equal(res1.stoppedBy, 'auth');
  assert.equal(res1.lastError, 'CLIENT_CREDENTIAL_INVALID');

  const remainingItems = listRemoteHomeOutbox({
    origin: 'https://bob.example.com',
    storage: outboxStore,
  });
  assert.equal(remainingItems.length, 1);
  assert.equal(remainingItems[0].id, 'note-3');
  assert.equal(remainingItems[0].attempts, 1);

  // Flush again once auth/network is restored
  const res2 = await flushActiveRemoteHomeOutbox({
    getHomeModeFn: () => getHomeModeState(modeStore),
    storage: outboxStore,
    invokeFn: async (_rpcCmd, payload) => {
      assert.equal(payload.command, 'app_note_upsert');
      assert.equal(payload.args.id, 'note-3');
      return { ok: true };
    },
  });
  assert.equal(res2.flushed, 1);
  assert.equal(res2.remaining, 0);
  assert.equal(res2.stoppedBy, null);
});
