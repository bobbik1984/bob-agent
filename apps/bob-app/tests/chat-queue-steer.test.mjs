import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';
import { computed, nextTick, ref, watch } from 'vue';
import { compileScript, parse } from 'vue/compiler-sfc';
import {
  MAX_QUEUED_MESSAGES,
  buildSteerContinuationPrompt,
  coalesceQueuedMessages,
  enqueueQueuedMessage,
  insertQueuedMessageAt,
  loadQueueState,
  loadQueuedMessages,
  prependQueuedMessages,
  queuePreviewText,
  removeQueuedMessage,
  saveQueueState,
  saveQueuedMessages,
  takeQueuedMessage,
  updateQueuedMessage,
} from '../src/chat-queue.mjs';
import { createSendController } from '../src/send-controller.mjs';
import {
  blocksNewExecution,
  canCancelExecution,
  createExecutionController,
  executionStatusKey,
  singleFlight,
} from '../src/execution-controller.mjs';

const ROOT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SRC_DIR = path.join(ROOT_DIR, 'src');

function makeStorage() {
  const map = new Map();
  return {
    map,
    getItem: k => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: k => map.delete(k),
  };
}

function flushMicrotasks(rounds = 6) {
  return (async () => {
    for (let i = 0; i < rounds; i += 1) {
      await nextTick();
      await new Promise(r => setImmediate(r));
    }
  })();
}

function mountUseChatSession({
  localeValue = 'zh-CN',
  jarvisStopImpl = null,
  jarvisRunImpl = null,
  acceptMessageImpl = null,
  dispatchImpl = null,
  cancelImpl = null,
} = {}) {
  const source = fs
    .readFileSync(path.join(SRC_DIR, 'composables', 'useChatSession.mjs'), 'utf8')
    .replace(/^import\s+[\s\S]*?;\r?\n/gm, '')
    .replace(/\bexport\s+(?=function\s+useChatSession)/, '');

  const storage = makeStorage();
  const sentIntents = [];
  const viewStateSaves = [];
  const dispatchedRuns = [];
  const cancelledRuns = [];
  const clearedEphemeralBatches = [];
  const jarvisStoppedCalls = [];
  const jarvisStreaming = ref(false);
  let seq = 0;

  const kernelBridge = {
    available: () => true,
    prewarm: async () => {},
    acceptMessage: async intent => {
      sentIntents.push(intent);
      if (acceptMessageImpl) return acceptMessageImpl(intent);
      return {
        request_id: intent.request_id,
        message_id: intent.message_id,
        offline_queued: false,
      };
    },
    startExecution: async receipt => {
      dispatchedRuns.push(receipt);
      if (dispatchImpl) return dispatchImpl(receipt);
      return {
        id: `exec-${++seq}`,
        request_id: receipt.request_id,
        message_id: receipt.message_id,
        status: 'completed',
      };
    },
    cancelExecution: async executionId => {
      cancelledRuns.push(executionId);
      if (cancelImpl) return cancelImpl(executionId);
      return { id: executionId, status: 'cancelled' };
    },
    history: async () => [],
    readiness: async () => ({ mode: 'direct_provider', execution_available: true }),
    executions: async () => [],
    catalog: async () => null,
    pairingStatus: async () => null,
    syncHome: async () => 'sync_checked',
    saveViewState: async payload => {
      viewStateSaves.push(payload);
    },
    shareIntakeClearEphemeral: async ({ batchId }) => {
      clearedEphemeralBatches.push(batchId);
      return { ok: true };
    },
  };

  const jarvisHome = {
    jarvisStreaming,
    activeWorkerTasks: ref([]),
    stopJarvisTurn: async args => {
      jarvisStoppedCalls.push(args);
      if (jarvisStopImpl) return jarvisStopImpl(args, jarvisStreaming);
      jarvisStreaming.value = false;
      return { ok: true };
    },
    runJarvisTurn: async args => {
      if (jarvisRunImpl) return jarvisRunImpl(args, jarvisStreaming);
      return {
        id: `jarvis-${++seq}`,
        request_id: args.requestId,
        message_id: args.messageId,
        status: 'completed',
      };
    },
  };

  const fn = new Function(
    'ref',
    'computed',
    'watch',
    'nextTick',
    'normalizePrimaryDrawer',
    'markRecentProject',
    'isBobNodeRuntime',
    'loadClientState',
    'saveClientState',
    'chooseStartupConversation',
    'loadWorkspacePanelsPref',
    'resolveAssistantFirstStartup',
    'saveWorkspacePanelsPref',
    'classifyUniversalDrop',
    'detectQuickTodoPrefix',
    'createLayoutState',
    'kernelBridge',
    'getHomeModeState',
    'HOME_MODE_REMOTE',
    'createSendController',
    'buildSteerContinuationPrompt',
    'coalesceQueuedMessages',
    'enqueueQueuedMessage',
    'insertQueuedMessageAt',
    'loadQueueState',
    'loadQueuedMessages',
    'prependQueuedMessages',
    'queuePreviewText',
    'removeQueuedMessage',
    'saveQueueState',
    'saveQueuedMessages',
    'takeQueuedMessage',
    'updateQueuedMessage',
    'buildHarnessEffortOptions',
    'buildHarnessModelOptions',
    'deriveConversationTitle',
    'isAbsoluteWorkspacePath',
    'mapCreationErrorKey',
    'splitParentAndSlug',
    'createExecutionController',
    'canCancelExecution',
    'executionStatusKey',
    'singleFlight',
    'blocksNewExecution',
    'localStorage',
    'crypto',
    `${source}\nreturn useChatSession;`,
  );

  let uuidSeq = 0;
  const factory = fn(
    ref,
    computed,
    watch,
    nextTick,
    d => d,
    () => {},
    () => true,
    () => ({ selectedConversation: null, blankDraft: '' }),
    () => {},
    () => null,
    () => false,
    () => ({ initialSessionId: 'conv-1', resumeTarget: null }),
    () => {},
    () => ({ intent: 'chat' }),
    () => false,
    () => ({ layoutMode: 'desktop', terminalKind: 'desktop', aspect: 'wide', isCompact: false }),
    kernelBridge,
    () => ({ mode: 'standalone' }),
    'remote_home',
    createSendController,
    buildSteerContinuationPrompt,
    coalesceQueuedMessages,
    enqueueQueuedMessage,
    insertQueuedMessageAt,
    key => loadQueueState(key, storage),
    key => loadQueuedMessages(key, storage),
    prependQueuedMessages,
    queuePreviewText,
    removeQueuedMessage,
    (key, state) => saveQueueState(key, state, storage),
    (key, list) => saveQueuedMessages(key, list, storage),
    takeQueuedMessage,
    updateQueuedMessage,
    () => [],
    () => [],
    () => '',
    () => true,
    () => ({ key: 'err', detail: '' }),
    () => null,
    createExecutionController,
    canCancelExecution,
    executionStatusKey,
    singleFlight,
    blocksNewExecution,
    storage,
    { randomUUID: () => `uuid-${++uuidSeq}` },
  );

  const shell = factory({
    t: k => k,
    locale: ref(localeValue),
    modelHub: ref({ state: { remote_nodes: [] } }),
    loadModelHub: async () => {},
    loadPersonalOps: async () => {},
    jarvisHome,
  });

  shell.sessionId.value = 'conv-1';
  shell.assistantConversationId.value = 'conv-assistant';
  shell.loading.value = false;
  shell.readiness.value = { mode: 'direct_provider', execution_available: true };

  return {
    shell,
    ready: flushMicrotasks(2),
    storage,
    sentIntents,
    viewStateSaves,
    dispatchedRuns,
    cancelledRuns,
    jarvisStreaming,
    jarvisStoppedCalls,
    clearedEphemeralBatches,
  };
}

test('1. Pure queue helpers: takeQueuedMessage, updateQueuedMessage, buildSteerContinuationPrompt, and backward compatibility', () => {
  let list = [];
  list = enqueueQueuedMessage(list, { id: 'q1', text: 'First item' });
  list = enqueueQueuedMessage(list, { id: 'q2', text: 'Second item' });
  list = enqueueQueuedMessage(list, { id: 'q3', text: 'Third item', attachments: [{ name: 'doc.pdf' }] });
  assert.equal(list.length, 3);
  assert.equal(MAX_QUEUED_MESSAGES, 10);

  // takeQueuedMessage extracts ONLY the requested id while preserving order of others
  const taken = takeQueuedMessage(list, 'q2');
  assert.equal(taken.item?.id, 'q2');
  assert.equal(taken.item?.text, 'Second item');
  assert.deepEqual(taken.rest.map(x => x.id), ['q1', 'q3']);
  assert.equal(list.length, 3, 'takeQueuedMessage must not mutate input array');

  const missing = takeQueuedMessage(list, 'nonexistent');
  assert.equal(missing.item, null);
  assert.deepEqual(missing.rest.map(x => x.id), ['q1', 'q2', 'q3']);

  // updateQueuedMessage edits in place and drops empty text-only items
  const edited = updateQueuedMessage(list, 'q1', '  Updated first item  ');
  assert.equal(edited[0].text, 'Updated first item');
  assert.equal(edited.length, 3);

  const dropped = updateQueuedMessage(edited, 'q1', '   ');
  assert.deepEqual(dropped.map(x => x.id), ['q2', 'q3']);

  // Item with attachments survives empty text edit
  const keptAttachment = updateQueuedMessage(dropped, 'q3', '   ');
  assert.equal(keptAttachment.length, 2);
  assert.equal(keptAttachment[1].id, 'q3');
  assert.equal(keptAttachment[1].text, '');

  // buildSteerContinuationPrompt wraps honestly as interrupt-and-continue (never fake system/mid-stream injection)
  const zhPrompt = buildSteerContinuationPrompt('改为只输出表格', {
    priorPrompt: '写一份完整的调研报告',
    isChinese: true,
  });
  assert.ok(zhPrompt.includes('中断并续接'));
  assert.ok(zhPrompt.includes('写一份完整的调研报告'));
  assert.ok(zhPrompt.includes('改为只输出表格'));
  assert.equal(/\[SYSTEM\]|原生运行中注入/i.test(zhPrompt), false);

  const enPrompt = buildSteerContinuationPrompt('Switch to a concise bullet list', {
    priorPrompt: 'Write a 20-page architecture essay',
    isChinese: false,
  });
  assert.ok(enPrompt.includes('Interrupt & Continue'));
  assert.ok(enPrompt.includes('Write a 20-page architecture essay'));
  assert.ok(enPrompt.includes('Switch to a concise bullet list'));
  assert.equal(/\[SYSTEM\]|mid-run injection/i.test(enPrompt), false);

  assert.equal(buildSteerContinuationPrompt('   '), '');
});

test('2. Busy -> normal send queues; Stop terminates active turn and preserves & pauses queue without auto-flushing', async () => {
  const { shell, ready, storage, sentIntents, jarvisStreaming, jarvisStoppedCalls } = mountUseChatSession();
  await ready;

  // Turn is busy
  jarvisStreaming.value = true;
  assert.equal(shell.isMainTurnBusy.value, true);

  // Normal send while busy queues messages instead of sending immediately
  shell.setComposerDraft('Queued task A');
  await shell.send();
  shell.setComposerDraft('Queued task B');
  await shell.send();

  assert.equal(sentIntents.length, 0);
  assert.equal(shell.queuedMessages.value.length, 2);
  assert.equal(shell.queuePaused.value, false);
  assert.equal(loadQueuedMessages('bob-main-queue:conv-1', storage).length, 2);

  // User clicks Stop: terminates active run and pauses queue (does NOT auto-flush on idle!)
  await shell.stopMainTurn();
  await flushMicrotasks();

  assert.equal(jarvisStoppedCalls.length, 1);
  assert.equal(shell.isMainTurnBusy.value, false);
  assert.equal(shell.queuePaused.value, true);
  assert.equal(shell.queuedMessages.value.length, 2);
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Queued task A', 'Queued task B']);
  assert.equal(sentIntents.length, 0, 'Stop must never auto-flush queued items when turn stops');

  shell.disposeChatSession();
});

test('3. Per-item steerQueuedMessage extracts ONLY selected item, interrupts turn, dispatches once on idle, and keeps remaining items paused', async () => {
  // Part A: synchronous stop settle
  {
    const { shell, ready, sentIntents, jarvisStreaming, jarvisStoppedCalls } = mountUseChatSession({
      localeValue: 'zh-CN',
    });
    await ready;
    shell.messages.value = [{ id: 'm0', role: 'user', content: '原始长任务指令' }];
    jarvisStreaming.value = true;

    shell.setComposerDraft('排队项 1');
    await shell.send();
    shell.setComposerDraft('排队项 2（需要立即介入）');
    await shell.send();
    shell.setComposerDraft('排队项 3');
    await shell.send();
    assert.equal(shell.queuedMessages.value.length, 3);

    const targetId = shell.queuedMessages.value[1].id;
    await shell.steerQueuedMessage(targetId);
    await flushMicrotasks();

    assert.equal(jarvisStoppedCalls.length, 1);
    assert.equal(sentIntents.length, 1, 'must dispatch selected steer item exactly once (no double send)');
    assert.ok(sentIntents[0].content.includes('中断并续接'));
    assert.ok(sentIntents[0].content.includes('原始长任务指令'));
    assert.ok(sentIntents[0].content.includes('排队项 2（需要立即介入）'));
    assert.equal(sentIntents[0].content.includes('排队项 1'), false);
    assert.equal(sentIntents[0].content.includes('排队项 3'), false);

    // Remaining items stay intact and paused even after steered turn finishes!
    assert.equal(shell.pendingSteerItem.value, null);
    assert.equal(shell.queuePaused.value, true);
    assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['排队项 1', '排队项 3']);

    shell.disposeChatSession();
  }

  // Part B: async stop settle (turn remains busy after stop call until remote cancel completes)
  {
    const { shell, ready, sentIntents, jarvisStreaming } = mountUseChatSession({
      localeValue: 'en-US',
      jarvisStopImpl: async () => {
        // Keep jarvisStreaming true to simulate async cancellation settle
        return { ok: true };
      },
    });
    await ready;
    shell.messages.value = [{ id: 'm0', role: 'user', content: 'Generate full report' }];
    jarvisStreaming.value = true;

    shell.setComposerDraft('Keep for later');
    await shell.send();
    shell.setComposerDraft('Urgent pivot');
    await shell.send();

    const urgentId = shell.queuedMessages.value[1].id;
    await shell.steerQueuedMessage(urgentId);
    await flushMicrotasks();

    // Still busy -> has not sent yet, pendingSteerItem holds ONLY the urgent item
    assert.equal(sentIntents.length, 0);
    assert.equal(shell.pendingSteerItem.value?.id, urgentId);
    assert.equal(shell.queuePaused.value, true);
    assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Keep for later']);

    // Active turn finishes cancelling -> busy flips false -> dispatches pending steer once!
    jarvisStreaming.value = false;
    await flushMicrotasks();

    assert.equal(sentIntents.length, 1);
    assert.ok(sentIntents[0].content.includes('Interrupt & Continue'));
    assert.ok(sentIntents[0].content.includes('Urgent pivot'));
    assert.equal(shell.pendingSteerItem.value, null);
    assert.equal(shell.queuePaused.value, true);
    assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Keep for later']);

    shell.disposeChatSession();
  }
});

test('4. Per-item sendQueuedItemNow sends ONLY selected item when idle/paused and keeps remaining items intact; edit, delete & resume work cleanly', async () => {
  const { shell, ready, sentIntents, jarvisStreaming } = mountUseChatSession();
  await ready;

  jarvisStreaming.value = true;
  shell.setComposerDraft('Item Alpha');
  await shell.send();
  shell.setComposerDraft('Item Beta');
  await shell.send();
  shell.setComposerDraft('Item Gamma');
  await shell.send();

  // Pause queue via Stop
  await shell.stopMainTurn();
  await flushMicrotasks();
  assert.equal(shell.queuePaused.value, true);

  // Per-item Edit inline
  const betaId = shell.queuedMessages.value[1].id;
  shell.saveEditedQueuedMessage(betaId, 'Item Beta (Edited)');
  assert.equal(shell.queuedMessages.value[1].text, 'Item Beta (Edited)');

  // Per-item Send Now on Beta ONLY (while idle/paused)
  const sentOk = await shell.sendQueuedItemNow(betaId);
  await flushMicrotasks();
  assert.equal(sentOk, true);
  assert.equal(sentIntents.length, 1);
  assert.equal(sentIntents[0].content, 'Item Beta (Edited)');
  assert.equal(shell.queuePaused.value, true, 'remaining queued items must stay paused');
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Item Alpha', 'Item Gamma']);

  // Per-item Delete on Alpha
  const alphaId = shell.queuedMessages.value[0].id;
  shell.removeQueuedMessageById(alphaId);
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Item Gamma']);

  // Resume / Send All flushes remaining paused item and unpauses
  await shell.resumeQueuedMessages();
  await flushMicrotasks();
  assert.equal(sentIntents.length, 2);
  assert.equal(sentIntents[1].content, 'Item Gamma');
  assert.equal(shell.queuedMessages.value.length, 0);
  assert.equal(shell.queuePaused.value, false);

  shell.disposeChatSession();
});

test('5. P0-5 invariant: ephemeralShareContext never enters localStorage queue and queued/steer/sendNow sends never clear unsent ephemeralShareContext or user draft', async () => {
  const { shell, ready, storage, sentIntents, jarvisStreaming, clearedEphemeralBatches } = mountUseChatSession();
  await ready;

  jarvisStreaming.value = true;
  shell.setComposerDraft('Normal queued 1');
  await shell.send();
  shell.setComposerDraft('Normal queued 2');
  await shell.send();

  // Set one-time ephemeral share context + unsent composer draft while busy
  shell.setEphemeralShareContext({
    batchId: 'share-once-p05',
    text: 'One-time confidential note',
    summaryLabel: 'secret.txt',
    itemCount: 1,
    ephemeralPaths: ['/tmp/ephemeral/secret.txt'],
  });
  shell.setComposerDraft('Draft referencing secret');

  // Attempting to send while busy with ephemeralShareContext MUST refuse queuing!
  await shell.send();
  assert.equal(shell.fault.value, 'shareIntakeOnceBusyNotice');
  assert.equal(shell.queuedMessages.value.length, 2);
  const rawStored = storage.getItem('bob-main-queue:conv-1') || '';
  assert.equal(rawStored.includes('One-time confidential note'), false);

  // Per-item Steer on queued item 1 MUST NOT clear ephemeralShareContext or user draft!
  const q1Id = shell.queuedMessages.value[0].id;
  await shell.steerQueuedMessage(q1Id);
  await flushMicrotasks();
  assert.equal(sentIntents.length, 1);
  assert.equal(shell.ephemeralShareContext.value?.batchId, 'share-once-p05');
  assert.equal(clearedEphemeralBatches.length, 0);
  assert.equal(shell.draft.value, 'Draft referencing secret');

  // Per-item Send Now on queued item 2 MUST NOT clear ephemeralShareContext or user draft!
  const q2Id = shell.queuedMessages.value[0].id;
  await shell.sendQueuedItemNow(q2Id);
  await flushMicrotasks();
  assert.equal(sentIntents.length, 2);
  assert.equal(shell.ephemeralShareContext.value?.batchId, 'share-once-p05');
  assert.equal(clearedEphemeralBatches.length, 0);
  assert.equal(shell.draft.value, 'Draft referencing secret');

  shell.disposeChatSession();
});

test('6. DshSessions remote queue aligns per-item Steer, Stop-Pause, Send Now, Edit, and Delete', async () => {
  const vue = fs.readFileSync(path.join(SRC_DIR, 'components', 'DshSessions.vue'), 'utf8');
  const script = vue.split('<script setup>')[1].split('</script>')[0].replace(/^\s*import .*;\r?\n/gm, '');
  const store = makeStorage();
  const promptCalls = [];
  const cancelCalls = [];

  const ctx = {
    kernelBridge: {
      dshPage: async (c, s) => ({
        address: { connection_id: c, session_id: s },
        messages: [{ sequence: 1, role: 'user', text: 'Run full test suite' }],
        cursor: 1,
        before: 1,
        has_more: false,
      }),
      nativeEvents: async () => ({ events: [], snapshots: [], cursor: 0, epoch: '' }),
      dshLive: async () => ({ address: { connection_id: 'node-1', session_id: 'session-1' }, status: 'live', active: false, cursor: 1, messages: [] }),
      dshList: async () => [{ id: 'session-1', running: false }],
      dshPrompt: async (cid, sid, text, rid) => {
        promptCalls.push({ cid, sid, text, rid });
        return { status: 'accepted', session_id: sid, request_id: rid };
      },
      dshCancel: async (cid, sid) => {
        cancelCalls.push({ cid, sid });
        return { address: { connection_id: cid, session_id: sid }, status: 'idle' };
      },
    },
    ref,
    computed,
    watch,
    onUnmounted: () => {},
    nextTick,
    provide: () => {},
    inject: (_k, fb) => fb,
    defineProps: () => ({ nodes: [], target: null }),
    useI18n: () => ({ t: k => k, locale: ref('zh-CN') }),
    localStorage: store,
    crypto: { randomUUID: () => `rid-${promptCalls.length + 1}` },
    setTimeout: () => 0,
    clearTimeout: () => {},
    Date,
    artifactPath: x => x,
    isNotAcceptedReceipt: () => false,
    unconfirmActivity: a => a,
    settleNativeActivity: a => a,
    orderedNativeActivities: () => [],
    waitingNativeApproval: () => false,
    createChatScroll: () => ({ reset() {}, bind() {}, scroll() {}, bottom() {}, dispose() {}, following: true }),
    readingCache: { get: async () => null, put: async () => {} },
    readingKey: (c, s) => `${c}:${s}`,
    connectionPrefix: c => c,
    isTestOrScratchSession: () => false,
    resolveRemoteSessionTitle: () => '',
    createPersistentPreviewCache: () => ({ peek: async () => null, get: async () => null, clear: () => {} }),
    extractSessionArtifacts: () => [],
    CHUNK_UPLOAD_THRESHOLD: 1024 * 1024,
    MAX_ATTACHMENT_BYTES: 10 * 1024 * 1024,
    bytesToBase64: () => '',
    prepareAttachmentBinary: async f => f,
    uploadAttachmentChunks: async () => ({}),
    buildHarnessEffortOptions: () => [],
    buildHarnessModelOptions: () => [],
    resolveModelLabel: (_h, m) => m,
    resolveEffortLabel: e => e,
    loadQueueState: k => loadQueueState(k, store),
    saveQueueState: (k, s) => saveQueueState(k, s, store),
    loadQueuedMessages: k => loadQueuedMessages(k, store),
    saveQueuedMessages: (k, l) => saveQueuedMessages(k, l, store),
    enqueueQueuedMessage,
    insertQueuedMessageAt,
    removeQueuedMessage,
    takeQueuedMessage,
    updateQueuedMessage,
    buildSteerContinuationPrompt,
    coalesceQueuedMessages,
    queuePreviewText,
    Error, Map, Set, Array, Object, String, Boolean, Number, Math, JSON, Promise, RegExp,
  };

  vm.runInContext(
    `${script}\nglobalThis.__dsh = { open, connection, selected, draft, attachments, error, notice, pending, awaitingReply, send, replying, nodeActivity, isRemoteBusy, queuedMessages, remoteQueuePaused, remotePendingSteer, stopDsh, steerRemoteQueuedMessage, sendRemoteQueuedItemNow, startEditRemoteQueuedItem, saveEditRemoteQueuedItem, editingRemoteQueueText, removeRemoteQueuedItem, resumeRemoteQueue };`,
    vm.createContext(ctx),
  );

  ctx.__dsh.connection.value = 'node-1';
  await flushMicrotasks(2);
  await ctx.__dsh.open({ id: 'session-1', title: 'Remote Task' });
  await flushMicrotasks(2);

  // Simulate busy remote turn
  ctx.__dsh.replying.value = true;
  ctx.__dsh.nodeActivity.value = { running: true, at: Date.now() };
  assert.equal(ctx.__dsh.isRemoteBusy.value, true);

  ctx.__dsh.draft.value = 'Remote queue 1';
  await ctx.__dsh.send();
  ctx.__dsh.draft.value = 'Remote queue 2';
  await ctx.__dsh.send();
  assert.equal(ctx.__dsh.queuedMessages.value.length, 2);
  assert.equal(promptCalls.length, 0);

  // Stop pauses queue without auto-flushing
  await ctx.__dsh.stopDsh();
  await flushMicrotasks();
  assert.equal(cancelCalls.length, 1);
  assert.equal(ctx.__dsh.remoteQueuePaused.value, true);
  assert.equal(ctx.__dsh.queuedMessages.value.length, 2);
  assert.equal(promptCalls.length, 0);

  // Per-item Edit + Send Now on item 2 only
  const secondItem = ctx.__dsh.queuedMessages.value[1];
  ctx.__dsh.startEditRemoteQueuedItem(secondItem);
  ctx.__dsh.editingRemoteQueueText.value = 'Remote queue 2 edited';
  ctx.__dsh.saveEditRemoteQueuedItem(secondItem.id);

  await ctx.__dsh.sendRemoteQueuedItemNow(secondItem.id);
  await flushMicrotasks();
  assert.equal(promptCalls.length, 1);
  assert.equal(promptCalls[0].text, 'Remote queue 2 edited');
  assert.equal(ctx.__dsh.queuedMessages.value.length, 1);
  assert.equal(ctx.__dsh.remoteQueuePaused.value, true);
  // P1-6: awaitingReply is STILL active from item 2's accepted send (NO manual clearing!)
  assert.ok(ctx.__dsh.awaitingReply.value);
  assert.equal(ctx.__dsh.isRemoteBusy.value, true);

  // Steer while awaitingReply is active: stopDsh -> settleDshIdle clears awaitingReply & auto-dispatches steer!
  const firstId = ctx.__dsh.queuedMessages.value[0].id;
  await ctx.__dsh.steerRemoteQueuedMessage(firstId);
  await flushMicrotasks();
  assert.equal(cancelCalls.length, 2);
  assert.equal(promptCalls.length, 2);
  assert.ok(promptCalls[1].text.includes('中断并续接'));
  assert.ok(promptCalls[1].text.includes('Remote queue 1'));
  assert.equal(ctx.__dsh.queuedMessages.value.length, 0);
});

test('7. Honest technical limitation disclosure, SFC compilation, CSS Variables only, zero emojis, and ZH/EN i18n parity', () => {
  const zh = JSON.parse(fs.readFileSync(path.join(SRC_DIR, 'locales', 'zh-CN.json'), 'utf8'));
  const en = JSON.parse(fs.readFileSync(path.join(SRC_DIR, 'locales', 'en-US.json'), 'utf8'));
  assert.deepEqual(Object.keys(zh).sort(), Object.keys(en).sort(), 'ZH and EN locale keys must be 100% symmetric');

  // Exact mandatory honest technical limitation disclosure strings
  assert.equal(
    zh.chatQueueSteerDisclaimer,
    '采用中断后携带上下文续接，暂非原生运行中注入；已提交给外部服务的生成任务可能继续运行。',
  );
  assert.equal(
    en.chatQueueSteerDisclaimer,
    'Steer interrupts the active turn and continues with context (not native mid-run injection); generation already submitted to external providers may continue running.',
  );

  const requiredKeys = [
    'chatQueueRegionAria',
    'chatQueuePendingCount',
    'chatQueuePausedCount',
    'chatQueueSteeringBadge',
    'chatQueueSteerNow',
    'chatQueueSendItemNow',
    'chatQueueResumeAll',
    'chatQueueEdit',
    'chatQueueDelete',
    'chatQueueSaveEdit',
    'chatQueueCancelEdit',
    'chatQueueEditInputAria',
    'chatQueueClear',
    'chatQueueSteerDisclaimer',
  ];
  const emojiRe = /\p{Extended_Pictographic}/u;
  for (const key of requiredKeys) {
    assert.ok(String(zh[key] || '').trim().length > 0, `zh-CN missing ${key}`);
    assert.ok(String(en[key] || '').trim().length > 0, `en-US missing ${key}`);
    assert.equal(emojiRe.test(zh[key]), false, `zh-CN ${key} must not contain emoji`);
    assert.equal(emojiRe.test(en[key]), false, `en-US ${key} must not contain emoji`);
  }

  for (const rel of [
    'components/PrimaryChatPane.vue',
    'components/DshSessions.vue',
  ]) {
    const src = fs.readFileSync(path.join(SRC_DIR, rel), 'utf8');
    const { descriptor } = parse(src, { filename: rel });
    const compiled = compileScript(descriptor, { id: rel, inlineTemplate: true });
    assert.ok(compiled.content, `${rel} must compile cleanly`);
    const unresolved = [...new Set([...compiled.content.matchAll(/_ctx\.([a-zA-Z0-9_]+)/g)].map(m => m[1]))];
    assert.deepEqual(unresolved, [], `${rel} must not have unresolved template bindings: ${unresolved.join(', ')}`);

    assert.ok(src.includes('chatQueueSteerNow'), `${rel} must render per-item Steer action`);
    assert.ok(src.includes('chatQueueSendItemNow'), `${rel} must render per-item Send Now action`);
    assert.ok(src.includes('chatQueuePausedCount'), `${rel} must render paused queue badge`);
    assert.ok(src.includes('chatQueueSteerDisclaimer'), `${rel} must render honest limitation disclosure`);

    const styleBlocks = src.match(/<style[^>]*>([\s\S]*?)<\/style>/g) || [];
    for (const block of styleBlocks) {
      assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(block), false, `${rel} must not hardcode hex colors`);
      assert.equal(/\b(?:rgb|rgba|hsl|hsla|oklch)\s*\(/i.test(block), false, `${rel} must not hardcode rgb/hsl/oklch colors`);
    }
    assert.equal(emojiRe.test(src), false, `${rel} must contain zero decorative emojis`);
  }

  // chat-queue.mjs must also contain zero emojis
  const queueSrc = fs.readFileSync(path.join(SRC_DIR, 'chat-queue.mjs'), 'utf8');
  assert.equal(emojiRe.test(queueSrc), false, 'chat-queue.mjs must contain zero decorative emojis');
});

function mountDshForRegression({
  dshPromptImpl = null,
  dshCancelImpl = null,
  dshListImpl = null,
  isNotAcceptedImpl = null,
  dshQueueGetImpl = null,
  dshQueueSetImpl = null,
  dshQueueDispatchImpl = null,
} = {}) {
  const vue = fs.readFileSync(path.join(SRC_DIR, 'components', 'DshSessions.vue'), 'utf8');
  const script = vue.split('<script setup>')[1].split('</script>')[0].replace(/^\s*import .*;\r?\n/gm, '');
  const store = makeStorage();
  const promptCalls = [];
  const cancelCalls = [];

  const beforeUnmountHooks = [];
  const unmountHooks = [];
  const ctx = {
    kernelBridge: {
      dshPage: async (c, s) => ({
        address: { connection_id: c, session_id: s },
        messages: [{ sequence: 1, role: 'user', text: 'Prior prompt' }],
        cursor: 1,
        before: 1,
        has_more: false,
      }),
      nativeEvents: async () => ({ events: [], snapshots: [], cursor: 0, epoch: '' }),
      dshLive: async (c, s) => ({
        address: { connection_id: c, session_id: s },
        status: 'live',
        active: false,
        cursor: 1,
        messages: [],
      }),
      dshList: async () =>
        dshListImpl
          ? dshListImpl()
          : [{ id: 'session-1', running: false }, { id: 'session-2', running: false }],
      dshPrompt: async (cid, sid, text, rid, att) => {
        promptCalls.push({ cid, sid, text, rid, att });
        if (dshPromptImpl) return dshPromptImpl(cid, sid, text, rid, att);
        return { status: 'accepted', session_id: sid, request_id: rid };
      },
      dshCancel: async (cid, sid) => {
        cancelCalls.push({ cid, sid });
        if (dshCancelImpl) return dshCancelImpl(cid, sid);
        return { address: { connection_id: cid, session_id: sid }, status: 'idle' };
      },
      ...(dshQueueGetImpl ? { dshQueueGet: dshQueueGetImpl } : {}),
      ...(dshQueueSetImpl ? { dshQueueSet: dshQueueSetImpl } : {}),
      ...(dshQueueDispatchImpl ? { dshQueueDispatch: dshQueueDispatchImpl } : {}),
    },
    ref,
    computed,
    watch,
    onBeforeUnmount: fn => beforeUnmountHooks.push(fn),
    onUnmounted: fn => unmountHooks.push(fn),
    nextTick,
    provide: () => {},
    inject: (_k, fb) => fb,
    defineProps: () => ({ nodes: [], target: null }),
    useI18n: () => ({ t: k => k, locale: ref('zh-CN') }),
    localStorage: store,
    crypto: { randomUUID: () => `rid-${promptCalls.length + 1}` },
    setTimeout: () => 0,
    clearTimeout: () => {},
    Date,
    artifactPath: x => x,
    isNotAcceptedReceipt: (r, sid, rid) =>
      isNotAcceptedImpl ? isNotAcceptedImpl(r, sid, rid) : Boolean(r && r.status === 'not_accepted'),
    unconfirmActivity: a => a,
    settleNativeActivity: a => a,
    orderedNativeActivities: () => [],
    waitingNativeApproval: () => false,
    createChatScroll: () => ({ reset() {}, bind() {}, scroll() {}, bottom() {}, dispose() {}, following: true }),
    readingCache: { get: async () => null, put: async () => {} },
    readingKey: (c, s) => `${c}:${s}`,
    connectionPrefix: c => c,
    isTestOrScratchSession: () => false,
    resolveRemoteSessionTitle: () => '',
    createPersistentPreviewCache: () => ({ peek: async () => null, get: async () => null, clear: () => {} }),
    extractSessionArtifacts: () => [],
    CHUNK_UPLOAD_THRESHOLD: 1024 * 1024,
    MAX_ATTACHMENT_BYTES: 10 * 1024 * 1024,
    bytesToBase64: () => '',
    prepareAttachmentBinary: async f => f,
    uploadAttachmentChunks: async () => ({}),
    buildHarnessEffortOptions: () => [],
    buildHarnessModelOptions: () => [],
    resolveModelLabel: (_h, m) => m,
    resolveEffortLabel: e => e,
    loadQueueState: k => loadQueueState(k, store),
    saveQueueState: (k, s) => saveQueueState(k, s, store),
    loadQueuedMessages: k => loadQueuedMessages(k, store),
    saveQueuedMessages: (k, l) => saveQueuedMessages(k, l, store),
    enqueueQueuedMessage,
    insertQueuedMessageAt,
    prependQueuedMessages,
    removeQueuedMessage,
    takeQueuedMessage,
    updateQueuedMessage,
    buildSteerContinuationPrompt,
    coalesceQueuedMessages,
    queuePreviewText,
    Error, Map, Set, Array, Object, String, Boolean, Number, Math, JSON, Promise, RegExp,
  };

  vm.runInContext(
    `${script}\nglobalThis.__dsh = { open, back, connection, selected, draft, attachments, error, notice, pending, awaitingReply, send, replying, nodeActivity, syncStatus, isRemoteBusy, queuedMessages, remoteQueuePaused, remotePendingSteer, stopDsh, steerRemoteQueuedMessage, sendRemoteQueuedItemNow, resumeRemoteQueue };`,
    vm.createContext(ctx),
  );

  return {
    dsh: ctx.__dsh,
    store,
    promptCalls,
    cancelCalls,
    unmount: () => {
      for (const fn of beforeUnmountHooks) fn();
      for (const fn of unmountHooks) fn();
    },
  };
}

test('8. P0-3 regression: paused queue survives A->B->A switch and busy A finishing never flushes session B queue', async () => {
  // Part A: useChatSession
  const { shell, ready, storage, sentIntents, jarvisStreaming } = mountUseChatSession();
  await ready;

  // Session A: queue item and pause via Stop
  jarvisStreaming.value = true;
  await flushMicrotasks(2);
  shell.setComposerDraft('Session A paused msg');
  await shell.send();
  await shell.stopMainTurn();
  await flushMicrotasks();
  assert.equal(shell.queuePaused.value, true);
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Session A paused msg']);

  // Seed Session B with an UNPAUSED queued message in storage
  saveQueueState(
    'bob-main-queue:conv-2',
    { items: [{ id: 'qb-1', text: 'Session B queued msg', attachments: [], createdAt: 1 }], paused: false },
    storage,
  );

  // Switch A -> B -> A: A's paused state MUST survive!
  shell.sessionId.value = 'conv-2';
  await flushMicrotasks(2);
  assert.equal(shell.queuePaused.value, false);
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Session B queued msg']);

  shell.sessionId.value = 'conv-1';
  await flushMicrotasks(2);
  assert.equal(shell.queuePaused.value, true, 'Session A paused queue must stay paused after A->B->A');
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Session A paused msg']);

  // Now Session A becomes busy -> user switches to Session B -> Session A finishes
  jarvisStreaming.value = true;
  await flushMicrotasks(2);
  shell.sessionId.value = 'conv-2';
  await flushMicrotasks(2);
  jarvisStreaming.value = false;
  await flushMicrotasks();

  assert.equal(sentIntents.length, 0, 'Busy session A finishing must NEVER auto-flush session B queue');
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Session B queued msg']);
  shell.disposeChatSession();

  // Part B: DshSessions remote queue A->B->A paused persistence & cross-session busy isolation
  const { dsh, store, promptCalls } = mountDshForRegression();
  dsh.connection.value = 'node-1';
  await flushMicrotasks(2);
  await dsh.open({ id: 'session-1', title: 'S1' });
  await flushMicrotasks(2);

  dsh.replying.value = true;
  dsh.nodeActivity.value = { running: true, at: Date.now() };
  await flushMicrotasks(2);
  dsh.draft.value = 'S1 paused msg';
  await dsh.send();
  await dsh.stopDsh();
  await flushMicrotasks();
  assert.equal(dsh.remoteQueuePaused.value, true);

  saveQueueState(
    'bob-dsh-queue:node-1:session-2',
    { items: [{ id: 'rs2-1', text: 'S2 queued msg', attachments: [], createdAt: 1 }], paused: false },
    store,
  );

  // Switch S1 -> S2 -> S1: S1 stays paused!
  await dsh.open({ id: 'session-2', title: 'S2' });
  await flushMicrotasks(2);
  assert.equal(dsh.remoteQueuePaused.value, false);
  await dsh.open({ id: 'session-1', title: 'S1' });
  await flushMicrotasks(2);
  assert.equal(dsh.remoteQueuePaused.value, true, 'DshSessions S1 paused queue must survive S1->S2->S1');
  assert.deepEqual(dsh.queuedMessages.value.map(x => x.text), ['S1 paused msg']);

  // Busy S1 switches to S2 -> S1 stops/becomes idle -> S2 must NOT auto-flush!
  dsh.replying.value = true;
  await flushMicrotasks(2);
  await dsh.open({ id: 'session-2', title: 'S2' });
  await flushMicrotasks(2);
  assert.equal(promptCalls.length, 0, 'Switching from busy S1 to S2 must NEVER flush S2 queue');
  assert.deepEqual(dsh.queuedMessages.value.map(x => x.text), ['S2 queued msg']);
});

test('9. P0-4 regression: delayed queued send never leaks Session A draft into Session B or overwrites concurrent typing', async () => {
  // Part A: switch A -> B while queued send in A is in-flight
  {
    let releaseAccept;
    const { shell, ready, viewStateSaves } = mountUseChatSession({
      acceptMessageImpl: intent =>
        new Promise(resolve => {
          releaseAccept = () =>
            resolve({
              request_id: intent.request_id,
              message_id: intent.message_id,
              offline_queued: false,
            });
        }),
    });
    await ready;

    shell.queuedMessages.value = [{ id: 'qa-1', text: 'Queued from A', attachments: [], createdAt: 1 }];
    shell.queuePaused.value = true;
    shell.setComposerDraft('Unsent draft in A');
    await flushMicrotasks(2);

    const sendPromise = shell.sendQueuedItemNow('qa-1');
    await flushMicrotasks(2);
    assert.ok(releaseAccept, 'acceptMessage should be in-flight');

    // User switches to Session B and starts typing B's draft before A's acceptMessage resolves
    shell.sessionId.value = 'conv-2';
    shell.setComposerDraft('Draft in B');
    await flushMicrotasks(2);

    releaseAccept();
    await sendPromise;
    await new Promise(r => setTimeout(r, 220));

    assert.equal(shell.sessionId.value, 'conv-2');
    assert.equal(shell.draft.value, 'Draft in B', 'Session A draft must never overwrite Session B draft');
    const leakedSave = viewStateSaves.find(
      s => s.conversationId === 'conv-2' && s.draft === 'Unsent draft in A',
    );
    assert.equal(leakedSave, undefined, 'saveViewState must never save Session A draft under Session B');
    shell.disposeChatSession();
  }

  // Part B: user stays in Session A and concurrently edits draft while queued send is in-flight
  {
    let releaseAccept;
    let shouldReject = false;
    const { shell, ready } = mountUseChatSession({
      acceptMessageImpl: intent =>
        new Promise((resolve, reject) => {
          releaseAccept = () =>
            shouldReject
              ? reject(new Error('DB_BUSY'))
              : resolve({
                  request_id: intent.request_id,
                  message_id: intent.message_id,
                  offline_queued: false,
                });
        }),
    });
    await ready;

    shell.queuedMessages.value = [
      { id: 'qa-1', text: 'Queued 1', attachments: [], createdAt: 1 },
      { id: 'qa-2', text: 'Queued 2', attachments: [], createdAt: 2 },
    ];
    shell.queuePaused.value = true;
    shell.setComposerDraft('Stale draft before send');

    // 1. Resolve path
    const p1 = shell.sendQueuedItemNow('qa-1');
    await flushMicrotasks(2);
    shell.updateDraft({ target: { value: 'Concurrent typing while sending' } });
    releaseAccept();
    await p1;
    assert.equal(shell.draft.value, 'Concurrent typing while sending');

    // 2. Reject path
    shouldReject = true;
    const p2 = shell.sendQueuedItemNow('qa-2');
    await flushMicrotasks(2);
    shell.updateDraft({ target: { value: 'Concurrent typing on failure' } });
    releaseAccept();
    const ok2 = await p2;
    assert.equal(ok2, false);
    assert.equal(shell.draft.value, 'Concurrent typing on failure');
    shell.disposeChatSession();
  }
});

test('10. P1-5 regression: rejected sendQueuedItemNow restores item at original index, and switching away restores undispatched Steer item', async () => {
  // Part A: useChatSession rejected sendQueuedItemNow restores at exact original index
  {
    const { shell, ready } = mountUseChatSession({
      acceptMessageImpl: async () => {
        throw new Error('SQLITE_LOCKED');
      },
    });
    await ready;
    shell.queuedMessages.value = [
      { id: 'q-0', text: 'Zero', attachments: [], createdAt: 1 },
      { id: 'q-1', text: 'One', attachments: [], createdAt: 2 },
      { id: 'q-2', text: 'Two', attachments: [], createdAt: 3 },
    ];
    shell.queuePaused.value = true;

    const ok = await shell.sendQueuedItemNow('q-1');
    await flushMicrotasks();
    assert.equal(ok, false);
    assert.equal(shell.queuePaused.value, true);
    assert.deepEqual(shell.queuedMessages.value.map(x => x.id), ['q-0', 'q-1', 'q-2']);
    shell.disposeChatSession();
  }

  // Part B: useChatSession switching A -> B -> A while Steer is pending restores un-dispatched Steer item into A's paused queue
  {
    const { shell, ready, storage, sentIntents, jarvisStreaming } = mountUseChatSession({
      jarvisStopImpl: async () => ({ ok: true }), // stays busy until remote cancel completes
    });
    await ready;
    jarvisStreaming.value = true;
    await flushMicrotasks(2);
    shell.queuedMessages.value = [
      { id: 'qa-0', text: 'First', attachments: [], createdAt: 1 },
      { id: 'qa-1', text: 'Steer target', attachments: [], createdAt: 2 },
      { id: 'qa-2', text: 'Third', attachments: [], createdAt: 3 },
    ];
    shell.queuePaused.value = false;

    await shell.steerQueuedMessage('qa-1');
    await flushMicrotasks(2);
    assert.equal(shell.pendingSteerItem.value?.id, 'qa-1');

    // User switches A -> B before A finishes stopping!
    shell.sessionId.value = 'conv-2';
    await flushMicrotasks(2);
    assert.equal(shell.pendingSteerItem.value, null);

    // Persisted queue for A must now contain qa-1 restored at index 1 and paused: true
    const persistedA = loadQueueState('bob-main-queue:conv-1', storage);
    assert.equal(persistedA.paused, true);
    assert.deepEqual(persistedA.items.map(x => x.id), ['qa-0', 'qa-1', 'qa-2']);

    // Switch back B -> A: qa-1 is visible in A's paused queue and was never lost or sent!
    jarvisStreaming.value = false;
    await flushMicrotasks(2);
    shell.sessionId.value = 'conv-1';
    await flushMicrotasks(2);
    assert.equal(sentIntents.length, 0);
    assert.equal(shell.queuePaused.value, true);
    assert.deepEqual(shell.queuedMessages.value.map(x => x.id), ['qa-0', 'qa-1', 'qa-2']);
    shell.disposeChatSession();
  }

  // Part C: DshSessions rejected sendRemoteQueuedItemNow restores item & switching away restores remotePendingSteer
  {
    let s1Running = false;
    const { dsh, store } = mountDshForRegression({
      dshListImpl: async () => [
        { id: 'session-1', running: s1Running },
        { id: 'session-2', running: false },
      ],
      dshPromptImpl: async (_cid, sid, _text, rid) => ({
        status: 'not_accepted',
        session_id: sid,
        request_id: rid,
      }),
      dshCancelImpl: async (cid, sid) => ({
        address: { connection_id: cid, session_id: sid },
        status: 'cancel_requested',
      }),
    });
    dsh.connection.value = 'node-1';
    await flushMicrotasks(2);
    await dsh.open({ id: 'session-1', title: 'S1' });
    await flushMicrotasks(2);

    dsh.queuedMessages.value = [
      { id: 'rq-0', text: 'R0', attachments: [], createdAt: 1 },
      { id: 'rq-1', text: 'R1', attachments: [], createdAt: 2 },
    ];
    dsh.remoteQueuePaused.value = true;

    const ok = await dsh.sendRemoteQueuedItemNow('rq-1');
    await flushMicrotasks();
    assert.equal(ok, false);
    assert.equal(dsh.remoteQueuePaused.value, true);
    assert.deepEqual(dsh.queuedMessages.value.map(x => x.id), ['rq-0', 'rq-1']);

    // Start remote Steer while busy, then switch to session-2 before cancel finishes
    s1Running = true;
    dsh.replying.value = true;
    dsh.nodeActivity.value = { running: true, at: Date.now() };
    await flushMicrotasks(2);
    await dsh.steerRemoteQueuedMessage('rq-1');
    await flushMicrotasks(2);
    assert.equal(dsh.remotePendingSteer.value?.id, 'rq-1');

    await dsh.open({ id: 'session-2', title: 'S2' });
    await flushMicrotasks(2);
    assert.equal(dsh.remotePendingSteer.value, null);
    const savedS1 = loadQueueState('bob-dsh-queue:node-1:session-1', store);
    assert.equal(savedS1.paused, true);
    assert.deepEqual(savedS1.items.map(x => x.id), ['rq-0', 'rq-1']);
  }
});

test('11. P1-7 regression: DshSessions queued sends preserve unrelated attachments/identical draft and refuse to overwrite unresolved pending receipt', async () => {
  const { dsh, promptCalls } = mountDshForRegression();
  dsh.connection.value = 'node-1';
  await flushMicrotasks(2);
  await dsh.open({ id: 'session-1', title: 'S1' });
  await flushMicrotasks(2);

  // Part A: Unrelated composer attachments & identical draft text survive sendRemoteQueuedItemNow
  dsh.queuedMessages.value = [
    { id: 'rq-same', text: 'Identical text', attachments: [], createdAt: 1 },
    { id: 'rq-next', text: 'Another queued item', attachments: [], createdAt: 2 },
  ];
  dsh.remoteQueuePaused.value = true;
  dsh.draft.value = 'Identical text';
  dsh.attachments.value = [{ id: 'att-keep', name: 'blueprint.pdf', size: 2048, status: 'ready' }];

  const sent = await dsh.sendRemoteQueuedItemNow('rq-same');
  await flushMicrotasks();
  assert.equal(sent, true);
  assert.equal(promptCalls.length, 1);
  assert.equal(dsh.draft.value, 'Identical text', 'fromQueue send must NEVER erase unrelated composer draft even when text matches');
  assert.equal(dsh.attachments.value.length, 1, 'fromQueue send must NEVER clear unrelated composer attachments');
  assert.equal(dsh.attachments.value[0].id, 'att-keep');

  // Part B: Unresolved pending receipt blocks resumeRemoteQueue / sendRemoteQueuedItemNow / steerRemoteQueuedMessage
  dsh.awaitingReply.value = null;
  dsh.pending.value = { id: 'unresolved-req-99', text: 'Still checking receipt' };
  const callsBefore = promptCalls.length;

  assert.equal(await dsh.resumeRemoteQueue(), false);
  assert.equal(await dsh.sendRemoteQueuedItemNow('rq-next'), false);
  assert.equal(await dsh.steerRemoteQueuedMessage('rq-next'), false);
  await flushMicrotasks();

  assert.equal(promptCalls.length, callsBefore, 'pending receipt must block all remote queue dispatches');
  assert.equal(dsh.pending.value?.id, 'unresolved-req-99', 'unresolved pending receipt must never be overwritten');
  assert.deepEqual(dsh.queuedMessages.value.map(x => x.id), ['rq-next'], 'blocked queue dispatch must keep items intact');
});

test('12. Round 2 P0/P1 regression: ordinary send clears composer draft, and delayed Session A send never cancels Session B draftSaveTimer or overwrites Session B draft', async () => {
  // Part A: Ordinary successful send clears draft.value to '' and persists empty draft for that session
  {
    const { shell, ready, sentIntents, viewStateSaves } = mountUseChatSession();
    await ready;
    shell.setComposerDraft('Ordinary user prompt');
    assert.equal(shell.draft.value, 'Ordinary user prompt');

    const ok = await shell.send();
    await flushMicrotasks();
    assert.equal(ok, true);
    assert.equal(sentIntents.length, 1);
    assert.equal(sentIntents[0].content, 'Ordinary user prompt');
    assert.equal(shell.draft.value, '', 'ordinary successful send MUST clear composer draft');
    assert.ok(
      viewStateSaves.some(s => s.conversationId === 'conv-1' && s.draft === ''),
      'ordinary successful send must persist cleared draft for its session',
    );
    shell.disposeChatSession();
  }

  // Part B: Delayed send in Session A after switching to Session B must NOT cancel Session B draftSaveTimer or overwrite Session B draft
  {
    let releaseAccept;
    const { shell, ready, viewStateSaves } = mountUseChatSession({
      acceptMessageImpl: intent =>
        new Promise(resolve => {
          releaseAccept = () =>
            resolve({
              request_id: intent.request_id,
              message_id: intent.message_id,
              offline_queued: false,
            });
        }),
    });
    await ready;
    shell.setComposerDraft('Session A prompt');
    const sendPromise = shell.send();
    await flushMicrotasks(2);
    assert.ok(releaseAccept, 'Session A send should be awaiting acceptMessage');

    // Switch to Session B and type via updateDraft (which arms Session B's debounced draftSaveTimer!)
    shell.sessionId.value = 'conv-2';
    await flushMicrotasks(2);
    shell.updateDraft({ target: { value: 'Session B unsaved draft' } });

    // Now Session A's delayed acceptMessage resolves while Session B's draftSaveTimer is still pending
    releaseAccept();
    await sendPromise;

    // Wait past the 180ms draftSaveTimer debounce window
    await new Promise(r => setTimeout(r, 240));

    assert.equal(shell.sessionId.value, 'conv-2');
    assert.equal(shell.draft.value, 'Session B unsaved draft', 'Session B draft must stay untouched');
    assert.ok(
      viewStateSaves.some(s => s.conversationId === 'conv-2' && s.draft === 'Session B unsaved draft'),
      'Session B pending draftSaveTimer must NOT be cancelled by Session A send completing',
    );
    assert.equal(
      viewStateSaves.some(s => s.conversationId === 'conv-2' && s.draft === ''),
      false,
      'Session A send must never clear Session B saved draft',
    );
    shell.disposeChatSession();
  }
});

test('13. Round 2 P1 regression: failed resumeQueuedMessages merges failed batch ahead of concurrently queued items without clobbering', async () => {
  let rejectAccept;
  const { shell, ready } = mountUseChatSession({
    acceptMessageImpl: () =>
      new Promise((_resolve, reject) => {
        rejectAccept = () => reject(new Error('SQLITE_BUSY'));
      }),
  });
  await ready;

  shell.queuedMessages.value = [
    { id: 'q-1', text: 'First resumed msg', attachments: [], createdAt: 1 },
  ];
  shell.queuePaused.value = true;

  // Start resuming msg #1 (while acceptMessage is in-flight, saving=true => isMainTurnBusy=true)
  const resumePromise = shell.resumeQueuedMessages();
  await flushMicrotasks(2);
  assert.ok(rejectAccept, 'resumeQueuedMessages should be awaiting acceptMessage');
  assert.equal(shell.isMainTurnBusy.value, true);

  // User concurrently sends msg #2 while msg #1 is in-flight -> queued into live queuedMessages
  shell.setComposerDraft('Second concurrent msg');
  await shell.send();
  assert.deepEqual(shell.queuedMessages.value.map(x => x.text), ['Second concurrent msg']);

  // Now msg #1 fails!
  rejectAccept();
  const ok = await resumePromise;
  await flushMicrotasks();

  assert.equal(ok, false);
  assert.equal(shell.queuePaused.value, true);
  assert.deepEqual(
    shell.queuedMessages.value.map(x => x.text),
    ['First resumed msg', 'Second concurrent msg'],
    'failed resume must merge msg #1 ahead of concurrently queued msg #2 without clobbering',
  );
  shell.disposeChatSession();
});

test('14. Round 2 P1 regression: DshSessions unmount restores pending remotePendingSteer into persisted paused queue', async () => {
  const { dsh, store, unmount } = mountDshForRegression({
    dshListImpl: async () => [{ id: 'session-1', running: true }],
    dshCancelImpl: async (cid, sid) => ({
      address: { connection_id: cid, session_id: sid },
      status: 'cancel_requested',
    }),
  });
  dsh.connection.value = 'node-1';
  await flushMicrotasks(2);
  await dsh.open({ id: 'session-1', title: 'S1' });
  await flushMicrotasks(2);

  dsh.queuedMessages.value = [
    { id: 'rq-0', text: 'Stay queued', attachments: [], createdAt: 1 },
    { id: 'rq-steer', text: 'Pending steer on unmount', attachments: [], createdAt: 2 },
  ];
  dsh.remoteQueuePaused.value = false;
  dsh.replying.value = true;
  dsh.nodeActivity.value = { running: true, at: Date.now() };
  await flushMicrotasks(2);

  await dsh.steerRemoteQueuedMessage('rq-steer');
  await flushMicrotasks(2);
  assert.equal(dsh.remotePendingSteer.value?.id, 'rq-steer');

  // Keyed component unmounts before remote cancel settles
  unmount();

  assert.equal(dsh.remotePendingSteer.value, null);
  const persisted = loadQueueState('bob-dsh-queue:node-1:session-1', store);
  assert.equal(persisted.paused, true);
  assert.deepEqual(
    persisted.items.map(x => x.id),
    ['rq-0', 'rq-steer'],
    'pending remote Steer must be restored into persisted paused queue on component unmount',
  );
});

test('15. Server-backed follow-up queue sync, atomic dispatch, background tombstone cleanup, and offline-blocker recovery', async () => {
  const { createKernelBridge } = await import('../src/kernel-bridge.mjs');
  const { shouldRouteCommandToRemoteHome } = await import('../src/home-mode.mjs');

  const rpcCalls = [];
  const bridge = createKernelBridge(async (cmd, args) => {
    rpcCalls.push({ cmd, args });
    return { ok: true };
  }, () => true);
  await bridge.dshQueueGet('vps3', 'codex:s1');
  await bridge.dshQueueSet({ connectionId: 'vps3', sessionId: 'codex:s1', items: [], paused: false });
  await bridge.dshQueueDispatch('vps3', 'codex:s1', false);
  assert.deepEqual(
    rpcCalls.map(c => c.cmd),
    ['app_dsh_queue_get', 'app_dsh_queue_set', 'app_dsh_queue_dispatch'],
  );
  assert.equal(shouldRouteCommandToRemoteHome('app_dsh_queue_get'), true);
  assert.equal(shouldRouteCommandToRemoteHome('app_dsh_queue_set'), true);
  assert.equal(shouldRouteCommandToRemoteHome('app_dsh_queue_dispatch'), true);

  // Part A: Transient offline_cached blocker when isRemoteBusy drops -> auto-flushes once back online
  {
    const { dsh, promptCalls } = mountDshForRegression();
    dsh.connection.value = 'node-1';
    await flushMicrotasks(2);
    await dsh.open({ id: 'session-1', title: 'S1' });
    await flushMicrotasks(2);

    dsh.replying.value = true;
    await flushMicrotasks(2);
    dsh.draft.value = 'Flush after transient offline blip';
    await dsh.send();
    assert.equal(dsh.queuedMessages.value.length, 1);

    // Simulate transient offline drop when turn finishes
    dsh.syncStatus.value = 'offline_cached';
    dsh.replying.value = false;
    await flushMicrotasks(3);
    assert.equal(promptCalls.length, 0, 'must not attempt doomed send while offline_cached');
    assert.equal(dsh.remoteQueuePaused.value, false, 'must stay unpaused while waiting to reconnect');

    // Back online -> automatically flushes without requiring manual click
    dsh.syncStatus.value = 'synced';
    await flushMicrotasks(4);
    assert.equal(promptCalls.length, 1);
    assert.equal(promptCalls[0].text, 'Flush after transient offline blip');
    assert.equal(dsh.queuedMessages.value.length, 0);
  }

  // Part B: Server queue sync + atomic dshQueueDispatch + background dispatch tombstone clearing stale localStorage
  {
    const serverSets = [];
    const serverDispatches = [];
    let serverState = { items: [], paused: false, last_dispatched_at: 0, last_dispatched_request_id: null };

    const { dsh, store, promptCalls } = mountDshForRegression({
      dshQueueGetImpl: async () => ({ ...serverState }),
      dshQueueSetImpl: async payload => {
        serverSets.push(payload);
        serverState = {
          ...serverState,
          items: payload.items || [],
          paused: Boolean(payload.paused),
        };
        return { ...serverState };
      },
      dshQueueDispatchImpl: async (cid, sid) => {
        serverDispatches.push({ cid, sid });
        serverState = {
          items: [],
          paused: false,
          last_dispatched_at: Date.now() + 1000,
          last_dispatched_request_id: 'srv-req-1',
        };
        return { dispatched: true, request_id: 'srv-req-1', session_id: sid };
      },
    });

    dsh.connection.value = 'node-1';
    await flushMicrotasks(2);
    await dsh.open({ id: 'session-1', title: 'S1' });
    await flushMicrotasks(2);

    // Queue while busy -> syncs to server
    dsh.replying.value = true;
    await flushMicrotasks(2);
    dsh.draft.value = 'Server-tracked follow-up';
    await dsh.send();
    await flushMicrotasks(2);
    assert.equal(serverSets.length, 1);
    assert.equal(serverSets[0].items[0].text, 'Server-tracked follow-up');

    // Turn ends on page -> dispatches atomically via server RPC (zero duplicate direct dshPrompt)
    dsh.replying.value = false;
    await flushMicrotasks(4);
    assert.equal(serverDispatches.length, 1);
    assert.equal(promptCalls.length, 0, 'atomic server dispatch must not double-send via direct dshPrompt');
    assert.equal(dsh.queuedMessages.value.length, 0);
    assert.equal(dsh.awaitingReply.value, 'srv-req-1');

    // Simulate returning to session after server background watcher already dispatched a queued item while away
    saveQueueState(
      'bob-dsh-queue:node-1:session-1',
      { items: [{ id: 'bg-1', text: 'Already dispatched while away', attachments: [], createdAt: 1000 }], paused: false },
      store,
    );
    serverState = {
      items: [],
      paused: false,
      last_dispatched_at: 2000,
      last_dispatched_request_id: 'srv-req-bg',
    };
    await dsh.open({ id: 'session-1', title: 'S1' });
    await flushMicrotasks(3);
    assert.equal(dsh.queuedMessages.value.length, 0, 'stale localStorage item already dispatched by server must clear immediately');
    assert.equal(dsh.awaitingReply.value, 'srv-req-bg');
  }
});
