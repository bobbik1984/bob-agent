<script setup>
import { computed, inject, onUnmounted, ref } from 'vue';
import ConversationDirectory from './ConversationDirectory.vue';
import JarvisOrb from './JarvisOrb.vue';

const props = defineProps({
  docked: {
    type: Boolean,
    default: false,
  },
});

const {
  t,
  navigationOpen,
  jarvisHome,
  dispatchPending,
  saving,
  activeExecution,
  remoteConversation,
  sessionId,
  assistantConversationId,
  openAssistant,
  switchPrimaryDrawer,
  openProjectDetail,
  sidebarGroupMode,
  switchSidebarMode,
  organizeSessionsViaAgent,
  sidebarSearch,
  startCreateConversation,
  startCreateProject,
  directoryCreationRevision,
  modelHub,
  catalog,
  directorySyncRevision,
  selectConversation,
  deleteLocalConversation,
  renameLocalConversation,
  renameProject,
  archiveProject,
  deleteProject,
  mergeProjects,
  selectRemoteConversation,
} = inject('bobAppShell');

const hasConnectedNodes = computed(() => {
  const nodes = modelHub?.value?.state?.remote_nodes || modelHub?.state?.remote_nodes || [];
  return Array.isArray(nodes) && nodes.some(n => n && n.enabled !== false);
});

const effectiveSidebarMode = computed(() => {
  const current = sidebarGroupMode?.value ?? sidebarGroupMode ?? 'project';
  return !hasConnectedNodes.value && current === 'device' ? 'project' : current;
});

const sidebarOrbMood = computed(() => {
  const mood = jarvisHome?.orbMood?.value || 'idle';
  if (mood !== 'idle') return mood;
  const hasRemoteRunning = (jarvisHome?.activeOrchestrationRuns?.value?.length || 0) > 0;
  const hasLocalRunning = (jarvisHome?.activeWorkerTasks?.value?.length || 0) > 0;
  return (dispatchPending?.value || saving?.value || activeExecution?.value || hasRemoteRunning || hasLocalRunning) ? 'thinking' : 'idle';
});
const sidebarPendingCount = computed(
  () => (jarvisHome?.pendingApprovalCount?.value || 0) + (jarvisHome?.reviewOrchestrationCards?.value?.length || 0),
);

function handleSmartOrganize() {
  if (!props.docked && navigationOpen) {
    navigationOpen.value = false;
  }
  void organizeSessionsViaAgent?.();
}

const SIDEBAR_WIDTH_KEY = 'bob.desktopSidebarWidth';
const MIN_SIDEBAR_W = 240;
const MAX_SIDEBAR_W = 420;
function loadSidebarWidth() {
  try {
    const raw = Number(localStorage?.getItem?.(SIDEBAR_WIDTH_KEY));
    if (Number.isFinite(raw) && raw >= MIN_SIDEBAR_W && raw <= MAX_SIDEBAR_W) return Math.round(raw);
  } catch {}
  return 286;
}
const sidebarWidth = ref(loadSidebarWidth());
const sidebarResizing = ref(false);
const mobileToolsOpen = ref(false);
let resizeMoveHandler = null;
let resizeUpHandler = null;

function stopSidebarResize() {
  sidebarResizing.value = false;
  if (resizeMoveHandler) {
    window.removeEventListener('pointermove', resizeMoveHandler);
    resizeMoveHandler = null;
  }
  if (resizeUpHandler) {
    window.removeEventListener('pointerup', resizeUpHandler);
    window.removeEventListener('pointercancel', resizeUpHandler);
    resizeUpHandler = null;
  }
}

function startSidebarResize(event) {
  if (!props.docked || typeof window === 'undefined') return;
  event.preventDefault();
  stopSidebarResize();
  const startX = event.clientX;
  const startW = sidebarWidth.value;
  sidebarResizing.value = true;
  resizeMoveHandler = ev => {
    const next = Math.max(MIN_SIDEBAR_W, Math.min(MAX_SIDEBAR_W, Math.round(startW + (ev.clientX - startX))));
    sidebarWidth.value = next;
  };
  resizeUpHandler = () => {
    try { localStorage?.setItem?.(SIDEBAR_WIDTH_KEY, String(sidebarWidth.value)); } catch {}
    stopSidebarResize();
  };
  window.addEventListener('pointermove', resizeMoveHandler);
  window.addEventListener('pointerup', resizeUpHandler);
  window.addEventListener('pointercancel', resizeUpHandler);
}

onUnmounted(() => {
  stopSidebarResize();
});

const dockedSidebarStyle = computed(() => (
  props.docked ? { '--desktop-sidebar-width': `${sidebarWidth.value}px` } : undefined
));

const activeSessionId = computed(() => remoteConversation?.value?.session?.id || sessionId?.value || '');
const activeConnectionId = computed(() => remoteConversation?.value?.node?.id || '');
</script>

<template>
  <div v-show="docked || navigationOpen" :class="docked ? 'desktop-docked-sidebar' : 'navigation-overlay'" :style="dockedSidebarStyle" @keydown.esc="!docked && (navigationOpen = false)">
    <button
      v-if="!docked"
      type="button"
      class="navigation-backdrop"
      :aria-label="t('closeNavigation')"
      @click="navigationOpen = false"
    ></button>
    <nav class="navigation-drawer" :class="{ 'desktop-docked-drawer': docked, 'mobile-card-drawer': !docked }" :aria-label="t('conversations')">
      <div v-if="!docked" class="mobile-drawer-topbar">
        <div class="mobile-drawer-title-group">
          <h2>{{ t('conversations') }}</h2>
        </div>
        <div class="mobile-drawer-topbar-right">
          <div class="mobile-segmented-pill" role="group">
            <button
              type="button"
              class="mobile-seg-btn"
              :class="{ active: effectiveSidebarMode === 'project' }"
              @click="switchSidebarMode('project')"
            >{{ t('modeProjectShort') }}</button>
            <button
              type="button"
              class="mobile-seg-btn"
              :class="{ active: effectiveSidebarMode === 'recent' }"
              @click="switchSidebarMode('recent')"
            >{{ t('modeRecentShort') }}</button>
          </div>
          <button
            type="button"
            class="mobile-drawer-icon-btn"
            :class="{ active: mobileToolsOpen || Boolean(sidebarSearch) }"
            :aria-expanded="mobileToolsOpen"
            :aria-label="t('sidebarSearch')"
            :title="t('sidebarSearch')"
            @click="mobileToolsOpen = !mobileToolsOpen"
          >
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
              <circle cx="11" cy="11" r="7" />
              <path d="m20 20-3.5-3.5" />
            </svg>
          </button>
          <button
            type="button"
            class="mobile-drawer-icon-btn"
            :aria-label="t('closeNavigation')"
            @click="navigationOpen = false"
          >
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        </div>
      </div>

      <button
        type="button"
        class="sidebar-primary-agent-row"
        :class="{ active: !remoteConversation && sessionId === assistantConversationId }"
        @click="openAssistant"
      >
        <span class="agent-row-icon">
          <JarvisOrb
            size="compact"
            :mood="sidebarOrbMood"
            :badge-count="sidebarPendingCount"
            :interactive="false"
            class="agent-row-orb"
          />
        </span>
        <span class="agent-row-text">
          <strong>{{ t('defaultAssistant') }}</strong>
          <small>{{ t('defaultAssistantDesc') }}</small>
        </span>
        <span v-if="!docked" class="mobile-pinned-badge">{{ t('sidebarPinnedBadge') }}</span>
      </button>

          <div v-if="docked || mobileToolsOpen" class="sidebar-mode-switch" role="group">
      <button
        type="button"
        class="sidebar-mode-btn"
        :class="{ active: effectiveSidebarMode === 'project' }"
        :title="t('groupByProject')"
        :aria-label="t('groupByProject')"
        @click="switchSidebarMode('project')"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
        </svg>
        <span>{{ t('modeProjectShort') }}</span>
      </button>
      <button
        type="button"
        class="sidebar-mode-btn"
        :class="{ active: effectiveSidebarMode === 'recent' }"
        :title="t('groupByRecent')"
        :aria-label="t('groupByRecent')"
        @click="switchSidebarMode('recent')"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="12" cy="12" r="9" />
          <polyline points="12 7 12 12 15 14" />
        </svg>
        <span>{{ t('modeRecentShort') }}</span>
      </button>
      <button
        type="button"
        class="sidebar-mode-btn"
        :class="{ active: effectiveSidebarMode === 'smart' }"
        :title="t('groupBySmart')"
        :aria-label="t('groupBySmart')"
        @click="switchSidebarMode('smart')"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <path d="m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3z" />
        </svg>
        <span>{{ t('modeSmartShort') }}</span>
      </button>
      <button
        v-if="hasConnectedNodes"
        type="button"
        class="sidebar-mode-btn"
        :class="{ active: effectiveSidebarMode === 'device' }"
        :title="t('groupByDevice')"
        :aria-label="t('groupByDevice')"
        @click="switchSidebarMode('device')"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <rect x="2" y="3" width="20" height="14" rx="2" ry="2" />
          <line x1="8" y1="21" x2="16" y2="21" />
          <line x1="12" y1="17" x2="12" y2="21" />
        </svg>
        <span>{{ t('modeDeviceShort') }}</span>
      </button>
    </div>

    <button
      v-if="effectiveSidebarMode === 'smart'"
      type="button"
      class="sidebar-smart-organize-btn"
      :title="t('smartGroupActionBtn')"
      @click="handleSmartOrganize"
    >
      <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 2l1.8 5.2L19 9l-5.2 1.8L12 16l-1.8-5.2L5 9l5.2-1.8L12 2z" />
      </svg>
      <span>{{ t('smartGroupActionBtn') }}</span>
    </button>

    <div v-if="docked || mobileToolsOpen || sidebarSearch" class="sidebar-search-row">
      <input
        v-model="sidebarSearch"
        type="search"
        class="sidebar-search-input"
        :placeholder="t('sidebarSearch')"
        :aria-label="t('sidebarSearch')"
      />
      <button
        type="button"
        class="sidebar-icon-action-btn"
        :title="t('newConversation')"
        :aria-label="t('newConversation')"
        @click="startCreateConversation(null)"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
          <line x1="12" y1="7" x2="12" y2="13" />
          <line x1="9" y1="10" x2="15" y2="10" />
        </svg>
      </button>
      <button
        type="button"
        class="sidebar-icon-action-btn"
        :title="t('newProject')"
        :aria-label="t('newProject')"
        @click="startCreateProject"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
          <line x1="12" y1="11" x2="12" y2="17" />
          <line x1="9" y1="14" x2="15" y2="14" />
        </svg>
      </button>
    </div>

      <ConversationDirectory :compact-mobile="!docked" :tools-open="mobileToolsOpen" @open-project-detail="openProjectDetail" :nodes="modelHub.state.remote_nodes || []" :active-runs="jarvisHome?.activeOrchestrationRuns?.value || []" :orchestration-runs="jarvisHome?.orchestrationRuns?.value || []" :active-tasks="jarvisHome?.activeWorkerTasks?.value || []" :worker-tasks="jarvisHome?.workerTasks?.value || []" :pending-approvals="jarvisHome?.pendingApprovals?.value || []" :main-streaming="Boolean(jarvisHome?.jarvisStreaming?.value)" :active-session-id="activeSessionId" :active-connection-id="activeConnectionId" :catalog="catalog" :sync-revision="directorySyncRevision" :creation-revision="directoryCreationRevision" @create-in-project="startCreateConversation" :search="sidebarSearch" :mode="effectiveSidebarMode" @select-local="selectConversation" :delete-local="deleteLocalConversation" :rename-local="renameLocalConversation" :rename-project="renameProject" :archive-project="archiveProject" :delete-project="deleteProject" :merge-projects="mergeProjects" @select-remote="selectRemoteConversation" />
      <button
        v-if="!docked"
        type="button"
        class="mobile-drawer-floating-fab"
        :title="t('createUnifiedEntryTitle')"
        :aria-label="t('createUnifiedEntryTitle')"
        @click="navigationOpen = false; startCreateConversation(null)"
      >
        <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M12 5v14M5 12h14" />
        </svg>
      </button>
      <div v-if="!docked" class="sidebar-drawer-foot">
        <button type="button" class="sidebar-drawer-settings-btn" @click="navigationOpen = false; switchPrimaryDrawer('settings')">
          <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M4 17h16"/><circle cx="9" cy="7" r="2.5"/><circle cx="15" cy="17" r="2.5"/></svg>
          <span>{{ t('navSettings') }}</span>
        </button>
      </div>
    </nav>
    <div
      v-if="docked"
      class="sidebar-resize-handle"
      :class="{ dragging: sidebarResizing }"
      role="separator"
      aria-orientation="vertical"
      :aria-label="t('sidebarResizeAria')"
      :title="t('sidebarResizeAria')"
      @pointerdown="startSidebarResize"
    />
  </div>
</template>

<style scoped>
.sidebar-smart-organize-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 0.35rem;
  width: 100%;
  margin: 0.35rem 0 0;
  padding: 0.38rem 0.65rem;
  border-radius: var(--radius-btn, 8px);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 42%, var(--border-color));
  background: var(--accent-soft);
  color: var(--accent-primary);
  font-size: var(--text-xs, 0.78rem);
  font-weight: 600;
  cursor: pointer;
  transition: background-color 0.15s ease, border-color 0.15s ease;
}

.sidebar-smart-organize-btn:hover {
  border-color: var(--accent-primary);
  background: color-mix(in srgb, var(--accent-soft) 75%, var(--accent-primary) 15%);
}
</style>
