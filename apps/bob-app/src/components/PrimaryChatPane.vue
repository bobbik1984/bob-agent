<script setup>
import { computed, inject, nextTick, onUnmounted, provide, ref, watch } from 'vue';
import DshSessions from './DshSessions.vue';
import {createChatScroll} from '../chat-scroll.mjs';
import { countTodayPendingTodos } from '../assistant-home-entry.mjs';
import { appendComparePrompt, formatElapsedTimer, sanitizeShareableMediaUrl } from '../mobile-ux-helpers.mjs';
import MessageContent from './MessageContent.vue';
import { TERMINAL_ROD_FRAMES } from '../thinking-process.mjs';
import JarvisOrb from './JarvisOrb.vue';
import ActionCard from './ActionCard.vue';
import JarvisWidgetGrid from './JarvisWidgetGrid.vue';
import FeatureTrialBanner from './FeatureTrialBanner.vue';
import VirtualBrowserModal from './VirtualBrowserModal.vue';
import AiForumReviewModal from './AiForumReviewModal.vue';
import MediaLightboxModal from './MediaLightboxModal.vue';

function isStaleWaitingConfirmation(message) {
  return message?.role === 'assistant' && String(message?.content || '').trim() === '[Waiting for confirmation]';
}

const {
  t,
  getProviderLogo,
  canCancelExecution,
  remoteConversation,
  activeDrawer,
  settingsOpen,
  modelHub,
  readiness,
  executionEnabled,
  activeConversationItem,
  fault,
  sessionId,
  assistantConversationId,
  jarvisHome,
  reload,
  startup,
  homeFault,
  executionFault,
  historyRegion,
  loading,
  onHistoryScroll,
  messages,
  directProviderEnabled,
  homeConfigured,
  assistantLink,
  openAssistantTarget,
  assistantPollFailed,
  formatMessageTime,
  copyReply,
  copyState,
  messageStatus,
  messageExecution,
  cancelPending,
  cancel,
  send,
  quickSwitcherOpen,
  quickPopoverRef,
  assistantAutoRouting,
  toggleAutoRouting,
  quickSwitcherSearchQuery,
  discoveringModels,
  discoverLatestModels,
  quickSwitcherProviderId,
  selectorProviders,
  isKeyConfigured,
  quickSwitcherModels,
  activeMainRole,
  selectRoleModel,
  isModelStarred,
  toggleModelStar,
  quickSwitcherProvider,
  quickSwitcherHiddenMatches,
  startCreateConversation,
  input,
  draft,
  updateDraft,
  focusComposer,
  keydown,
  quickPillRef,
  dispatchPending,
  saving,
  executionBlocked,
  activeExecution,
  canSend,
  composerAttachments,
  composerAttachmentsUploading,
  composerUploadSummary,
  composerFileInput,
  ephemeralShareContext,
  clearEphemeralShareContext,
  openComposerFilePicker,
  handleComposerFiles,
  removeComposerAttachment,
  queuedMessages,
  queuedPreview,
  queuePaused,
  pendingSteerItem,
  isMainTurnBusy,
  canStopMainTurn,
  stopActiveTurn,
  steerQueuedMessage,
  sendQueuedItemNow,
  resumeQueuedMessages,
  flushMainQueueNow,
  editQueuedMessage,
  saveEditedQueuedMessage,
  removeQueuedMessageById,
  editMainQueue,
  clearMainQueue,
  historyPullUpDistance,
  onHistoryTouchStart,
  onHistoryTouchMove,
  onHistoryTouchEnd,
  onHistoryWheel,
  switchPrimaryDrawer,
  resumeTarget,
  resumeLastWorkSession,
  dismissResumeTarget,
  personalOps,
  quickTodoReceipt,
  quickTodoBusy,
  captureQuickTodoFromComposer,
  undoQuickTodoFromComposer,
  sendQuickCaptureAsChat,
  reclassifyQuickCapture,
  saveQuickLinkToKnowledge,
  dismissQuickTodoReceipt,
  setComposerDraft,
  aiForumPlugin,
  setAiForumPluginState,
  kernelBridge,
  handleWorkOpenSettingsTab,
} = inject('bobAppShell');

const aiForumModalOpen = ref(false);
const aiForumInitialTopic = ref('');
const aiForumEnabled = computed(() => Boolean(aiForumPlugin?.value?.installed && aiForumPlugin?.value?.enabled));
function openAiForumModal(prefillText = '') {
  aiForumInitialTopic.value = String(prefillText || draft?.value || '').trim();
  aiForumModalOpen.value = true;
}
function handleAiForumBringBack(summaryText) {
  if (typeof setComposerDraft === 'function') setComposerDraft(summaryText);
  focusComposer?.();
}

const mediaLightboxOpen = ref(false);
const mediaLightboxItems = ref([]);
const mediaLightboxIndex = ref(0);
const mediaLightboxCompareHandler = ref(null);
function openMediaLightbox(items, idx = 0, options = {}) {
  if (!Array.isArray(items) || !items.length) return;
  mediaLightboxItems.value = items;
  mediaLightboxIndex.value = Number(idx) || 0;
  mediaLightboxCompareHandler.value = typeof options?.onCompare === 'function' ? options.onCompare : null;
  mediaLightboxOpen.value = true;
}
function handleLightboxCompare({ item, index }) {
  const safeRef = sanitizeShareableMediaUrl(item?.shareUrl);
  const label = item?.title || `#${index + 1}`;
  const refSuffix = safeRef ? ` (${safeRef})` : ` (#${index + 1})`;
  const prompt = t('mediaLightboxComparePrompt', { title: `${label}${refSuffix}` });
  if (typeof mediaLightboxCompareHandler.value === 'function') {
    mediaLightboxCompareHandler.value(prompt);
    return;
  }
  const nextText = appendComparePrompt(draft?.value || '', prompt);
  if (typeof updateDraft === 'function') {
    updateDraft({ target: { value: nextText } });
  } else if (typeof setComposerDraft === 'function') {
    setComposerDraft(nextText);
  }
  focusComposer?.();
  void nextTick(() => input?.value?.focus?.());
}
provide('openMediaLightbox', openMediaLightbox);

const emptyHome = computed(() => !loading.value && !messages.value.length && !jarvisHome?.widgetSheetOpen?.value);
const emptyHeight = ref(400);
let emptyObserver;
watch(historyRegion, region => {
  emptyObserver?.disconnect();
  if (!region || typeof ResizeObserver === 'undefined') return;
  emptyObserver = new ResizeObserver(() => { emptyHeight.value = region.clientHeight; });
  emptyObserver.observe(region);
}, { flush: 'post' });
onUnmounted(() => emptyObserver?.disconnect());
const awayFromLatest=ref(false),chatContent=ref(null);
const chatScroll=createChatScroll(value=>{awayFromLatest.value=value;});
watch([historyRegion,chatContent],()=>chatScroll.bind(historyRegion.value),{flush:'post'});
watch(sessionId,()=>chatScroll.reset());
function onChatScroll(){chatScroll.scroll();onHistoryScroll();}
function jumpLatest(){chatScroll.bottom();}
onUnmounted(()=>chatScroll.dispose());
const rodIdx = ref(0);
let rodTimer = null;
const elapsedBusySec = ref(0);
let turnStartedAtMs = 0;
let elapsedTimer = null;
const isBusy = computed(() => Boolean(loading.value || dispatchPending.value || saving.value || activeExecution.value));
const isTurnRunning = computed(() => Boolean(dispatchPending.value || saving.value || isMainTurnBusy.value));
const formattedElapsed = computed(() => formatElapsedTimer(elapsedBusySec.value));
const rodFrame = computed(() => `\u2060${TERMINAL_ROD_FRAMES[rodIdx.value % TERMINAL_ROD_FRAMES.length]}\u2060`);
const stripDots = s => String(s ?? '').replace(/\s*(?:…|\.{2,})\s*$/, '');
const streamingMsgId = ref(null);
let initializedSessionId = null;
watch(() => [sessionId.value, (messages.value || []).length], ([sid]) => {
  const list = messages.value || [];
  const last = list[list.length - 1];
  if (sid !== initializedSessionId) {
    initializedSessionId = sid;
    streamingMsgId.value = null;
    return;
  }
  if (last && last.role === 'assistant') {
    streamingMsgId.value = last.id;
  }
}, { immediate: true });
watch(isBusy, val => {
  if (typeof setInterval !== 'function') return;
  if (val && !rodTimer) {
    rodTimer = setInterval(() => { rodIdx.value = (rodIdx.value + 1) % TERMINAL_ROD_FRAMES.length; }, 120);
  } else if (!val && rodTimer) {
    clearInterval(rodTimer);
    rodTimer = null;
  }
}, { immediate: true });
watch([isTurnRunning, sessionId], ([running], [prevRunning, prevSid] = []) => {
  if (typeof setInterval !== 'function') return;
  const sessionChanged = prevSid !== undefined && prevSid !== sessionId.value;
  if (running && (!elapsedTimer || sessionChanged || !prevRunning)) {
    if (elapsedTimer) clearInterval(elapsedTimer);
    turnStartedAtMs = Date.now();
    elapsedBusySec.value = 0;
    elapsedTimer = setInterval(() => {
      elapsedBusySec.value = Math.max(0, Math.floor((Date.now() - turnStartedAtMs) / 1000));
    }, 1000);
  } else if (!running && elapsedTimer) {
    clearInterval(elapsedTimer);
    elapsedTimer = null;
    turnStartedAtMs = 0;
    elapsedBusySec.value = 0;
  }
}, { immediate: true });
onUnmounted(() => {
  if (rodTimer) clearInterval(rodTimer);
  if (elapsedTimer) clearInterval(elapsedTimer);
});

const jarvisOrbMood = computed(() => {
  const mood = jarvisHome?.orbMood?.value || 'idle';
  if (mood !== 'idle') return mood;
  return (dispatchPending?.value || saving?.value || activeExecution?.value) ? 'thinking' : 'idle';
});
const pendingApprovalCount = computed(() => jarvisHome?.pendingApprovalCount?.value || 0);
const isMainJarvisSession = computed(() => !sessionId.value || sessionId.value === assistantConversationId?.value);

const expandedWorkerTasks = ref({});
const cancellingWorkerIds = ref({});

const activeSessionWorkerTasks = computed(() => {
  const list = jarvisHome?.activeWorkerTasks?.value || [];
  return list.filter(
    task =>
      !task.conversation_id ||
      !sessionId.value ||
      task.conversation_id === sessionId.value,
  );
});

function toggleWorkerSteps(taskId) {
  expandedWorkerTasks.value = {
    ...expandedWorkerTasks.value,
    [taskId]: !expandedWorkerTasks.value[taskId],
  };
}

async function handleCancelWorker(taskId) {
  if (!taskId || cancellingWorkerIds.value[taskId]) return;
  cancellingWorkerIds.value = { ...cancellingWorkerIds.value, [taskId]: true };
  try {
    await jarvisHome?.cancelWorkerTask?.(taskId);
  } finally {
    const next = { ...cancellingWorkerIds.value };
    delete next[taskId];
    cancellingWorkerIds.value = next;
  }
}

function latestWorkerStepSummary(task) {
  const steps = task?.steps || [];
  if (steps.length > 0) {
    return steps[steps.length - 1]?.summary || task?.objective || t('workerPreparingSteps');
  }
  return task?.objective || t('workerPreparingSteps');
}

const todayTodoSummary = computed(() =>
  countTodayPendingTodos(personalOps?.value?.schedules || []),
);

function prefillQuickTodo() {
  const prefix = t('ux1ChipQuickTodoPrefix');
  const cur = String(draft?.value || '').trim();
  const next = cur ? (cur.startsWith(prefix.trim()) ? cur : `${prefix}${cur}`) : prefix;
  setComposerDraft?.(next);
}

async function sendStarterPrompt(text) {
  if (!text || !send) return;
  await send({ directText: text });
}

async function handleQuickTodoClick() {
  await captureQuickTodoFromComposer?.();
}

async function handleUndoQuickTodo() {
  await undoQuickTodoFromComposer?.();
}

const editingQueueId = ref(null);
const editingQueueText = ref('');

function startEditQueueItem(item) {
  if (!item?.id) return;
  editingQueueId.value = item.id;
  editingQueueText.value = String(item.text || '');
}

function saveEditQueueItem(id) {
  if (!id) return;
  saveEditedQueuedMessage?.(id, editingQueueText.value);
  editingQueueId.value = null;
  editingQueueText.value = '';
}

function cancelEditQueueItem() {
  editingQueueId.value = null;
  editingQueueText.value = '';
}

watch(queuedMessages, list => {
  if (editingQueueId.value && !(list || []).some(item => item.id === editingQueueId.value)) {
    editingQueueId.value = null;
    editingQueueText.value = '';
  }
});
</script>

<template>
    <!-- Primary View 1: 对话 (Chat) -->
    <div v-show="remoteConversation && activeDrawer === 'chat' && !settingsOpen" class="remote-session-host"><DshSessions v-if="remoteConversation" :key="remoteConversation.node.id + remoteConversation.session.id" :target="remoteConversation" :nodes="modelHub.state.remote_nodes || []" /></div>
    <main v-show="activeDrawer === 'chat' && !settingsOpen && !remoteConversation" class="main">
      <!-- Non-intrusive 1-click resume for previous engineering/remote session (WP-UX1) -->
      <div v-if="isMainJarvisSession && resumeTarget" class="ux1-resume-pill" role="region">
        <span class="ux1-resume-text">{{ t('ux1ResumeBannerLabel', { title: resumeTarget.title }) }}</span>
        <div class="ux1-resume-actions">
          <button type="button" class="ux1-resume-btn" @click="resumeLastWorkSession">{{ t('ux1ResumeBtn') }}</button>
          <button type="button" class="ux1-dismiss-btn" :aria-label="t('close')" @click="dismissResumeTarget">×</button>
        </div>
      </div>
      <!-- Jarvis Sticky Bar & Widget Sheet when conversation has messages -->
      <div v-if="messages?.length && isMainJarvisSession && (pendingApprovalCount || activeSessionWorkerTasks.length || jarvisHome?.widgetSheetOpen?.value)" class="jarvis-sticky-bar">
        <JarvisOrb
          size="compact"
          :mood="jarvisOrbMood"
          :badge-count="pendingApprovalCount"
          :interactive="true"
          @activate="jarvisHome && (jarvisHome.widgetSheetOpen.value = !jarvisHome.widgetSheetOpen.value)"
        />
        <button
          type="button"
          class="jarvis-sheet-toggle-btn"
          :aria-expanded="jarvisHome?.widgetSheetOpen?.value"
          @click="jarvisHome && (jarvisHome.widgetSheetOpen.value = !jarvisHome.widgetSheetOpen.value)"
        >
          <span>{{ t(jarvisHome?.widgetSheetOpen?.value ? 'jarvisCloseWidgetsSheet' : 'jarvisOpenWidgetsSheet') }}</span>
          <svg class="chevron-svg" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2">
            <path :d="jarvisHome?.widgetSheetOpen?.value ? 'm18 15-6-6-6 6' : 'm6 9 6 6 6-6'" />
          </svg>
        </button>
      </div>
      <div v-if="messages?.length && isMainJarvisSession && jarvisHome?.widgetSheetOpen?.value" class="jarvis-widget-sheet">
        <JarvisWidgetGrid />
      </div>
      <div
        v-if="activeConversationItem && !activeConversationItem.target_device_online"
        class="notice"
        role="status"
      >
        <span>{{ activeConversationItem.status_reason || t('offlineImmediateDisabled') }}</span>
      </div>
      <div v-if="fault" class="notice" role="alert">
        <span>{{ t(fault) }}</span>
        <button type="button" @click="sessionId ? reload() : startup()">{{ t('reload') }}</button>
      </div>
      <div v-if="homeFault" class="notice" role="status">{{ t('homeSyncUnconfirmed') }}</div>
      <div v-if="executionFault" class="notice" role="alert">
        <span>{{ t(executionFault) }}</span>
        <button type="button" @click="reload">{{ t('checkStatus') }}</button>
      </div>
      <section
        ref="historyRegion"
        class="history"
        :class="{ 'history-empty-home': emptyHome, 'history-empty-tight': emptyHome && emptyHeight < 240 }"
        :style="emptyHome ? { '--empty-orb-size': Math.max(28, Math.min(144, emptyHeight * 0.38)) + 'px' } : undefined"
        tabindex="0"
        :aria-label="t('conversation')"
        aria-live="polite"
        :aria-busy="loading"
        @scroll.passive="onChatScroll"
        @touchstart.passive="onHistoryTouchStart"
        @touchmove.passive="onHistoryTouchMove"
        @touchend.passive="onHistoryTouchEnd"
        @touchcancel.passive="onHistoryTouchEnd"
        @wheel.passive="onHistoryWheel"
      >
        <div ref="chatContent" data-chat-content :class="{ 'empty-conversation-stage': !loading && !messages.length && !jarvisHome?.widgetSheetOpen?.value }">
        <div v-if="loading && !messages.length" class="empty loading-brand">
          <JarvisOrb size="hero" mood="thinking" :interactive="false" />
          <p>{{ t('loading') }}</p>
        </div>
        <div v-else-if="!messages.length" class="empty jarvis-home-stage">
          <JarvisOrb
            size="hero"
            :mood="jarvisOrbMood"
            :badge-count="pendingApprovalCount"
            @activate="focusComposer"
          />
          <h1>{{ t('startTitle') }}</h1>
          <p>{{ t('assistantStartHint') }}</p>
          <button
            v-if="isMainJarvisSession"
            type="button"
            class="empty-exec-capsule"
            @click="startCreateConversation?.(null)"
          >
            <span class="empty-exec-dot" aria-hidden="true"></span>
            <span class="empty-exec-text">
              <strong>{{ t('defaultAssistant') }} · {{ activeMainRole?.model_name || activeMainRole?.model_id }}</strong>
              <small>{{ t('emptyExecCapsuleSub') }}</small>
            </span>
            <span class="empty-exec-switch">{{ t('emptyExecCapsuleSwitch') }}</span>
          </button>
          <button
            v-if="isMainJarvisSession && todayTodoSummary.totalPending > 0"
            type="button"
            class="ux1-today-summary-pill"
            @click="switchPrimaryDrawer?.('schedule')"
          >
            {{ t('ux1TodayTodosSummary', { total: todayTodoSummary.totalPending, due: todayTodoSummary.dueToday }) }}
          </button>
          <div v-if="isMainJarvisSession" class="ux1-starter-chips">
            <button type="button" class="ux1-starter-chip" @click="prefillQuickTodo">
              {{ t('ux1ChipQuickTodo') }}
            </button>
            <button type="button" class="ux1-starter-chip" @click="sendStarterPrompt(t('ux1ChipReviewTodayPrompt'))">
              {{ t('ux1ChipReviewToday') }}
            </button>
            <button type="button" class="ux1-starter-chip" @click="switchPrimaryDrawer?.('inbox')">
              {{ t('ux1ChipTriageInbox') }}
            </button>
            <button type="button" class="ux1-starter-chip" @click="startCreateConversation?.(null)">
              {{ t('ux1ChipNewProjectSession') }}
            </button>
          </div>
          <JarvisWidgetGrid v-if="jarvisHome?.widgetSheetOpen?.value" />
        </div>
        <article
          v-for="(message, msgIdx) in messages"
          :key="message.id" :data-chat-anchor="message.id"
          class="message"
          :class="{ 'assistant-message': message.role === 'assistant' }"
        >
          <span v-if="message.role === 'assistant'" class="message-state">
            {{
              t(
                message.source === 'native_session_result' ? 'assistantNativeReply' : ['direct_provider', 'replica_direct_provider'].includes(message.source)
                  ? 'assistantDirectReply'
                  : ['codex_execution', 'home_codex_execution'].includes(message.source)
                    ? 'assistantLiveReply'
                    : 'assistantReply',
              )
            }}
          </span>
          <span v-if="message.source === 'native_session_result'" class="message-state">{{ t('assistantNativeResult') }}</span>
          <div
            v-if="isStaleWaitingConfirmation(message)"
            class="waiting-confirmation-notice"
            role="status"
          >
            {{
              jarvisHome?.cardsForMessage(message)?.length
                ? t('waitingForConfirmationActive')
                : t('waitingForConfirmationExpired')
            }}
          </div>
          <MessageContent v-else :content="message.content" :plain="message.role === 'user'" :stream="message.role === 'assistant' && msgIdx === messages.length - 1 && message.id === streamingMsgId" :live-streaming="Boolean(isTurnRunning && message.role === 'assistant' && msgIdx === messages.length - 1)" />
          <div v-if="jarvisHome?.cardsForMessage(message)?.length" class="message-action-cards">
            <ActionCard
              v-for="c in jarvisHome.cardsForMessage(message)"
              :key="c.id"
              :card="c"
              :preview-artifact="jarvisHome.previewOrchestrationArtifact"
              @approve="jarvisHome.approveAction"
              @reject="jarvisHome.rejectAction"
              @open-takeover="jarvisHome.openTakeover"
              @save-routine="jarvisHome.saveRoutine"
              @orch-accept="jarvisHome.acceptOrchestration"
              @orch-continue="jarvisHome.continueOrchestration"
              @orch-inspect="m => openAssistantTarget({ target_connection_id: m.connection_id, target_session_id: m.session_id, target_title: m.workspace || m.session_id })"
              @undo-todo="jarvisHome.undoAutoResolvedTodo"
            />
          </div>
          <div v-if="assistantLink(message)" class="message-state" role="status">
            <span>{{ t('assistantDispatch_' + assistantLink(message).status) }}</span>
            <button type="button" @click="openAssistantTarget(assistantLink(message))">{{ assistantLink(message).target_title }} · {{ t('assistantOpenOriginal') }}</button>
            <span v-if="assistantPollFailed">{{ t('assistantResultReadFailed') }}</span>
          </div>
          <div class="message-meta-bar">
            <time
              v-if="formatMessageTime(message.created_at || message.createdAt || message.timestamp)"
              class="message-state message-time"
            >
              {{ formatMessageTime(message.created_at || message.createdAt || message.timestamp) }}
            </time>
            <button
              type="button"
              class="copy-reply"
              @click="copyReply(message)"
            >
              {{ t(copyState[message.id] || (message.role === 'assistant' ? 'copyReply' : 'copyMessage')) }}
            </button>
            <button
              v-if="aiForumEnabled && message.content"
              type="button"
              class="copy-reply"
              @click="openAiForumModal(message.content)"
            >
              {{ t('aiForumTriggerBtn') }}
            </button>
            <span class="message-state">{{ t(messageStatus(message)) }}</span>
          </div>
          <button
            v-if="canCancelExecution(messageExecution(message))"
            type="button"
            class="cancel-execution"
            :disabled="cancelPending.has(messageExecution(message).id)"
            @click="cancel(messageExecution(message))"
          >
            {{
              t(
                cancelPending.has(messageExecution(message).id)
                  ? 'requestingStop'
                  : 'stopExecution',
              )
            }}
          </button>
          <span v-if="messageExecution(message)?.status === 'unknown'" class="message-state">
            {{ t('noAutomaticReplay') }}
          </span>
        </article>
        <article
          v-if="jarvisHome?.jarvisStreaming?.value && jarvisHome?.streamingSessionId?.value === sessionId && jarvisHome?.streamingReplyText?.value"
          class="message assistant-message streaming-live-bubble"
        >
          <span class="message-state">{{ t('assistantReply') }}</span>
          <MessageContent :content="jarvisHome.streamingReplyText.value" :stream="true" :live-streaming="true" />
        </article>
        <div v-if="jarvisHome?.pendingApprovals?.value?.length || jarvisHome?.reviewOrchestrationCards?.value?.length" class="pending-approvals-stream">
          <ActionCard
            v-for="card in jarvisHome.pendingApprovals.value"
            :key="card.id"
            :card="card"
            @approve="jarvisHome.approveAction"
            @reject="jarvisHome.rejectAction"
            @open-takeover="jarvisHome.openTakeover"
            @save-routine="jarvisHome.saveRoutine"
            @undo-todo="jarvisHome.undoAutoResolvedTodo"
          />
          <ActionCard
            v-for="card in jarvisHome.reviewOrchestrationCards.value"
            :key="card.id"
            :card="card"
            :preview-artifact="jarvisHome.previewOrchestrationArtifact"
            @orch-accept="jarvisHome.acceptOrchestration"
            @orch-continue="jarvisHome.continueOrchestration"
            @orch-inspect="m => openAssistantTarget({ target_connection_id: m.connection_id, target_session_id: m.session_id, target_title: m.workspace || m.session_id })"
          />
        </div>
        <div v-if="dispatchPending || saving || activeExecution" class="live-status-container" role="status" aria-live="polite">
          <div v-if="isMainJarvisSession" class="jarvis-live-status-card">
            <JarvisOrb size="compact" :mood="jarvisOrbMood" :interactive="false" />
            <span class="jarvis-live-label">{{ stripDots(t(dispatchPending ? 'requestingExecution' : saving ? 'saving' : 'agentLiveThinking')) }}</span>
          </div>
          <div v-else class="dsh-live-terminal-card">
            <span class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span>
            <span>{{ stripDots(t(dispatchPending ? 'requestingExecution' : saving ? 'saving' : 'agentLiveThinking')) }}</span>
            <span class="terminal-dots" aria-hidden="true"><span>.</span><span>.</span><span>.</span></span>
          </div>
        </div>
        <div v-if="historyPullUpDistance > 10" class="pull-up-refresh-hint" :class="{ ready: historyPullUpDistance >= 36 }" role="status" aria-live="polite">
          <span class="terminal-rod" aria-hidden="true">[{{ rodFrame }}]</span>
          <span>{{ t(historyPullUpDistance >= 36 ? 'releaseToRefresh' : 'pullUpToRefresh') }}</span>
        </div>
        </div>
      </section>
      <div v-if="awayFromLatest" class="chat-jump-row"><button type="button" class="chat-jump-latest" @click="jumpLatest" :aria-label="t('chatJumpLatest')" :title="t('chatJumpLatest')"><svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 4v16m-6-6 6 6 6-6"/></svg></button></div>

      <!-- Background Worker & Active Cross-Node Orchestration Banner (WP-E1.2 + BOB-D-018) -->
      <section
        v-if="activeSessionWorkerTasks.length > 0 || (jarvisHome?.activeOrchestrationRuns?.value?.length || 0) > 0"
        class="jarvis-worker-banner"
        role="region"
        :aria-label="t('workerBannerTitle')"
      >
        <div
          v-for="run in (jarvisHome?.activeOrchestrationRuns?.value || [])"
          :key="run.run_id"
          class="worker-task-card"
        >
          <div class="worker-task-header">
            <div class="worker-task-lead">
              <span class="worker-spinner-chip" aria-hidden="true">
                <svg class="inline-svg-xs worker-spin-svg" viewBox="0 0 24 24">
                  <path d="M21 12a9 9 0 1 1-6.219-8.56" />
                </svg>
              </span>
              <div class="worker-task-meta">
                <div class="worker-title-row">
                  <strong class="worker-task-title">{{ run.title || t('orchBannerTitle') }}</strong>
                  <span class="worker-model-pill">{{ run.connection_id }} · {{ run.harness }}</span>
                  <span class="worker-step-count-pill">
                    {{ t('orchRoundBadge', { current: run.current_round, max: run.max_auto_rounds }) }} · {{ run.stage }}
                  </span>
                </div>
                <p class="worker-latest-summary">{{ run.goal }}</p>
              </div>
            </div>
            <div class="worker-task-actions">
              <button
                v-if="run.session_id"
                type="button"
                class="worker-expand-btn"
                :title="t('cardOrchInspect')"
                :aria-label="t('cardOrchInspect')"
                @click="openAssistantTarget({ target_connection_id: run.connection_id, target_session_id: run.session_id, target_title: run.title })"
              >
                <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
                </svg>
              </button>
              <button
                type="button"
                class="worker-cancel-btn"
                @click="jarvisHome.cancelOrchestration(run.run_id)"
              >
                <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
                  <rect x="6" y="6" width="12" height="12" rx="2" />
                </svg>
                <span>{{ t('workerCancelBtn') }}</span>
              </button>
            </div>
          </div>
        </div>
        <div
          v-for="task in activeSessionWorkerTasks"
          :key="task.task_id"
          class="worker-task-card"
        >
          <div class="worker-task-header">
            <div class="worker-task-lead">
              <span class="worker-spinner-chip" aria-hidden="true">
                <svg class="inline-svg-xs worker-spin-svg" viewBox="0 0 24 24">
                  <path d="M21 12a9 9 0 1 1-6.219-8.56" />
                </svg>
              </span>
              <div class="worker-task-meta">
                <div class="worker-title-row">
                  <strong class="worker-task-title">{{ task.title || t('workerBannerTitle') }}</strong>
                  <span v-if="task.maker_model" class="worker-model-pill">{{ task.maker_model }}</span>
                  <span class="worker-step-count-pill">
                    {{ t('workerStepCount', { count: (task.steps || []).length }) }}
                  </span>
                </div>
                <p class="worker-latest-summary">{{ latestWorkerStepSummary(task) }}</p>
                <p v-if="task.followupBatched" class="worker-followup-note">
                  <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
                    <polyline points="9 10 4 15 9 20" />
                    <path d="M20 4v7a4 4 0 0 1-4 4H4" />
                  </svg>
                  <span>{{ t('workerFollowupMerged') }}</span>
                </p>
              </div>
            </div>

            <div class="worker-task-actions">
              <button
                v-if="(task.steps || []).length > 0"
                type="button"
                class="worker-expand-btn"
                :aria-expanded="Boolean(expandedWorkerTasks[task.task_id])"
                :aria-label="t(expandedWorkerTasks[task.task_id] ? 'workerCollapseSteps' : 'workerExpandSteps')"
                :title="t(expandedWorkerTasks[task.task_id] ? 'workerCollapseSteps' : 'workerExpandSteps')"
                @click="toggleWorkerSteps(task.task_id)"
              >
                <svg class="chevron-svg" viewBox="0 0 24 24" aria-hidden="true">
                  <path :d="expandedWorkerTasks[task.task_id] ? 'm18 15-6-6-6 6' : 'm6 9 6 6 6-6'" />
                </svg>
              </button>
              <button
                type="button"
                class="worker-cancel-btn"
                :disabled="Boolean(cancellingWorkerIds[task.task_id])"
                @click="handleCancelWorker(task.task_id)"
              >
                <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
                  <rect x="6" y="6" width="12" height="12" rx="2" />
                </svg>
                <span>{{ t(cancellingWorkerIds[task.task_id] ? 'workerCancellingBtn' : 'workerCancelBtn') }}</span>
              </button>
            </div>
          </div>

          <ol
            v-if="expandedWorkerTasks[task.task_id] && (task.steps || []).length > 0"
            class="worker-step-ledger"
          >
            <li
              v-for="(step, sIdx) in task.steps"
              :key="step.seq || sIdx"
              class="worker-step-row"
            >
              <span class="worker-step-seq">{{ step.seq || sIdx + 1 }}</span>
              <span v-if="step.tool_name || step.kind" class="worker-step-tool">
                {{ step.tool_name || step.kind }}
              </span>
              <span class="worker-step-text">{{ step.summary }}</span>
            </li>
          </ol>
        </div>
      </section>

      <!-- Persistent 3-Minute Trial Bar above composer during active chat -->
      <FeatureTrialBanner v-if="messages?.length" />

      <form class="composer" @submit.prevent="send">
        <!-- Floating Quick Model Switcher Popover (Anchored cleanly above .composer) -->
        <div
          v-if="quickSwitcherOpen"
          ref="quickPopoverRef"
          class="quick-model-popover"
          @click.stop
        >
          <div class="quick-auto-routing-bar">
            <button
              type="button"
              class="quick-auto-btn"
              :class="{ active: assistantAutoRouting }"
              @click="toggleAutoRouting(); if (assistantAutoRouting) quickSwitcherOpen = false;"
            >
              <div class="auto-btn-content">
                <span class="auto-btn-title">
                  <svg class="inline-svg-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                    <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"></polygon>
                  </svg>
                  {{ t('modelAutoRoute') }}
                </span>
                <span class="auto-btn-desc">{{ t('modelAutoRouteDesc') }}</span>
              </div>
              <span v-if="assistantAutoRouting" class="auto-active-badge">{{ t('enabled') }}</span>
            </button>
          </div>
          <div class="quick-popover-header">
            <input
              v-model="quickSwitcherSearchQuery"
              type="search"
              class="quick-model-search"
              :placeholder="t('quickModelFilterPlaceholder')"
            />
            <button
              type="button"
              class="mini-ghost-btn"
              :disabled="discoveringModels"
              @click="discoverLatestModels(quickSwitcherProviderId)"
            >
              {{ discoveringModels ? t('discoveringModelsBtn') : t('discoverLatestModelsBtn') }}
            </button>
          </div>
          <div class="quick-popover-columns">
            <div class="quick-provider-col">
              <button
                v-for="prov in selectorProviders"
                :key="prov.id"
                type="button"
                class="quick-provider-item"
                :class="{ active: quickSwitcherProviderId === prov.id }"
                @click="quickSwitcherProviderId = prov.id"
              >
                <img :src="getProviderLogo(prov.id)" alt="" class="chip-logo" />
                <span>{{ prov.name }}</span>
                <span
                  v-if="isKeyConfigured(prov.id)"
                  class="key-status-dot configured"
                ></span>
              </button>
            </div>
            <div class="quick-model-col">
              <div
                v-for="mdl in quickSwitcherModels"
                :key="mdl.id"
                class="quick-model-row"
              >
                <button
                  type="button"
                  class="quick-model-item"
                  :class="{
                    selected:
                      activeMainRole.model_id === mdl.id &&
                      activeMainRole.provider_id === quickSwitcherProviderId,
                  }"
                  @click="selectRoleModel('main', quickSwitcherProvider, mdl)"
                >
                  <strong class="quick-model-title-row">
                    <span>{{ mdl.name || mdl.id }}</span>
                    <span v-if="mdl.discovered" class="model-tag-pill">{{
                      t('discoveredModelBadge')
                    }}</span>
                  </strong>
                  <small>{{ mdl.id }}</small>
                </button>
                <button
                  type="button"
                  class="model-star-btn"
                  :class="{ starred: isModelStarred?.(quickSwitcherProviderId, mdl.id) }"
                  :aria-label="t(isModelStarred?.(quickSwitcherProviderId, mdl.id) ? 'unstarModelBtn' : 'starModelBtn')"
                  :title="t(isModelStarred?.(quickSwitcherProviderId, mdl.id) ? 'unstarModelBtn' : 'starModelBtn')"
                  @click.stop="toggleModelStar?.(quickSwitcherProviderId, mdl.id)"
                >
                  <svg viewBox="0 0 24 24" width="14" height="14" :fill="isModelStarred?.(quickSwitcherProviderId, mdl.id) ? 'currentColor' : 'none'" stroke="currentColor" stroke-width="1.9" stroke-linejoin="round" aria-hidden="true">
                    <polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2" />
                  </svg>
                </button>
              </div>
              <template v-if="quickSwitcherHiddenMatches.length">
                <div class="catalog-matches-label">{{ t('catalogHiddenMatchesLabel') }}</div>
                <button
                  v-for="mdl in quickSwitcherHiddenMatches"
                  :key="`hidden-${mdl.id}`"
                  type="button"
                  class="quick-model-item catalog-hidden-chip"
                  @click="selectRoleModel('main', quickSwitcherProvider, mdl)"
                >
                  <strong class="quick-model-title-row">
                    <span>{{ mdl.name || mdl.id }}</span>
                    <span class="model-tag-pill">{{ t('enableCatalogModelBadge') }}</span>
                  </strong>
                  <small>{{ mdl.id }}</small>
                </button>
              </template>
            </div>
          </div>
        </div>

        <div v-if="isMainJarvisSession && quickTodoReceipt" class="ux1-todo-receipt" role="status" aria-live="polite">
          <div class="ux1-todo-receipt-main">
            <span class="ux1-receipt-title">
              {{
                quickTodoReceipt.loading
                  ? t('universalDropParsingLink')
                  : quickTodoReceipt.captureType === 'link'
                    ? t('universalDropLinkReceipt', { title: quickTodoReceipt.title })
                    : (quickTodoReceipt.storedAs || quickTodoReceipt.captureType) === 'idea'
                      ? t('universalDropIdeaReceipt', { title: quickTodoReceipt.title })
                      : t('ux1QuickTodoReceipt', { title: quickTodoReceipt.title })
              }}
            </span>
            <span v-if="quickTodoReceipt.sourceType" class="ux1-receipt-tag">{{ quickTodoReceipt.sourceType }}</span>
            <span v-if="quickTodoReceipt.recommendation" class="ux1-receipt-tag">{{ quickTodoReceipt.recommendation }}</span>
            <span v-if="quickTodoReceipt.durationLabel" class="ux1-receipt-tag">{{ quickTodoReceipt.durationLabel }}</span>
            <span v-if="quickTodoReceipt.dateLabel" class="ux1-receipt-tag">{{ quickTodoReceipt.dateLabel }}</span>
            <span v-if="quickTodoReceipt.projectTitle" class="ux1-receipt-tag">{{ quickTodoReceipt.projectTitle }}</span>
          </div>
          <ul v-if="quickTodoReceipt.keyPoints?.length" class="ux1-receipt-points">
            <li v-for="(pt, idx) in quickTodoReceipt.keyPoints.slice(0, 3)" :key="idx">{{ pt }}</li>
          </ul>
          <div class="ux1-todo-receipt-actions">
            <button
              v-if="!quickTodoReceipt.loading && (quickTodoReceipt.storedAs || quickTodoReceipt.captureType) !== 'todo'"
              type="button"
              class="ux1-receipt-btn"
              @click="reclassifyQuickCapture?.('todo')"
            >
              {{ t('universalDropToTodoBtn') }}
            </button>
            <button
              v-if="!quickTodoReceipt.loading && (quickTodoReceipt.storedAs || quickTodoReceipt.captureType) !== 'idea'"
              type="button"
              class="ux1-receipt-btn"
              @click="reclassifyQuickCapture?.('idea')"
            >
              {{ t('universalDropToIdeaBtn') }}
            </button>
            <button
              v-if="!quickTodoReceipt.loading && quickTodoReceipt.captureType === 'link' && !quickTodoReceipt.savedToKnowledge"
              type="button"
              class="ux1-receipt-btn"
              @click="saveQuickLinkToKnowledge?.()"
            >
              {{ t('universalDropSaveKnowledgeBtn') }}
            </button>
            <span v-if="quickTodoReceipt.savedToKnowledge" class="ux1-receipt-tag">{{ t('universalDropSavedKnowledgeTag') }}</span>
            <button
              v-if="!quickTodoReceipt.loading"
              type="button"
              class="ux1-receipt-btn"
              @click="sendQuickCaptureAsChat?.()"
            >
              {{ t('universalDropSendAsChatBtn') }}
            </button>
            <button type="button" class="ux1-receipt-btn" @click="handleUndoQuickTodo">{{ t('ux1UndoBtn') }}</button>
            <button
              type="button"
              class="ux1-receipt-btn"
              @click="switchPrimaryDrawer?.((quickTodoReceipt.storedAs || quickTodoReceipt.captureType) === 'todo' ? 'schedule' : 'inbox')"
            >
              {{ t('ux1ViewTodosBtn') }}
            </button>
            <button type="button" class="ux1-dismiss-btn" :aria-label="t('close')" @click="dismissQuickTodoReceipt">×</button>
          </div>
        </div>

        <div
          v-if="queuedMessages?.length || pendingSteerItem"
          class="composer-queue-bar composer-queue-panel"
          role="region"
          :aria-label="t('chatQueueRegionAria')"
        >
          <div class="composer-queue-header">
            <div class="composer-queue-meta">
              <span class="composer-queue-badge" :class="{ paused: queuePaused && !pendingSteerItem }">
                {{
                  pendingSteerItem
                    ? t('chatQueueSteeringBadge')
                    : queuePaused
                      ? t('chatQueuePausedCount', { count: queuedMessages.length })
                      : t('chatQueuePendingCount', { count: queuedMessages.length })
                }}
              </span>
              <span v-if="pendingSteerItem" class="composer-queue-preview">
                {{ pendingSteerItem.text }}
              </span>
            </div>
            <div v-if="queuedMessages?.length" class="composer-queue-actions">
              <button
                v-if="queuePaused && !isMainTurnBusy"
                type="button"
                class="composer-queue-btn primary"
                @click="resumeQueuedMessages"
              >
                {{ t('chatQueueResumeAll') }}
              </button>
              <button type="button" class="composer-queue-btn" @click="clearMainQueue">
                {{ t('chatQueueClear') }}
              </button>
            </div>
          </div>

          <ul v-if="queuedMessages?.length" class="composer-queue-list">
            <li v-for="item in queuedMessages" :key="item.id" class="composer-queue-item">
              <template v-if="editingQueueId === item.id">
                <input
                  v-model="editingQueueText"
                  type="text"
                  class="composer-queue-edit-input"
                  :aria-label="t('chatQueueEditInputAria')"
                  @keydown.enter.prevent="saveEditQueueItem(item.id)"
                  @keydown.esc.prevent="cancelEditQueueItem"
                />
                <div class="composer-queue-item-actions">
                  <button type="button" class="composer-queue-btn primary" @click="saveEditQueueItem(item.id)">
                    {{ t('chatQueueSaveEdit') }}
                  </button>
                  <button type="button" class="composer-queue-btn" @click="cancelEditQueueItem">
                    {{ t('chatQueueCancelEdit') }}
                  </button>
                </div>
              </template>
              <template v-else>
                <span class="composer-queue-item-text" :title="item.text">{{ item.text }}</span>
                <div class="composer-queue-item-actions">
                  <button
                    v-if="isMainTurnBusy"
                    type="button"
                    class="composer-queue-btn primary"
                    :disabled="Boolean(pendingSteerItem)"
                    @click="steerQueuedMessage(item.id)"
                  >
                    {{ t('chatQueueSteerNow') }}
                  </button>
                  <button
                    v-else
                    type="button"
                    class="composer-queue-btn primary"
                    @click="sendQueuedItemNow(item.id)"
                  >
                    {{ t('chatQueueSendItemNow') }}
                  </button>
                  <button type="button" class="composer-queue-btn" @click="startEditQueueItem(item)">
                    {{ t('chatQueueEdit') }}
                  </button>
                  <button type="button" class="composer-queue-btn danger" @click="removeQueuedMessageById(item.id)">
                    {{ t('chatQueueDelete') }}
                  </button>
                </div>
              </template>
            </li>
          </ul>

          <p class="composer-queue-disclaimer">{{ t('chatQueueSteerDisclaimer') }}</p>
        </div>
        <div
          v-if="isTurnRunning"
          class="composer-live-timer-bar"
          role="status"
          aria-live="polite"
        >
          <span class="live-timer-dot" aria-hidden="true"></span>
          <span class="live-timer-label">
            {{ stripDots(t(dispatchPending ? 'requestingExecution' : saving ? 'saving' : 'agentLiveThinking')) }}
          </span>
          <span class="live-timer-clock">{{ formattedElapsed }}</span>
        </div>
        <label class="visually-hidden" for="message-input">{{ t('message') }}</label>
        <textarea
          id="message-input"
          ref="input"
          :value="draft"
          :disabled="!sessionId"
          :placeholder="t(isMainTurnBusy ? 'composerBusyPlaceholder' : 'placeholder')"
          rows="2"
          @input="updateDraft"
          @focus="focusComposer"
          @keydown="keydown"
        />
        <div v-if="composerUploadSummary?.activeCount > 0" class="composer-upload-bar" role="status" aria-live="polite">
          <span class="composer-upload-label">{{ t('attachmentUploadSummary', { count: composerUploadSummary.activeCount, total: composerUploadSummary.totalCount, pct: composerUploadSummary.pct }) }}</span>
          <div class="composer-upload-track"><div class="composer-upload-fill" :style="{ width: composerUploadSummary.pct + '%' }"></div></div>
        </div>
        <div v-if="composerAttachments.length || ephemeralShareContext?.text" class="composer-attachments">
          <span v-if="ephemeralShareContext?.text" class="composer-attachment-chip" role="status">
            <span class="chip-file-name">{{ t('shareIntakeOnceChipLabel', { label: ephemeralShareContext.summaryLabel }) }}</span>
            <button type="button" class="chip-remove-btn" :aria-label="t('shareIntakeOnceChipClear')" @click="clearEphemeralShareContext()">×</button>
          </span>
          <span v-for="att in composerAttachments" :key="att.id" class="composer-attachment-chip">
            <span class="chip-file-name">{{ att.name }}</span>
            <span v-if="att.status === 'reading' || att.status === 'uploading'" class="chip-upload-status">{{ t('attachmentReading', { pct: att.progress || 0 }) }}</span>
            <span v-else-if="att.status === 'ready'" class="chip-upload-status staged">{{ t('attachmentReady') }}</span>
            <span v-else-if="att.status === 'error'" class="chip-upload-status error">{{ t('attachmentUploadFailed') }}</span>
            <span v-if="att.status === 'reading' || att.status === 'uploading'" class="chip-progress-track"><span class="chip-progress-fill" :style="{ width: (att.progress || 0) + '%' }"></span></span>
            <button type="button" class="chip-remove-btn" :aria-label="t('removeAttachment')" @click="removeComposerAttachment(att.id)">×</button>
          </span>
        </div>
        <div class="composer-actions">
          <div class="composer-left-tools">
            <input ref="composerFileInput" type="file" multiple class="visually-hidden" @change="handleComposerFiles" />
            <button
              type="button"
              class="composer-tool-btn"
              :disabled="!sessionId"
              :title="t('attachFileBtn')"
              :aria-label="t('attachFileBtn')"
              @click="openComposerFilePicker"
            >
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48" />
              </svg>
            </button>
            <button
              ref="quickPillRef"
              type="button"
              class="composer-model-pill"
              :aria-label="t('quickSwitchModel')"
              :aria-expanded="quickSwitcherOpen"
              @click.stop="
                quickSwitcherProviderId = activeMainRole.provider_id || 'deepseek';
                quickSwitcherOpen = !quickSwitcherOpen;
                if (!quickSwitcherOpen) quickSwitcherSearchQuery = '';
              "
            >
              <template v-if="assistantAutoRouting">
                <svg class="inline-svg-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                  <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"></polygon>
                </svg>
                <span class="pill-model-name">{{ t('modelModePillAuto') }}</span>
                <span class="pill-auto-tag">{{ activeMainRole.model_name || activeMainRole.model_id }}</span>
              </template>
              <template v-else>
                <img
                  :src="getProviderLogo(activeMainRole.provider_id)"
                  alt=""
                  class="pill-logo"
                />
                <span class="pill-model-name">
                  {{ activeMainRole.model_name || activeMainRole.model_id }}
                </span>
              </template>
              <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
                <path d="m6 9 6 6 6-6" />
              </svg>
            </button>
            <button
              v-if="isMainJarvisSession && aiForumEnabled"
              type="button"
              class="composer-model-pill"
              :title="t('aiForumModalTitle')"
              @click="openAiForumModal(draft)"
            >
              <span class="pill-model-name">{{ t('aiForumTriggerBtn') }}</span>
            </button>
            <span v-if="!isMainJarvisSession || dispatchPending || saving || isMainTurnBusy" class="composer-hint-text">
              {{
                t(
                  dispatchPending
                    ? 'requestingExecution'
                    : saving
                      ? 'saving'
                      : isMainTurnBusy
                        ? 'executionBusyHint'
                        : homeConfigured
                          ? 'homeSendHint'
                          : executionEnabled
                            ? 'executeHint'
                            : 'localFirstHint',
                )
              }}
            </span>
          </div>
          <div class="composer-right-actions">
            <button
              v-if="canStopMainTurn"
              type="button"
              class="composer-stop-btn"
              :disabled="activeExecution && cancelPending.has(activeExecution.id)"
              @click="stopActiveTurn"
            >
              {{ t(activeExecution && cancelPending.has(activeExecution.id) ? 'requestingStop' : 'stopExecution') }}
            </button>
            <button type="submit" class="composer-submit-btn" :disabled="!canSend">
              {{ t('send') }}
            </button>
          </div>
        </div>
      </form>
    </main>
    <MediaLightboxModal
      :open="mediaLightboxOpen"
      :items="mediaLightboxItems"
      :initial-index="mediaLightboxIndex"
      @close="mediaLightboxOpen = false"
      @compare="handleLightboxCompare"
    />
    <VirtualBrowserModal />
    <AiForumReviewModal
      :open="aiForumModalOpen"
      :initial-topic="aiForumInitialTopic"
      :plugin="aiForumPlugin"
      :kernel-bridge="kernelBridge"
      @close="aiForumModalOpen = false"
      @bring-back="handleAiForumBringBack"
      @plugin-updated="p => setAiForumPluginState?.(p)"
      @open-plugin-settings="aiForumModalOpen = false; handleWorkOpenSettingsTab?.('plugins')"
    />
</template>

<style scoped>
.remote-session-host {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
  width: 100%;
  margin: 0 auto;
  position: relative;
  overflow: hidden;
}
</style>

<style scoped>
.chat-jump-row{height:0;position:relative;z-index:2;display:flex;justify-content:center;padding:0;transform:translateY(-44px)}
.chat-jump-latest{display:grid;place-items:center;width:34px;height:34px;border-radius:50%;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-secondary);cursor:pointer;transition:color .14s ease,border-color .14s ease}
.chat-jump-latest:hover{color:var(--text-primary);border-color:color-mix(in srgb,var(--text-primary) 28%,var(--border-color))}

/* Centre the empty assistant in the available area above the composer.
   The supporting copy places the sphere slightly above the optical midpoint. */
.history-empty-home { overflow: hidden; display: flex; min-height: 0; }
.empty-conversation-stage { flex: 1; height: 100%; min-height: 0; display: flex; }
.empty-conversation-stage .jarvis-home-stage { min-height: 0; padding-block: 8px; gap: 8px; }
.empty-conversation-stage .jarvis-home-stage p { margin: 0; }
.history-empty-tight .jarvis-home-stage > p { display: none; }
.history-empty-tight .jarvis-home-stage > h1 { font-size: var(--text-sm); margin: 0; }
.history-empty-tight .empty-conversation-stage :deep(.orb-hero) { margin-bottom: 0; }

.empty-conversation-stage .jarvis-home-stage { justify-content: center; }
.empty-conversation-stage :deep(.orb-hero) {
  width: var(--empty-orb-size, 7rem);
  height: var(--empty-orb-size, 7rem);
  flex-shrink: 0;
  margin-bottom: var(--gap-lg);
}
.jarvis-home-stage {
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  padding: var(--gap-lg) var(--gap-md);
  gap: var(--gap-sm);
  width: 100%;
  max-width: 900px;
  margin: 0 auto;
}

.jarvis-sticky-bar {
  position: sticky;
  top: 0;
  z-index: 3;
  display: flex;
  align-items: center;
  gap: var(--gap-sm);
  padding: var(--gap-2xs) var(--gap-md);
  background: var(--bg-primary);
  border-bottom: 1px solid var(--line);
  backdrop-filter: blur(8px);
}

.jarvis-sheet-toggle-btn {
  display: inline-flex;
  align-items: center;
  gap: var(--gap-3xs);
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  border-radius: var(--radius-pill);
  padding: 0.2rem 0.6rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  cursor: pointer;
  transition: color 0.15s ease, background 0.15s ease;
}

.jarvis-sheet-toggle-btn:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.jarvis-widget-sheet {
  padding: var(--gap-sm) var(--gap-md);
  background: var(--bg-secondary);
  border-bottom: 1px solid var(--line);
  max-height: 50vh;
  overflow-y: auto;
}

.message-action-cards,
.pending-approvals-stream {
  display: flex;
  flex-direction: column;
  gap: var(--gap-sm);
  margin-top: var(--gap-xs);
  width: 100%;
}

.streaming-live-bubble {
  border: 1px solid color-mix(in srgb, var(--accent-primary) 28%, var(--line));
  background: var(--bg-secondary);
}

.live-status-container {
  display: flex;
  align-items: center;
  margin: var(--gap-xs) 0;
}

.jarvis-live-status-card {
  display: inline-flex;
  align-items: center;
  gap: var(--gap-sm);
  padding: 0.35rem 0.75rem;
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  border-radius: var(--radius-pill);
}

.jarvis-live-label {
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.jarvis-worker-banner {
  display: flex;
  flex-direction: column;
  gap: var(--gap-xs);
  width: 100%;
  flex-shrink: 0;
}

.worker-task-card {
  display: flex;
  flex-direction: column;
  gap: var(--gap-xs);
  padding: 0.45rem 0.65rem;
  border-radius: var(--radius-card);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 28%, var(--line));
  background: var(--bg-primary);
}

.worker-task-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--gap-sm);
}

.worker-task-lead {
  display: flex;
  align-items: flex-start;
  gap: var(--gap-xs);
  min-width: 0;
  flex: 1;
}

.worker-spinner-chip {
  width: 1.5rem;
  height: 1.5rem;
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--accent-primary) 12%, transparent);
  color: var(--accent-primary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  margin-top: 1px;
}

@keyframes worker-spin {
  to {
    transform: rotate(360deg);
  }
}

.worker-spin-svg {
  animation: worker-spin 0.9s linear infinite;
}

@media (prefers-reduced-motion: reduce) {
  .worker-spin-svg {
    animation: none;
  }
}

.worker-task-meta {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}

.worker-title-row {
  display: flex;
  align-items: center;
  gap: var(--gap-2xs);
  flex-wrap: wrap;
}

.worker-task-title {
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-primary);
}

.worker-model-pill {
  font-size: var(--text-2xs);
  padding: 0.05rem 0.38rem;
  border-radius: var(--radius-pill);
  background: color-mix(in srgb, var(--accent-primary) 12%, transparent);
  color: var(--accent-primary);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 30%, var(--line));
  font-weight: 600;
}

.worker-step-count-pill {
  font-size: var(--text-2xs);
  padding: 0.05rem 0.35rem;
  border-radius: var(--radius-pill);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  border: 1px solid var(--line);
}

.worker-latest-summary {
  margin: 0;
  font-size: var(--text-2xs);
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.worker-followup-note {
  margin: 2px 0 0;
  display: inline-flex;
  align-items: center;
  gap: var(--gap-3xs);
  font-size: var(--text-2xs);
  color: var(--accent-primary);
}

.worker-task-actions {
  display: flex;
  align-items: center;
  gap: var(--gap-2xs);
  flex-shrink: 0;
}

.worker-expand-btn {
  min-height: 1.65rem;
  padding: 0.2rem 0.35rem;
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.worker-cancel-btn {
  min-height: 1.65rem;
  padding: 0.2rem 0.5rem;
  font-size: var(--text-2xs);
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  display: inline-flex;
  align-items: center;
  gap: var(--gap-3xs);
}

.worker-cancel-btn:hover {
  border-color: var(--color-error);
  color: var(--color-error);
}

.worker-step-ledger {
  margin: 0;
  padding: var(--gap-xs) 0 0;
  border-top: 1px solid var(--line);
  list-style: none;
  display: flex;
  flex-direction: column;
  gap: var(--gap-3xs);
  max-height: 9rem;
  overflow-y: auto;
}

.worker-step-row {
  display: flex;
  align-items: baseline;
  gap: var(--gap-xs);
  font-size: var(--text-2xs);
  color: var(--text-secondary);
}

.worker-step-seq {
  font-variant-numeric: tabular-nums;
  font-weight: 600;
  color: var(--text-tertiary);
  min-width: 1.1rem;
}

.worker-step-tool {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: var(--text-2xs);
  padding: 0 0.3rem;
  border-radius: var(--radius-xs);
  background: var(--bg-secondary);
  color: var(--text-primary);
  border: 1px solid var(--line);
  flex-shrink: 0;
}

.worker-step-text {
  flex: 1;
  min-width: 0;
  overflow-wrap: anywhere;
}

.waiting-confirmation-notice {
  margin-top: var(--gap-2xs);
  padding: 0.55rem 0.75rem;
  border-radius: var(--radius-sm);
  border: 1px dashed var(--line);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: var(--text-xs);
  line-height: 1.5;
}

.composer-queue-bar {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 7px 10px;
  margin-bottom: 4px;
  border-radius: var(--radius-sm);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 35%, var(--line));
  background: color-mix(in srgb, var(--accent-primary) 8%, var(--bg-secondary));
  font-size: var(--text-xs);
}

.composer-queue-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.composer-queue-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex: 1;
}

.composer-queue-badge {
  flex-shrink: 0;
  padding: 1px 7px;
  border-radius: var(--radius-pill);
  background: var(--accent-primary);
  color: var(--text-on-accent);
  font-size: var(--text-2xs);
  font-weight: 600;
}

.composer-queue-badge.paused {
  background: color-mix(in srgb, var(--color-warning) 20%, var(--bg-primary));
  color: var(--text-primary);
  border: 1px solid color-mix(in srgb, var(--color-warning) 55%, var(--line));
}

.composer-queue-preview {
  min-width: 0;
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-primary);
}

.composer-queue-actions,
.composer-queue-item-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.composer-queue-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 9rem;
  overflow-y: auto;
}

.composer-queue-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 7px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--bg-primary);
}

.composer-queue-item-text {
  min-width: 0;
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-primary);
  font-size: var(--text-xs);
}

.composer-queue-edit-input {
  min-width: 0;
  flex: 1;
  padding: 3px 6px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--accent-primary);
  background: var(--bg-secondary);
  color: var(--text-primary);
  font-size: var(--text-xs);
}

.composer-queue-btn {
  min-height: 1.5rem;
  padding: 2px 8px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--bg-primary);
  color: var(--text-secondary);
  font-size: var(--text-2xs);
  font-weight: 600;
  cursor: pointer;
}

.composer-queue-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.composer-queue-btn.primary {
  background: var(--accent-primary);
  border-color: var(--accent-primary);
  color: var(--text-on-accent);
}

.composer-queue-btn.danger:hover {
  border-color: var(--color-error);
  color: var(--color-error);
}

.composer-queue-disclaimer {
  margin: 0;
  font-size: var(--text-2xs);
  line-height: 1.4;
  color: var(--text-tertiary);
}

.composer-upload-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 8px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  font-size: var(--text-2xs);
  color: var(--text-secondary);
}

.composer-upload-label {
  white-space: nowrap;
  flex-shrink: 0;
}

.composer-upload-track {
  flex: 1;
  min-width: 60px;
  height: 5px;
  border-radius: var(--radius-pill);
  background: var(--bg-tertiary);
  overflow: hidden;
}

.composer-upload-fill {
  height: 100%;
  border-radius: var(--radius-pill);
  background: var(--accent-primary);
  transition: width 0.15s ease;
}

.chip-upload-status {
  white-space: nowrap;
  flex-shrink: 0;
  font-size: var(--text-2xs);
  color: var(--text-secondary);
}

.chip-upload-status.staged {
  color: var(--color-success);
}

.chip-upload-status.error {
  color: var(--color-error);
}

.chip-progress-track {
  width: 36px;
  height: 4px;
  border-radius: var(--radius-pill);
  background: var(--bg-tertiary);
  overflow: hidden;
  flex-shrink: 0;
}

.chip-progress-fill {
  display: block;
  height: 100%;
  background: var(--accent-primary);
  transition: width 0.15s ease;
}

.composer-right-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
  flex-shrink: 0;
}

.composer-stop-btn {
  flex-shrink: 0;
  height: 1.85rem;
  min-height: 1.85rem;
  padding: 0.3rem 0.7rem;
  border-radius: var(--radius-md);
  border: 1px solid var(--color-error);
  background: color-mix(in srgb, var(--color-error) 10%, var(--bg-secondary));
  color: var(--color-error);
  font-size: var(--text-xs);
  font-weight: 600;
  cursor: pointer;
}

.composer-stop-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.ux1-resume-pill {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--gap-xs);
  margin: 0.45rem 0.75rem 0;
  padding: 0.4rem 0.75rem;
  border-radius: var(--radius-pill);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.ux1-resume-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.ux1-resume-actions,
.ux1-todo-receipt-actions {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  flex-shrink: 0;
}

.ux1-resume-btn,
.ux1-receipt-btn {
  padding: 0.2rem 0.6rem;
  border-radius: var(--radius-pill);
  border: 1px solid var(--line);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-2xs);
  cursor: pointer;
}

.ux1-dismiss-btn {
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--text-sm);
  line-height: 1;
  padding: 0.1rem 0.3rem;
  cursor: pointer;
}

.ux1-today-summary-pill {
  margin-top: 0.5rem;
  padding: 0.3rem 0.85rem;
  border-radius: var(--radius-pill);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: var(--text-xs);
  cursor: pointer;
}

.ux1-starter-chips {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 0.5rem;
  margin-top: 0.75rem;
}

.ux1-starter-chip {
  padding: 0.4rem 0.85rem;
  border-radius: var(--radius-pill);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  color: var(--text-primary);
  font-size: var(--text-xs);
  cursor: pointer;
}

.ux1-starter-chip:hover,
.ux1-today-summary-pill:hover,
.ux1-resume-btn:hover,
.ux1-receipt-btn:hover {
  border-color: var(--accent-primary);
}

.ux1-todo-receipt {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--gap-xs);
  padding: 0.4rem 0.7rem;
  margin-bottom: 0.35rem;
  border-radius: var(--radius-sm);
  border: 1px solid var(--color-success);
  background: var(--bg-secondary);
  font-size: var(--text-xs);
  color: var(--text-primary);
}

.ux1-todo-receipt-main {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  flex-wrap: wrap;
  min-width: 0;
}

.ux1-receipt-tag {
  padding: 0.1rem 0.45rem;
  border-radius: var(--radius-pill);
  background: var(--bg-tertiary);
  color: var(--text-secondary);
  font-size: var(--text-2xs);
}

.ux1-quick-todo-btn {
  height: 1.85rem;
  min-height: 1.85rem;
  padding: 0.3rem 0.7rem;
  border-radius: var(--radius-md);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  color: var(--text-primary);
  font-size: var(--text-xs);
  cursor: pointer;
}

.ux1-quick-todo-btn:hover:not(:disabled) {
  border-color: var(--accent-primary);
}

.ux1-quick-todo-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
</style>
