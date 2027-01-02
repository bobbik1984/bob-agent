import { computed, ref } from 'vue';
import { isBobNodeRuntime, streamJarvisTurn } from '../http-bridge.mjs';
import { getHomeModeState, HOME_MODE_REMOTE } from '../home-mode.mjs';

const STORAGE_KEY = 'bob-jarvis-widgets-v1';
export const MAX_FEATURE_STORAGE_BYTES = 8192;
const ACTIVE_WORKER_STATUSES = new Set(['queued', 'running', 'waiting_approval']);

function utf8ByteLength(str) {
  if (typeof TextEncoder !== 'undefined') {
    return new TextEncoder().encode(str).length;
  }
  return Buffer.byteLength(str, 'utf8');
}

const DEFAULT_WIDGETS = [
  { id: 'pending', tier: 'l1', enabled: true, order: 0 },
  { id: 'today', tier: 'l1', enabled: true, order: 1 },
  { id: 'inbox', tier: 'l1', enabled: true, order: 2 },
  { id: 'routines', tier: 'l1', enabled: true, order: 3 },
  { id: 'quotas', tier: 'pro', enabled: false, order: 4 },
  { id: 'nodes', tier: 'pro', enabled: false, order: 5 },
];

function loadPersistedWidgets() {
  try {
    if (typeof localStorage !== 'undefined') {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed) && parsed.length > 0) {
          const map = new Map(parsed.map(w => [w.id, w]));
          const merged = DEFAULT_WIDGETS.map((def, idx) => {
            const existing = map.get(def.id);
            if (existing) {
              return { ...def, ...existing };
            }
            return { ...def, order: idx };
          });
          return merged.sort((a, b) => a.order - b.order);
        }
      }
    }
  } catch {}
  return DEFAULT_WIDGETS.map(w => ({ ...w }));
}

function normalizeWorkerStep(step, idx) {
  if (!step || typeof step !== 'object') {
    return {
      seq: idx + 1,
      summary: String(step ?? ''),
    };
  }
  return {
    ...step,
    seq: step.seq ?? step.step_index ?? step.index ?? idx + 1,
    summary: String(
      step.summary ?? step.title ?? step.detail ?? step.tool_name ?? step.kind ?? '',
    ),
  };
}

function mergeWorkerSteps(existingSteps = [], incomingSteps = []) {
  if (!Array.isArray(incomingSteps) || incomingSteps.length === 0) {
    return Array.isArray(existingSteps) ? existingSteps : [];
  }
  const normalizedIncoming = incomingSteps.map((s, idx) => normalizeWorkerStep(s, idx));
  if (!Array.isArray(existingSteps) || existingSteps.length === 0) {
    return normalizedIncoming;
  }
  const bySeq = new Map();
  for (let i = 0; i < existingSteps.length; i += 1) {
    const s = normalizeWorkerStep(existingSteps[i], i);
    bySeq.set(s.seq, s);
  }
  for (let i = 0; i < normalizedIncoming.length; i += 1) {
    const s = normalizedIncoming[i];
    bySeq.set(s.seq, { ...(bySeq.get(s.seq) || {}), ...s });
  }
  return Array.from(bySeq.values()).sort((a, b) => Number(a.seq || 0) - Number(b.seq || 0));
}

export function useJarvisHome(ctx = {}) {
  // 1. Progressive Tier Detection (hasProCluster)
  const hasProCluster = computed(() => {
    const nodes =
      ctx.modelHub?.value?.state?.remote_nodes ||
      ctx.modelHub?.state?.remote_nodes ||
      [];
    const online = Boolean(
      ctx.onlineState?.value?.connected ||
        ctx.onlineState?.connected ||
        ctx.onlineState?.value?.paired ||
        ctx.onlineState?.paired,
    );
    return nodes.length > 0 || online;
  });

  // 2. Widget Grid Configuration
  const widgets = ref(loadPersistedWidgets());
  const installedFeatures = ref([]);
  const customFeatureWidgets = ref([]);
  const featureErrors = ref({});
  const trialFeatures = computed(() =>
    installedFeatures.value.filter(
      f => f.status === 'trial' && (!f.trial_expires_at || f.trial_expires_at > 0),
    ),
  );
  const editingWidgets = ref(false);
  const widgetSheetOpen = ref(false);

  function saveWidgets() {
    try {
      if (typeof localStorage !== 'undefined') {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(widgets.value));
      }
    } catch {}
  }

  function toggleWidgetEnabled(id) {
    const w = widgets.value.find(item => item.id === id);
    if (!w) return;
    w.enabled = !w.enabled;
    if (w.tier === 'pro' && w.enabled) {
      w.userExplicitlyEnabled = true;
    }
    saveWidgets();
  }

  function moveWidget(id, delta) {
    const list = [...widgets.value].sort((a, b) => a.order - b.order);
    const idx = list.findIndex(item => item.id === id);
    if (idx === -1) return;
    const targetIdx = idx + delta;
    if (targetIdx < 0 || targetIdx >= list.length) return;
    const temp = list[idx];
    list[idx] = list[targetIdx];
    list[targetIdx] = temp;
    list.forEach((item, index) => {
      item.order = index;
    });
    widgets.value = list;
    saveWidgets();
  }

  function resetWidgets() {
    widgets.value = DEFAULT_WIDGETS.map(w => ({ ...w }));
    try {
      if (typeof localStorage !== 'undefined') {
        localStorage.removeItem(STORAGE_KEY);
      }
    } catch {}
  }

  // 3. Jarvis Streaming, Clerk/Worker Dual-Mode StepLedger, Cards & Approvals
  const jarvisStreaming = ref(false);
  const jarvisSpeaking = ref(false);
  const lastTurnStoppedByUser = ref(false);
  let activeTurnAbortController = null;
  const streamingReplyText = ref('');
  const streamingSessionId = ref(null);
  const messageCards = ref({});
  const pendingApprovals = ref([]);
  const orchestrationRuns = ref([]);
  const activeOrchestrationRuns = computed(() =>
    orchestrationRuns.value.filter(r =>
      ['dispatched', 'running', 'verifying', 'auto_retrying', 'waiting_node_online'].includes(
        String(r?.status || '').toLowerCase(),
      ),
    ),
  );
  const reviewOrchestrationCards = computed(() =>
    orchestrationRuns.value
      .filter(
        r =>
          r?.review_card &&
          [
            'awaiting_review',
            'halted_no_progress',
            'halted_max_rounds',
            'failed',
            'unknown_pending_reconcile',
          ].includes(String(r?.status || '').toLowerCase()),
      )
      .map(r => r.review_card),
  );
  let orchestrationPollTimer = null;

  function stopOrchestrationPolling() {
    if (orchestrationPollTimer) {
      clearInterval(orchestrationPollTimer);
      orchestrationPollTimer = null;
    }
  }

  function ensureOrchestrationPolling() {
    if (orchestrationPollTimer || typeof setInterval !== 'function') return;
    orchestrationPollTimer = setInterval(() => {
      if (activeOrchestrationRuns.value.length === 0) {
        stopOrchestrationPolling();
        return;
      }
      void refreshOrchestrations();
    }, 10000);
    if (orchestrationPollTimer && typeof orchestrationPollTimer.unref === 'function') {
      orchestrationPollTimer.unref();
    }
  }
  const budgetState = ref(null);
  const activeTakeover = ref(null);
  const siteSessions = ref([]);
  const proactivityState = ref({
    level: 0.35,
    quietHoursStart: '22:00',
    quietHoursEnd: '08:00',
  });

  const workerTasks = ref([]);
  const activeWorkerTasks = computed(() =>
    workerTasks.value.filter(t => ACTIVE_WORKER_STATUSES.has(t.status)),
  );

  let workerPollTimer = null;
  let workerPollingSessionId = null;

  function upsertWorkerTask(raw, fallbackSessionId = null) {
    if (!raw || typeof raw !== 'object') return null;
    const taskId = raw.task_id || raw.taskId || raw.id;
    if (!taskId) return null;

    const list = [...workerTasks.value];
    const idx = list.findIndex(item => item.task_id === taskId);
    const existing = idx !== -1 ? list[idx] : null;

    const merged = {
      ...(existing || {}),
      task_id: taskId,
      conversation_id:
        raw.conversation_id ??
        raw.conversationId ??
        raw.session_id ??
        raw.sessionId ??
        existing?.conversation_id ??
        fallbackSessionId ??
        null,
      title: raw.title ?? existing?.title ?? raw.objective ?? '',
      objective: raw.objective ?? existing?.objective ?? raw.title ?? '',
      maker_model:
        raw.maker_model ?? raw.makerModel ?? raw.model ?? existing?.maker_model ?? '',
      status: raw.status ?? existing?.status ?? 'running',
      steps: mergeWorkerSteps(existing?.steps || [], raw.steps),
      followupBatched: Boolean(
        raw.followupBatched ?? raw.followup_batched ?? existing?.followupBatched ?? false,
      ),
      followupCount: Number(
        raw.followupCount ?? raw.followup_count ?? existing?.followupCount ?? 0,
      ),
      followupSummary:
        raw.followupSummary ?? raw.followup_summary ?? existing?.followupSummary ?? '',
    };

    if (idx !== -1) {
      list[idx] = merged;
    } else {
      list.push(merged);
    }
    workerTasks.value = list;
    return merged;
  }

  function stopWorkerPolling() {
    if (workerPollTimer) {
      clearInterval(workerPollTimer);
      workerPollTimer = null;
    }
  }

  function ensureWorkerPolling(sessionId = null) {
    if (sessionId) {
      workerPollingSessionId = sessionId;
    }
    if (workerPollTimer || typeof setInterval !== 'function') return;
    workerPollTimer = setInterval(() => {
      if (activeWorkerTasks.value.length === 0) {
        stopWorkerPolling();
        return;
      }
      void refreshWorkerTasks(workerPollingSessionId);
    }, 1500);
    if (workerPollTimer && typeof workerPollTimer.unref === 'function') {
      workerPollTimer.unref();
    }
  }

  async function refreshWorkerTasks(sessionId = null) {
    if (typeof ctx.kernelBridge?.jarvisWorkerTasks !== 'function') {
      return workerTasks.value;
    }
    const prevActiveStatuses = new Map(
      workerTasks.value.map(t => [t.task_id, t.status]),
    );

    try {
      const res = await ctx.kernelBridge.jarvisWorkerTasks(sessionId, 0).catch(() => null);
      const list = Array.isArray(res)
        ? res
        : Array.isArray(res?.tasks)
          ? res.tasks
          : null;
      if (!list) return workerTasks.value;

      let shouldSyncOutcome = false;
      for (const item of list) {
        const updated = upsertWorkerTask(item, sessionId);
        if (!updated) continue;
        const prevStatus = prevActiveStatuses.get(updated.task_id);
        if (prevStatus !== updated.status) {
          const enteredTerminal = ['completed', 'failed', 'cancelled'].includes(
            updated.status,
          );
          const enteredWaitingApproval =
            prevStatus !== 'waiting_approval' && updated.status === 'waiting_approval';
          if (enteredTerminal || enteredWaitingApproval) {
            shouldSyncOutcome = true;
          }
        }
      }

      if (activeWorkerTasks.value.length > 0) {
        ensureWorkerPolling(sessionId);
      } else {
        stopWorkerPolling();
      }

      if (shouldSyncOutcome) {
        if (typeof ctx.reload === 'function') {
          await ctx.reload().catch(() => null);
        }
        await refreshJarvisState(sessionId, { skipWorkerTasks: true });
        try {
          await ctx.loadPersonalOps?.();
        } catch {}
      }
    } catch {}

    return workerTasks.value;
  }

  async function cancelWorkerTask(taskId) {
    if (!taskId) return null;
    let res = null;
    if (typeof ctx.kernelBridge?.jarvisWorkerCancel === 'function') {
      res = await ctx.kernelBridge.jarvisWorkerCancel(taskId).catch(() => null);
    }
    upsertWorkerTask({ task_id: taskId, status: 'cancelled' });
    if (activeWorkerTasks.value.length === 0) {
      stopWorkerPolling();
    }
    if (typeof ctx.reload === 'function') {
      await ctx.reload().catch(() => null);
    }
    return res;
  }

  const pendingApprovalCount = computed(
    () => pendingApprovals.value.filter(a => !a.status || a.status === 'pending').length,
  );

  const orbMood = computed(() => {
    if (
      pendingApprovals.value.some(a => !a.status || a.status === 'pending') ||
      reviewOrchestrationCards.value.length > 0
    ) {
      return 'needs_human';
    }
    if (jarvisSpeaking.value) {
      return 'speaking';
    }
    if (
      jarvisStreaming.value ||
      activeWorkerTasks.value.length > 0 ||
      activeOrchestrationRuns.value.length > 0
    ) {
      return 'thinking';
    }
    return 'idle';
  });

  const visibleWidgets = computed(() => {
    return widgets.value
      .filter(w => {
        if (!w.enabled) return false;
        if (w.tier === 'pro' && !hasProCluster.value && !w.userExplicitlyEnabled) {
          return false;
        }
        if (w.id === 'pending' && pendingApprovalCount.value === 0 && !editingWidgets.value) {
          return false;
        }
        return true;
      })
      .sort((a, b) => a.order - b.order);
  });

  function cardsForMessage(message) {
    if (!message || message.role !== 'assistant') return [];
    const list = [];
    if (message.id && messageCards.value[message.id]?.length) {
      list.push(...messageCards.value[message.id]);
    } else if (message.request_id && messageCards.value[message.request_id]?.length) {
      list.push(...messageCards.value[message.request_id]);
    }
    if (message.orchestration_card && !list.some(c => c.id === message.orchestration_card.id)) {
      list.push(message.orchestration_card);
    }
    return list;
  }

  const TERMINAL_CARD_STATUSES = new Set(['approved', 'rejected', 'failed', 'expired', 'auto_dismissed']);

  function upsertApproval(card) {
    const normalized = {
      ...card,
      ...(card?.error_message && !card?.statusMessage ? { statusMessage: card.error_message } : {}),
    };
    const idx = pendingApprovals.value.findIndex(a => a.id === normalized.id);
    if (idx !== -1) {
      const prev = pendingApprovals.value[idx];
      const incomingStatus = normalized.status || 'pending';
      // Never let a racing/stale poll revert an already-resolved or failed card back to pending.
      if (TERMINAL_CARD_STATUSES.has(prev?.status) && incomingStatus === 'pending') {
        return;
      }
      pendingApprovals.value.splice(idx, 1, { ...prev, ...normalized });
    } else {
      pendingApprovals.value.push(normalized);
    }
    if (normalized?.id && (!normalized.status || normalized.status === 'pending')) {
      globalThis.__bobApprovalNotifications?.notifyPendingApproval?.({
        id: String(normalized.id),
        title: String(normalized.title || 'Bob'),
        body: String(normalized.summary || normalized.technicalDetail || ''),
      });
    }
  }

  function updateCardStatus(cardId, newStatus, statusMessage = '') {
    const app = pendingApprovals.value.find(c => c.id === cardId);
    if (app) {
      app.status = newStatus;
      if (statusMessage) app.statusMessage = statusMessage;
      else if (newStatus !== 'failed') delete app.statusMessage;
    }
    for (const key of Object.keys(messageCards.value)) {
      const cards = messageCards.value[key];
      if (Array.isArray(cards)) {
        for (const c of cards) {
          if (c.id === cardId) {
            c.status = newStatus;
            if (statusMessage) c.statusMessage = statusMessage;
            else if (newStatus !== 'failed') delete c.statusMessage;
          }
        }
      }
    }
  }

  async function refreshFeatures() {
    if (!ctx.kernelBridge || typeof ctx.kernelBridge.featuresList !== 'function') return [];
    try {
      const list = await ctx.kernelBridge.featuresList().catch(() => null);
      if (Array.isArray(list)) {
        installedFeatures.value = [...list];
        customFeatureWidgets.value = list.filter(
          f =>
            (f.status === 'active' || f.status === 'trial') &&
            f.has_widget !== false &&
            Boolean(f.widget_html) &&
            f.enabled !== false,
        );
        return list;
      }
    } catch {}
    return [];
  }

  async function keepFeature(name) {
    if (typeof ctx.kernelBridge?.featureKeep === 'function') {
      await ctx.kernelBridge.featureKeep(name).catch(() => null);
    }
    const feat = installedFeatures.value.find(f => f.name === name);
    if (feat) {
      feat.status = 'active';
      feat.trial_expires_at = null;
    }
    installedFeatures.value = [...installedFeatures.value];
    await refreshFeatures();
  }

  async function rollbackFeature(name, targetVersion = null) {
    if (typeof ctx.kernelBridge?.featureRollback === 'function') {
      await ctx.kernelBridge.featureRollback(name, targetVersion).catch(() => null);
    }
    const nextErrors = { ...featureErrors.value };
    delete nextErrors[name];
    featureErrors.value = nextErrors;
    installedFeatures.value = installedFeatures.value.filter(f => f.name !== name);
    customFeatureWidgets.value = customFeatureWidgets.value.filter(f => f.name !== name);
    await refreshFeatures();
  }

  async function reportFeatureError(name, error) {
    if (!name) return null;
    const message = String(error?.message ?? error ?? 'Widget runtime error');
    featureErrors.value = {
      ...featureErrors.value,
      [name]: message,
    };
    let res = null;
    if (typeof ctx.kernelBridge?.featureReportError === 'function') {
      res = await ctx.kernelBridge.featureReportError(name, message).catch(() => null);
    }
    if (res) {
      await refreshFeatures();
    }
    return res;
  }

  async function toggleFeature(name, enabled) {
    if (typeof ctx.kernelBridge?.featureToggle === 'function') {
      await ctx.kernelBridge.featureToggle(name, enabled).catch(() => null);
    }
    const feat = installedFeatures.value.find(f => f.name === name);
    if (feat) {
      feat.enabled = enabled;
    }
    installedFeatures.value = [...installedFeatures.value];
    await refreshFeatures();
  }

  async function callFeatureRoute(name, route, payload = {}) {
    if (!ctx.kernelBridge || typeof ctx.kernelBridge.featureCall !== 'function') {
      throw new Error('NATIVE_HOST_REQUIRED');
    }
    const res = await ctx.kernelBridge.featureCall(name, route, payload);
    if (res && res.cached_state !== undefined) {
      const feat = installedFeatures.value.find(f => f.name === name);
      if (feat) {
        feat.cached_state = res.cached_state;
      }
      const w = customFeatureWidgets.value.find(f => f.name === name);
      if (w) {
        w.cached_state = res.cached_state;
      }
    }
    return res;
  }

  async function saveFeatureStorage(name, storage) {
    const raw = JSON.stringify(storage ?? {});
    const bytes = utf8ByteLength(raw);
    if (bytes > MAX_FEATURE_STORAGE_BYTES) {
      throw new Error('FEATURE_STORAGE_LIMIT_EXCEEDED');
    }
    let res = null;
    if (typeof ctx.kernelBridge?.featureSaveStorage === 'function') {
      res = await ctx.kernelBridge.featureSaveStorage(name, storage);
    }
    const feat = installedFeatures.value.find(f => f.name === name);
    if (feat) {
      feat.storage = storage;
    }
    const w = customFeatureWidgets.value.find(f => f.name === name);
    if (w) {
      w.storage = storage;
    }
    return res;
  }

  async function refreshJarvisState(sessionId = null, options = {}) {
    if (!ctx.kernelBridge) return;
    if (!options?.skipWorkerTasks) {
      try {
        await refreshWorkerTasks(sessionId);
      } catch {}
    }
    try {
      if (typeof ctx.kernelBridge.jarvisApprovalsList === 'function') {
        const list = await ctx.kernelBridge.jarvisApprovalsList(sessionId).catch(() => null);
        if (Array.isArray(list)) {
          for (const item of list) {
            upsertApproval(item);
          }
        }
      }
    } catch {}
    try {
      if (typeof ctx.kernelBridge.jarvisBudgetGet === 'function') {
        const budget = await ctx.kernelBridge.jarvisBudgetGet().catch(() => null);
        if (budget && typeof budget === 'object') {
          budgetState.value = budget;
        }
      }
    } catch {}
    try {
      await refreshFeatures();
    } catch {}
    try {
      await refreshSiteSessions();
    } catch {}
    try {
      await refreshProactivity();
    } catch {}
    try {
      await refreshOrchestrations();
    } catch {}
  }

  async function refreshOrchestrations(conversationId = null) {
    if (typeof ctx.kernelBridge?.orchestrationList !== 'function') return [];
    const prevActiveCount = activeOrchestrationRuns.value.length;
    try {
      const res = await ctx.kernelBridge.orchestrationList(conversationId).catch(() => null);
      if (res && Array.isArray(res.runs)) {
        orchestrationRuns.value = [...res.runs];
        const nextActiveCount = activeOrchestrationRuns.value.length;
        if (nextActiveCount > 0) {
          ensureOrchestrationPolling();
        } else {
          stopOrchestrationPolling();
        }
        if (prevActiveCount > 0 && nextActiveCount < prevActiveCount && typeof ctx.reload === 'function') {
          void ctx.reload().catch(() => null);
        }
        return orchestrationRuns.value;
      }
    } catch {}
    return [];
  }

  async function acceptOrchestration(runId) {
    if (!runId || typeof ctx.kernelBridge?.orchestrationAccept !== 'function') return null;
    const res = await ctx.kernelBridge.orchestrationAccept(runId).catch(() => null);
    await refreshOrchestrations();
    return res;
  }

  async function continueOrchestration(metaOrRunId, customPrompt = null) {
    const runId = typeof metaOrRunId === 'string' ? metaOrRunId : metaOrRunId?.run_id;
    if (!runId || typeof ctx.kernelBridge?.orchestrationContinue !== 'function') return null;
    const prompt =
      (typeof metaOrRunId === 'object' ? metaOrRunId?.custom_prompt : null) ||
      customPrompt ||
      (typeof metaOrRunId === 'object' ? metaOrRunId?.suggested_next_prompt : null);
    const res = await ctx.kernelBridge.orchestrationContinue({ runId, prompt }).catch(() => null);
    await refreshOrchestrations();
    return res;
  }

  async function previewOrchestrationArtifact(artifact) {
    if (!artifact?.path_or_url) return null;
    // 1. Platform offload media artifacts (/api/offload/media/<run_id>/<filename>)
    const offloadMatch = String(artifact.path_or_url).match(
      /^\/api\/offload\/media\/([^/?#]+)\/([^/?#]+)$/,
    );
    const offloadRunId = artifact.offload_run_id || (offloadMatch ? decodeURIComponent(offloadMatch[1]) : null);
    const offloadFile = artifact.filename || (offloadMatch ? decodeURIComponent(offloadMatch[2]) : null);
    if (offloadRunId && offloadFile && typeof ctx.kernelBridge?.offloadMedia === 'function') {
      const res = await ctx.kernelBridge
        .offloadMedia({ runId: offloadRunId, filename: offloadFile })
        .catch(() => null);
      if (!res) return null;
      if (typeof res.base64 === 'string' && res.base64.length > 0) {
        const mime = res.mime || artifact.mime || 'application/octet-stream';
        if (mime.startsWith('video/') && typeof atob === 'function' && typeof Blob === 'function' && typeof URL?.createObjectURL === 'function') {
          try {
            const bin = atob(res.base64);
            const bytes = new Uint8Array(bin.length);
            for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
            return URL.createObjectURL(new Blob([bytes], { type: mime }));
          } catch {
            // fall through to dataUrl
          }
        }
        return `data:${mime};base64,${res.base64}`;
      }
      if (typeof res.dataUrl === 'string' && (res.dataUrl.startsWith('data:image/') || res.dataUrl.startsWith('data:video/'))) {
        return res.dataUrl;
      }
      return null;
    }

    // 2. Child coding session workspace files via dshPreview
    if (!artifact?.connection_id || !artifact?.session_id) return null;
    if (typeof ctx.kernelBridge?.dshPreview !== 'function') return null;
    const res = await ctx.kernelBridge
      .dshPreview({
        connectionId: artifact.connection_id,
        sessionId: artifact.session_id,
        path: artifact.path_or_url,
      })
      .catch(() => null);
    if (!res) return null;
    if (
      typeof res.dataUrl === 'string' &&
      (res.dataUrl.startsWith('data:image/') || res.dataUrl.startsWith('data:video/'))
    ) {
      return res.dataUrl;
    }
    if (typeof res.base64 === 'string' && res.base64.length > 0) {
      const mime = res.mime || res.mediaType || 'image/webp';
      return `data:${mime};base64,${res.base64}`;
    }
    return null;
  }

  async function cancelOrchestration(runId) {
    if (!runId || typeof ctx.kernelBridge?.orchestrationCancel !== 'function') return null;
    const res = await ctx.kernelBridge.orchestrationCancel(runId).catch(() => null);
    await refreshOrchestrations();
    return res;
  }

  async function approveAction(cardId) {
    const existing = pendingApprovals.value.find(c => c.id === cardId);
    const sessionId = existing?.conversationId || existing?.conversation_id || streamingSessionId.value || null;
    updateCardStatus(cardId, 'running');
    jarvisStreaming.value = true;
    let res = null;
    let errMsg = '';
    try {
      if (typeof ctx.kernelBridge?.jarvisApprove === 'function') {
        res = await ctx.kernelBridge.jarvisApprove(cardId);
      }
      if (res && res.ok === false) {
        errMsg = String(res.error || res.reply || 'RESUME_AFTER_APPROVAL_FAILED');
        updateCardStatus(cardId, 'failed', errMsg);
      } else {
        updateCardStatus(cardId, 'approved');
        if (Array.isArray(res?.cards) && res.cards.length > 0 && typeof ctx.appendAssistantCards === 'function') {
          ctx.appendAssistantCards(res.cards, sessionId);
        }
        if (res?.async) {
          ensureWorkerPolling(sessionId);
        }
        if (res?.approval && typeof res.approval === 'object') {
          upsertApproval(res.approval);
        }
      }
    } catch (err) {
      errMsg = String(err?.message || err || 'APPROVE_REQUEST_FAILED');
      updateCardStatus(cardId, 'failed', errMsg);
    } finally {
      jarvisStreaming.value = false;
    }
    if (typeof ctx.reload === 'function') {
      await ctx.reload();
    }
    try {
      await refreshJarvisState(sessionId);
    } catch {}
    try {
      await ctx.loadPersonalOps?.();
    } catch {}
  }

  async function rejectAction(cardId) {
    const existing = pendingApprovals.value.find(c => c.id === cardId);
    const sessionId = existing?.conversationId || existing?.conversation_id || streamingSessionId.value || null;
    updateCardStatus(cardId, 'rejected');
    jarvisStreaming.value = true;
    let res = null;
    try {
      if (typeof ctx.kernelBridge?.jarvisReject === 'function') {
        res = await ctx.kernelBridge.jarvisReject(cardId).catch(() => null);
      }
      if (res?.approval && typeof res.approval === 'object') {
        upsertApproval(res.approval);
      }
    } finally {
      jarvisStreaming.value = false;
    }
    if (typeof ctx.reload === 'function') {
      await ctx.reload();
    }
    try {
      await refreshJarvisState(sessionId);
    } catch {}
  }

  async function undoAutoResolvedTodo(card) {
    const rawDetail = card?.technicalDetail ?? card?.technical_detail;
    let scheduleId = null;
    if (rawDetail && typeof rawDetail === 'object') {
      scheduleId = rawDetail.schedule_id || rawDetail.scheduleId || null;
    } else if (rawDetail) {
      try {
        const parsed = JSON.parse(String(rawDetail));
        scheduleId = parsed?.schedule_id || parsed?.scheduleId || null;
      } catch {
        scheduleId = null;
      }
    }
    if (!scheduleId || typeof ctx.kernelBridge?.scheduleStatus !== 'function') return null;
    const res = await ctx.kernelBridge.scheduleStatus(scheduleId, 'scheduled');
    updateCardStatus(card.id, 'reopened');
    try {
      await (ctx.refreshPersonalOps ?? ctx.loadPersonalOps)?.();
    } catch {}
    return res;
  }

  function openTakeover(cardIdOrObj) {
    let card = null;
    if (cardIdOrObj && typeof cardIdOrObj === 'object') {
      card = cardIdOrObj;
    } else {
      card = pendingApprovals.value.find(c => c.id === cardIdOrObj);
      if (!card) {
        for (const cards of Object.values(messageCards.value)) {
          if (Array.isArray(cards)) {
            const found = cards.find(c => c.id === cardIdOrObj);
            if (found) {
              card = found;
              break;
            }
          }
        }
      }
      if (!card) {
        card = { id: cardIdOrObj };
      }
    }
    activeTakeover.value = {
      id: card.id || ('takeover-' + Date.now()),
      title: card.title || '',
      summary: card.summary || '',
      url: card.url || '',
      width: card.width || 390,
      height: card.height || 844,
      desktopMode: Boolean(card.desktopMode),
    };
    return activeTakeover.value;
  }

  async function completeTakeover(takeoverId) {
    const id = takeoverId || activeTakeover.value?.id;
    if (id && typeof ctx.kernelBridge?.browserTakeoverComplete === 'function') {
      await ctx.kernelBridge.browserTakeoverComplete(id).catch(() => null);
    }
    if (id) {
      updateCardStatus(id, 'approved');
    }
    activeTakeover.value = null;
    if (typeof ctx.reload === 'function') {
      await ctx.reload().catch(() => null);
    }
  }

  function closeTakeover() {
    activeTakeover.value = null;
  }

  async function refreshSiteSessions() {
    if (typeof ctx.kernelBridge?.browserSessionsList === 'function') {
      try {
        const list = await ctx.kernelBridge.browserSessionsList().catch(() => null);
        if (Array.isArray(list)) {
          siteSessions.value = [...list];
          return siteSessions.value;
        }
      } catch {}
    }
    return siteSessions.value;
  }

  async function openSiteForLogin(targetUrl) {
    let res = null;
    if (typeof ctx.kernelBridge?.browserSessionOpen === 'function') {
      res = await ctx.kernelBridge.browserSessionOpen(targetUrl).catch(() => null);
    }
    const takeoverId = res?.takeoverId || res?.takeover_id || res?.id || (`site-login-${Date.now()}`);
    const resolvedUrl = res?.url || targetUrl;
    activeTakeover.value = {
      id: takeoverId,
      title: 'Site Login',
      summary: resolvedUrl,
      url: resolvedUrl,
      width: 390,
      height: 844,
      desktopMode: false,
    };
    return activeTakeover.value;
  }

  async function clearSiteSession(domain) {
    if (typeof ctx.kernelBridge?.browserSessionClear === 'function') {
      await ctx.kernelBridge.browserSessionClear(domain).catch(() => null);
    }
    await refreshSiteSessions();
  }

  let confirmedProactivity = null;
  let proactivitySeq = 0;
  let confirmedProactivitySeq = 0;

  async function refreshProactivity() {
    if (typeof ctx.kernelBridge?.proactivityGet === 'function') {
      try {
        const res = await ctx.kernelBridge.proactivityGet().catch(() => null);
        if (res && typeof res === 'object') {
          const next = {
            ...proactivityState.value,
            ...res,
          };
          proactivityState.value = next;
          confirmedProactivity = { ...next };
          confirmedProactivitySeq = proactivitySeq;
          return proactivityState.value;
        }
      } catch {}
    }
    return proactivityState.value;
  }

  async function saveProactivity(levelOrObj, quietHoursStart, quietHoursEnd) {
    if (!confirmedProactivity) {
      confirmedProactivity = { ...proactivityState.value };
    }
    let level = proactivityState.value.level;
    let qStart = proactivityState.value.quietHoursStart || '22:00';
    let qEnd = proactivityState.value.quietHoursEnd || '08:00';

    if (levelOrObj && typeof levelOrObj === 'object') {
      if (levelOrObj.level !== undefined) level = Number(levelOrObj.level);
      if (levelOrObj.quietHoursStart !== undefined) qStart = levelOrObj.quietHoursStart;
      if (levelOrObj.quietHoursEnd !== undefined) qEnd = levelOrObj.quietHoursEnd;
    } else if (levelOrObj !== undefined) {
      level = Number(levelOrObj);
      if (quietHoursStart !== undefined) qStart = quietHoursStart;
      if (quietHoursEnd !== undefined) qEnd = quietHoursEnd;
    }

    const nextState = {
      level,
      quietHoursStart: qStart,
      quietHoursEnd: qEnd,
    };
    const seq = ++proactivitySeq;
    proactivityState.value = nextState;

    if (typeof ctx.kernelBridge?.proactivitySet !== 'function') {
      if (seq === proactivitySeq) {
        proactivityState.value = { ...confirmedProactivity };
      }
      return { ok: false, state: proactivityState.value };
    }

    try {
      const res = await ctx.kernelBridge.proactivitySet(nextState);
      if (res === false || res?.ok === false) {
        if (seq === proactivitySeq) {
          proactivityState.value = { ...confirmedProactivity };
        }
        return { ok: false, state: proactivityState.value };
      }
      if (seq >= confirmedProactivitySeq) {
        confirmedProactivity = { ...nextState };
        confirmedProactivitySeq = seq;
      }
      if (seq === proactivitySeq) {
        proactivityState.value = { ...confirmedProactivity };
      }
      return { ok: true, state: proactivityState.value };
    } catch {
      if (seq === proactivitySeq) {
        proactivityState.value = { ...confirmedProactivity };
      }
      return { ok: false, state: proactivityState.value };
    }
  }

  async function saveRoutine(cardId) {
    updateCardStatus(cardId, 'approved');
    if (typeof ctx.reload === 'function') {
      await ctx.reload();
    }
  }

  function handleStreamEvent(evt, { sessionId, requestId, messageId, content, onDelta }) {
    if (!evt || typeof evt !== 'object') return;
    const type = evt.type || evt.event;
    if (type === 'status') {
      if (evt.mood === 'speaking') {
        jarvisSpeaking.value = true;
      } else if (evt.mood === 'thinking') {
        jarvisSpeaking.value = false;
      }
    } else if (type === 'text_delta') {
      const delta = evt.text ?? evt.delta ?? '';
      streamingReplyText.value += delta;
      jarvisSpeaking.value = true;
      onDelta?.(streamingReplyText.value);
    } else if (type === 'task_dispatched') {
      const taskId = evt.taskId || evt.task_id || evt.task?.task_id || evt.task?.id;
      if (taskId) {
        upsertWorkerTask(
          {
            task_id: taskId,
            conversation_id: evt.conversationId || evt.conversation_id || sessionId || null,
            title: evt.title || evt.task?.title || evt.objective || '',
            objective: evt.objective || evt.task?.objective || evt.title || '',
            maker_model: evt.makerModel || evt.maker_model || evt.task?.maker_model || '',
            status: evt.status || 'running',
            steps: Array.isArray(evt.steps) ? evt.steps : [],
          },
          sessionId,
        );
        ensureWorkerPolling(sessionId);
      }
    } else if (type === 'followup_batched') {
      const targetId =
        evt.taskId ||
        evt.task_id ||
        activeWorkerTasks.value.find(t => !sessionId || t.conversation_id === sessionId)
          ?.task_id ||
        activeWorkerTasks.value[0]?.task_id;
      if (targetId) {
        const existing = workerTasks.value.find(t => t.task_id === targetId);
        upsertWorkerTask(
          {
            task_id: targetId,
            conversation_id: existing?.conversation_id || sessionId || null,
            status: existing?.status || 'running',
            followupBatched: true,
            followupCount:
              evt.batchedCount ??
              evt.batched_count ??
              Number(existing?.followupCount || 0) + 1,
            followupSummary: String(evt.summary ?? evt.note ?? content ?? '').trim(),
          },
          sessionId,
        );
        ensureWorkerPolling(sessionId);
      }
    } else if (type === 'card' && evt.card) {
      const targetKey = requestId || messageId;
      if (targetKey) {
        if (!messageCards.value[targetKey]) {
          messageCards.value[targetKey] = [];
        }
        messageCards.value[targetKey].push(evt.card);
      }
      if (evt.card.kind === 'todo_auto_resolved') {
        try {
          void (ctx.refreshPersonalOps ?? ctx.loadPersonalOps)?.();
        } catch {}
      }
    } else if (type === 'card_status_changed' && (evt.card_id || evt.cardId)) {
      updateCardStatus(evt.card_id || evt.cardId, evt.status || 'auto_dismissed');
    } else if (type === 'approval_required' && evt.approval) {
      const norm = {
        id: evt.approval.id,
        kind: 'approval',
        icon: 'shield',
        title: evt.approval.title || 'Approval Required',
        summary: evt.approval.summary || '',
        riskLevel: evt.approval.risk_level || evt.approval.riskLevel || 'side_effect',
        fields: evt.approval.fields || [],
        technicalDetail: evt.approval.technical_detail || evt.approval.technicalDetail || '',
        status: 'pending',
      };
      upsertApproval(norm);
    } else if (type === 'takeover_required' && evt.takeover) {
      const norm = {
        id: evt.takeover.id,
        kind: 'takeover',
        icon: 'browser',
        title: evt.takeover.title || 'Browser Takeover Required',
        summary: evt.takeover.summary || '',
        riskLevel: 'side_effect',
        fields: evt.takeover.url ? [{ label: 'URL', value: evt.takeover.url }] : [],
        status: 'pending',
        url: evt.takeover.url,
      };
      upsertApproval(norm);
    } else if (type === 'done') {
      if (evt.message_id && requestId && messageCards.value[requestId]) {
        messageCards.value[evt.message_id] = messageCards.value[requestId];
      }
    }
  }

  async function runJarvisTurn({ sessionId, requestId, messageId, content, attachments = [], onDelta }) {
    jarvisStreaming.value = true;
    jarvisSpeaking.value = false;
    lastTurnStoppedByUser.value = false;
    streamingReplyText.value = '';
    streamingSessionId.value = sessionId;
    const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
    activeTurnAbortController = controller;
    const wireAttachments = Array.isArray(attachments) && attachments.length > 0 ? attachments : undefined;

    try {
      if (isBobNodeRuntime()) {
        try {
          const res = await streamJarvisTurn(
            { sessionId, requestId, messageId, content, ...(wireAttachments ? { attachments: wireAttachments } : {}) },
            evt => handleStreamEvent(evt, { sessionId, requestId, messageId, content, onDelta }),
            { signal: controller?.signal },
          );
          return res || { id: requestId, ok: true };
        } catch (streamErr) {
          const msg = String(streamErr?.message || '');
          if (streamErr?.name === 'AbortError' || controller?.signal?.aborted || lastTurnStoppedByUser.value) {
            return { id: requestId, ok: true, stopped: true };
          }
          if (!msg.includes('HTTP_404') && !msg.includes('NOT_FOUND')) {
            throw streamErr;
          }
        }
      } else {
        const hm = ctx.getHomeModeState ? ctx.getHomeModeState() : getHomeModeState();
        if (
          hm?.mode === HOME_MODE_REMOTE &&
          hm?.remoteOrigin &&
          typeof ctx.kernelBridge?.remoteHomeStream === 'function'
        ) {
          try {
            const res = await ctx.kernelBridge.remoteHomeStream(hm.remoteOrigin, {
              sessionId,
              requestId,
              messageId,
              content,
              ...(wireAttachments ? { attachments: wireAttachments } : {}),
            });
            if (controller?.signal?.aborted || lastTurnStoppedByUser.value) {
              return { id: requestId, ok: true, stopped: true };
            }
            const events = Array.isArray(res?.events) ? res.events : [];
            for (const evt of events) {
              handleStreamEvent(evt, { sessionId, requestId, messageId, content, onDelta });
            }
            const doneEvt =
              res?.done && res.done !== null && typeof res.done === 'object' ? res.done : null;
            return doneEvt || { id: requestId, ok: true };
          } catch (remoteStreamErr) {
            if (remoteStreamErr?.name === 'AbortError' || controller?.signal?.aborted || lastTurnStoppedByUser.value) {
              return { id: requestId, ok: true, stopped: true };
            }
            const rmsg = String(remoteStreamErr?.message || '');
            if (
              !rmsg.includes('HTTP_404') &&
              !rmsg.includes('NOT_FOUND') &&
              !rmsg.includes('HTTP_401') &&
              !rmsg.includes('CLIENT_CREDENTIAL_INVALID')
            ) {
              throw remoteStreamErr;
            }
          }
        }
      }

      if (controller?.signal?.aborted || lastTurnStoppedByUser.value) {
        return { id: requestId, ok: true, stopped: true };
      }

      // Fallback 1: kernelBridge.jarvisChat
      if (typeof ctx.kernelBridge?.jarvisChat === 'function') {
        try {
          const res = await ctx.kernelBridge.jarvisChat({
            sessionId,
            requestId,
            messageId,
            content,
            ...(wireAttachments ? { attachments: wireAttachments } : {}),
          });
          const taskPayload = res?.dispatched_task || res?.worker_task || null;
          if (taskPayload && (taskPayload.task_id || taskPayload.taskId)) {
            upsertWorkerTask(taskPayload, sessionId);
            ensureWorkerPolling(sessionId);
          } else if (res?.mode === 'task_dispatched' && (res.task_id || res.taskId)) {
            upsertWorkerTask(res, sessionId);
            ensureWorkerPolling(sessionId);
          }
          return res;
        } catch (chatErr) {
          const cmsg = String(chatErr?.message || '');
          if (
            !cmsg.includes('UNKNOWN_COMMAND') &&
            !cmsg.includes('HTTP_400') &&
            !cmsg.includes('NOT_FOUND')
          ) {
            throw chatErr;
          }
        }
      }

      // Fallback 2: kernelBridge.assistantExecute
      if (typeof ctx.kernelBridge?.assistantExecute === 'function') {
        return await ctx.kernelBridge.assistantExecute(requestId);
      }

      return { id: requestId, ok: true };
    } finally {
      if (activeTurnAbortController === controller) {
        activeTurnAbortController = null;
      }
      jarvisStreaming.value = false;
      jarvisSpeaking.value = false;
      try {
        void ctx.loadPersonalOps?.();
      } catch {}
    }
  }

  async function stopJarvisTurn({ sessionId = null, cancelWorkers = false } = {}) {
    lastTurnStoppedByUser.value = true;
    try {
      activeTurnAbortController?.abort?.();
    } catch {}
    jarvisStreaming.value = false;
    jarvisSpeaking.value = false;
    if (cancelWorkers) {
      const targets = activeWorkerTasks.value.filter(
        task => !sessionId || !task.conversation_id || task.conversation_id === sessionId,
      );
      await Promise.all(targets.map(task => cancelWorkerTask(task.task_id).catch(() => null)));
    }
    return { stopped: true };
  }

  const state = {
    hasProCluster,
    widgets,
    installedFeatures,
    customFeatureWidgets,
    featureErrors,
    trialFeatures,
    refreshFeatures,
    keepFeature,
    rollbackFeature,
    reportFeatureError,
    toggleFeature,
    callFeatureRoute,
    saveFeatureStorage,
    MAX_FEATURE_STORAGE_BYTES,
    editingWidgets,
    widgetSheetOpen,
    toggleWidgetEnabled,
    moveWidget,
    resetWidgets,
    visibleWidgets,
    jarvisStreaming,
    jarvisSpeaking,
    lastTurnStoppedByUser,
    streamingReplyText,
    streamingSessionId,
    stopJarvisTurn,
    workerTasks,
    activeWorkerTasks,
    refreshWorkerTasks,
    cancelWorkerTask,
    ensureWorkerPolling,
    stopWorkerPolling,
    messageCards,
    pendingApprovals,
    pendingApprovalCount,
    orchestrationRuns,
    activeOrchestrationRuns,
    reviewOrchestrationCards,
    refreshOrchestrations,
    stopOrchestrationPolling,
    acceptOrchestration,
    continueOrchestration,
    cancelOrchestration,
    previewOrchestrationArtifact,
    budgetState,
    orbMood,
    cardsForMessage,
    refreshJarvisState,
    approveAction,
    rejectAction,
    undoAutoResolvedTodo,
    openTakeover,
    completeTakeover,
    closeTakeover,
    activeTakeover,
    siteSessions,
    refreshSiteSessions,
    openSiteForLogin,
    clearSiteSession,
    proactivityState,
    refreshProactivity,
    saveProactivity,
    saveRoutine,
    runJarvisTurn,
  };

  ctx.jarvisHome = state;
  return state;
}
