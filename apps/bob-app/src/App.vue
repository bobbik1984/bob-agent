<script setup>
import { computed, onMounted, onUnmounted, provide, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { shouldShowDesktopWorkspacePanels } from './assistant-home-entry.mjs';
import ScheduleView from './views/ScheduleView.vue';
import WorkView from './views/WorkView.vue';
import KnowledgeView from './views/KnowledgeView.vue';
import SettingsView from './views/SettingsView.vue';
import NavigationDrawer from './components/NavigationDrawer.vue';
import PrimaryChatPane from './components/PrimaryChatPane.vue';
import QuickNoteOverlay from './components/QuickNoteOverlay.vue';
import SidebarCreateForm from './components/SidebarCreateForm.vue';
import MobileSecurityGate from './components/MobileSecurityGate.vue';
import DesktopWindowControls from './components/DesktopWindowControls.vue';
import DesktopWelcomeOverlay from './components/DesktopWelcomeOverlay.vue';
import PrimaryNavIcon from './components/PrimaryNavIcon.vue';
import TopbarOrbMenu from './components/TopbarOrbMenu.vue';
import TopbarNodeMenu from './components/TopbarNodeMenu.vue';
import TopbarQuotaList from './components/TopbarQuotaList.vue';
import { PRIMARY_DESTINATIONS, isTopbarSessionConfigVisible } from './navigation-ia.mjs';
import { bindViewport } from './viewport.mjs';
import { isBobNodeRuntime } from './http-bridge.mjs';
import { getProviderLogo } from './layout-mode.mjs';
import brandLogo from './assets/bob-logo.svg';
import { canCancelExecution } from './execution-controller.mjs';
import { useChatSession } from './composables/useChatSession.mjs';
import { useOnlineWorkNode } from './composables/useOnlineWorkNode.mjs';
import { useModelHub } from './composables/useModelHub.mjs';
import { usePersonalOps } from './composables/usePersonalOps.mjs';
import { useQuickNote } from './composables/useQuickNote.mjs';
import { useInbox } from './composables/useInbox.mjs';
import { useJarvisHome } from './composables/useJarvisHome.mjs';
import { useMobileSecurityLock } from './composables/useMobileSecurityLock.mjs';

const { t, locale } = useI18n();

const shell = {
  t,
  locale,
  brandLogo,
  getProviderLogo,
  canCancelExecution,
};

const {
  available,
  kernelBridge,
  sessionId,
  assistantConversationId,
  messages,
  catalog,
  remoteConversation,
  layoutState,
  updateLayoutState,
  readiness,
  homeFault,
  devicePaired,
  deviceOnline,
  connectionTarget,
  connectionLabel,
  activeDrawer,
  settingsOpen,
  immersive,
  immersiveActive,
  settingsView,
  settingsTab,
  navigationOpen,
  deviceCapabilities,
  currentConversation,
  totalUnreadCount,
  projectList,
  openAssistant, switchPrimaryDrawer,
  selectRemoteConversation,
  deviceSyncPhase,
  forceRefreshActiveConversation,
  startup,
  resetSyncBackoffAndReload,
  startPolling,
  disposeChatSession,
  organizeSessionsViaAgent,
  workspacePanelsOpen,
  toggleWorkspacePanels,
  projectDetailModalId,
  projectDetailOpen,
  closeProjectDetail,
  moveLocalConversation,
} = useChatSession(shell);

const isMainAssistantView = computed(() => activeDrawer.value === 'chat' && !settingsOpen.value && !remoteConversation.value && (!sessionId.value || sessionId.value === assistantConversationId.value));
const showDesktopWorkspacePanels = computed(() => shouldShowDesktopWorkspacePanels({ isCompact: layoutState.value.isCompact, activeDrawer: activeDrawer.value, settingsOpen: settingsOpen.value, isMainAssistant: isMainAssistantView.value, hasRemoteConversation: Boolean(remoteConversation.value), userExpanded: workspacePanelsOpen.value }));
const showRemoteSessionConfigBtn = computed(() => isTopbarSessionConfigVisible({ activeDrawer: activeDrawer.value, settingsOpen: settingsOpen.value, hasRemoteConversation: Boolean(remoteConversation.value) }));
const inboxBadgeCount = computed(() => inbox?.unsortedCount?.value ?? inbox?.unsortedCount ?? 0);
const topbarTitle = computed(() => {
  if (settingsOpen.value || activeDrawer.value === 'settings') {
    return t(settingsView.value === 'provider' ? 'directModelProvider' : settingsTab.value === 'connection' ? 'deviceAndConnection' : 'settings');
  }
  const dest = PRIMARY_DESTINATIONS.find(d => d.id === activeDrawer.value);
  if (dest && dest.id !== 'chat') return t(dest.titleKey);
  return currentConversation.value;
});
shell.organizeSessionsViaAgent = organizeSessionsViaAgent;
shell.catalog = catalog;
shell.projectList = projectList;
shell.assistantConversationId = assistantConversationId;
shell.messages = messages;
shell.layoutState = layoutState;

const remoteSessionConfigOpen = ref(false), remoteSessionTitleOverride = ref(''), remoteSessionSubtitle = ref('');
provide('remoteSessionConfigOpen', remoteSessionConfigOpen);
provide('remoteSessionTitleOverride', remoteSessionTitleOverride);
provide('remoteSessionSubtitle', remoteSessionSubtitle);
watch(() => remoteConversation.value?.session?.id, () => { remoteSessionConfigOpen.value = false; remoteSessionTitleOverride.value = ''; remoteSessionSubtitle.value = ''; });

const {
  onlineState,
  handleOnlineUpdateOrigin,
  handleOnlineSaveNode,
  handleOnlineBeginPairing,
  handleOnlineExchangePairing,
  handleOnlineRefresh,
  handleOnlineSelectProject,
  handleOnlineLoadMoreMessages,
  handleOnlineSubmitOperation,
  handleOnlineRevoke,
  handleOnlineDisconnect,
  handleWorkCreateProject,
  handleWorkCreateConversation,
  handleWorkOpenConversation,
  handleWorkOpenSettingsTab,
} = useOnlineWorkNode(shell);

const {
  modelHub, activeMainRole, quickSwitcherOpen, quickSwitcherSearchQuery, quickPopoverRef, quickPillRef,
  subscriptionQuotas, quotaCheckpoint, loadModelHub, prepaidUsageList, showPrepaidCost, togglePrepaidCost,
} = useModelHub(shell);

const {
  personalOps,
  personalBusy,
  personalFault,
  recognizingTicket,
  saveCalendarItem,
  handleCreateSchedule,
  handleCreateProjectTodo,
  handleStartTodoSession,
  handleOpenProjectTodo,
  handlePromoteTodoToProject,
  handleUpdateScheduleStatus,
  handleSaveNote,
  handleDeleteSchedule,
  handleDeleteNote,
  handleSaveTicket,
  handleDeleteTicket,
  handleRecognizeTicketFile,
  handleCreateCapture,
  handleUpdateMemory,
  handleCreateDecision,
  handleUpdateDecision,
  promoteConversationToWork,
} = usePersonalOps(shell);

const {
  quickNoteOpen,
  openQuickNoteOverlay,
} = useQuickNote(shell);

const inbox = useInbox(shell);
shell.inbox = inbox;

const jarvisHome = useJarvisHome(shell);
shell.jarvisHome = jarvisHome;

const liveAgentPendingCount = computed(
  () => (jarvisHome?.pendingApprovalCount?.value || 0) + (jarvisHome?.reviewOrchestrationCards?.value?.length || 0),
);
const liveAgentOrbMood = computed(() => {
  const mood = jarvisHome?.orbMood?.value || 'idle';
  if (mood !== 'idle') return mood;
  const hasActiveRun = (jarvisHome?.activeOrchestrationRuns?.value?.length || 0) > 0;
  const hasActiveTask = (jarvisHome?.activeWorkerTasks?.value?.length || 0) > 0;
  return (shell.dispatchPending?.value || shell.saving?.value || shell.activeExecution?.value || hasActiveRun || hasActiveTask) ? 'thinking' : 'idle';
});
const orbContextKey = computed(() => `${activeDrawer.value}:${settingsOpen.value}:${remoteConversation.value?.session?.id || ''}`);
function handleOpenOrbRun(run) {
  const nodes = modelHub?.value?.state?.remote_nodes || [];
  const node = nodes.find(n => n && n.id === run?.connection_id);
  if (node && run?.session_id && typeof selectRemoteConversation === 'function') {
    void selectRemoteConversation({ node, session: { id: run.session_id, harness: run.harness, title: run.title || run.session_id } });
    return;
  }
  openAssistant();
}

const securityLock = useMobileSecurityLock(kernelBridge);
shell.securityLock = securityLock;

provide('bobAppShell', shell);

let releaseViewport = () => {};

function handleGlobalPointerDown(event) {
  const target = event.target;
  if (quickSwitcherOpen.value && !quickPopoverRef.value?.contains(target) && !quickPillRef.value?.contains(target)) {
    quickSwitcherOpen.value = false;
    quickSwitcherSearchQuery.value = '';
  }
}

function handleGlobalKeydown(event) {
  if ((event.ctrlKey || event.metaKey) && event.shiftKey && event.key.toLowerCase() === 'n') {
    event.preventDefault();
    if (quickNoteOpen.value) quickNoteOpen.value = false;
    else void openQuickNoteOverlay();
    return;
  }
  if (event.key === 'Escape' && projectDetailOpen.value) {
    event.preventDefault();
    closeProjectDetail();
    return;
  }
  if (event.key === 'Escape' && quickNoteOpen.value) {
    event.preventDefault();
    quickNoteOpen.value = false;
    return;
  }
  if (event.key === 'Escape' && quickSwitcherOpen.value) {
    event.preventDefault();
    quickSwitcherOpen.value = false;
    quickSwitcherSearchQuery.value = '';
  }
}

function handleVisibilityChange() {
  if (typeof document !== 'undefined' && !document.hidden) resetSyncBackoffAndReload();
}

function dismissConversationMenu(event) {
  const menu = document.querySelector('.conversation-menu[open]');
  if (menu && !menu.contains(event.target)) menu.open = false;
}

function handleConversationMenuToggle(event) {
  if (!event?.currentTarget?.open) return;
  void loadModelHub({ skipAutoDiscover: true });
  void jarvisHome?.refreshJarvisState(sessionId.value);
  if (!isBobNodeRuntime() && available && devicePaired.value && typeof kernelBridge.syncHome === 'function') {
    void kernelBridge
      .syncHome()
      .then(() => loadModelHub({ skipAutoDiscover: true }))
      .catch(() => {});
  }
}

onMounted(async () => {
  releaseViewport = bindViewport(window, document.documentElement);
  updateLayoutState();
  window.addEventListener('resize', updateLayoutState, { passive: true });
  document.addEventListener('pointerdown', handleGlobalPointerDown, true);
  document.addEventListener('pointerdown', dismissConversationMenu);
  document.addEventListener('keydown', handleGlobalKeydown);
  document.addEventListener('visibilitychange', handleVisibilityChange);
  await securityLock.refresh();
  const bootAfterUnlock = async () => {
    await startup();
    void jarvisHome.refreshJarvisState(sessionId.value);
    if (available) {
      deviceCapabilities.value = await kernelBridge.pairingCapabilities().catch(() => null);
    }
    startPolling();
  };
  if (securityLock.isBlocked.value) {
    const stopWatch = watch(securityLock.isBlocked, blocked => {
      if (!blocked) {
        stopWatch();
        void bootAfterUnlock();
      }
    });
    return;
  }
  await bootAfterUnlock();
});

onUnmounted(() => {
  disposeChatSession();
  if (typeof window !== 'undefined') window.removeEventListener('resize', updateLayoutState);
  if (typeof document !== 'undefined') {
    document.removeEventListener('pointerdown', handleGlobalPointerDown, true);
    document.removeEventListener('pointerdown', dismissConversationMenu);
    document.removeEventListener('keydown', handleGlobalKeydown);
    document.removeEventListener('visibilitychange', handleVisibilityChange);
  }
  releaseViewport();
});
</script>

<template>
  <div
    class="app-shell"
    :class="[
      `layout-${layoutState.layoutMode}`,
      `terminal-${layoutState.terminalKind}`,
      `aspect-${layoutState.aspect}`,
      { 'is-mobile': layoutState.isCompact, 'is-immersive': immersiveActive },
    ]"
  >
    <header v-if="!securityLock.isBlocked.value" class="topbar" :class="{ 'topbar-centered-orb': isMainAssistantView }">
      <button v-if="layoutState.isCompact && activeDrawer === 'chat' && !settingsOpen" type="button" class="icon-button topbar-nav-toggle" :aria-label="t('openNavigation')" :aria-expanded="navigationOpen" @click="navigationOpen = !navigationOpen">
        <svg class="topbar-svg" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9h15M4 15h9" /></svg>
        <span v-if="totalUnreadCount > 0" class="unread-dot" aria-hidden="true"></span>
      </button>
      <span v-if="showRemoteSessionConfigBtn" class="page-name page-name-stacked">
        <span class="page-name-main">{{ remoteSessionTitleOverride || remoteConversation.session.title }}</span>
        <small v-if="remoteSessionSubtitle" class="page-name-sub">{{ remoteSessionSubtitle }}</small>
      </span>
      <TopbarOrbMenu v-else-if="isMainAssistantView" :mood="liveAgentOrbMood" :pending-count="liveAgentPendingCount" :active-tasks="jarvisHome?.activeWorkerTasks?.value || []" :active-runs="jarvisHome?.activeOrchestrationRuns?.value || []" :nodes="modelHub.state.remote_nodes || []" :context-key="orbContextKey" @open="jarvisHome?.refreshJarvisState?.(sessionId)" @view-today="switchPrimaryDrawer('schedule')" @open-run="handleOpenOrbRun" />
      <span v-else class="page-name">
        <span class="page-name-label">{{ topbarTitle }}</span>
      </span>
      <TopbarNodeMenu :device-paired="devicePaired" :device-online="deviceOnline" :device-sync-phase="deviceSyncPhase" :home-fault="homeFault" :remote-conversation="remoteConversation" :connection-target="connectionTarget" :connection-label="connectionLabel" :nodes="modelHub.state.remote_nodes || []" :active-runs="jarvisHome?.activeOrchestrationRuns?.value || []" :context-key="orbContextKey" @refresh="forceRefreshActiveConversation" @manage-nodes="handleWorkOpenSettingsTab('connection')" />
      <button v-if="showRemoteSessionConfigBtn" type="button" class="icon-button topbar-session-config" :aria-expanded="remoteSessionConfigOpen" :aria-label="t('sessionConfigTitle')" :title="t('sessionConfigTitle')" @click="remoteSessionConfigOpen = !remoteSessionConfigOpen">
        <svg class="topbar-svg" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6" /></svg>
      </button>
      <details class="conversation-menu" @toggle="handleConversationMenuToggle" @keydown.esc="$event.currentTarget.open=false; $event.currentTarget.querySelector('summary').focus()" @focusout="$event.relatedTarget && !$event.currentTarget.contains($event.relatedTarget) && ($event.currentTarget.open=false)">
        <summary :aria-label="t('conversationMenu')"><svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"><circle cx="5" cy="12" r="1.5" fill="currentColor"/><circle cx="12" cy="12" r="1.5" fill="currentColor"/><circle cx="19" cy="12" r="1.5" fill="currentColor"/></svg></summary>
        <div class="conversation-menu-panel">
          <button type="button" class="conversation-menu-action" @click="immersive = !immersive; $event.currentTarget.closest('details.conversation-menu').open = false"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 3H3v5m13-5h5v5M3 16v5h5m13-5v5h-5"/></svg>{{ t(immersive ? 'exitImmersive' : 'enterImmersive') }}</button>
          <button type="button" class="conversation-menu-action" @click="settingsOpen = true; $event.currentTarget.closest('details.conversation-menu').open = false"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M4 17h16"/><circle cx="9" cy="7" r="3"/><circle cx="15" cy="17" r="3"/></svg>{{ t('settings') }}</button>
          <button v-if="activeDrawer === 'chat' && !remoteConversation && !isMainAssistantView && (messages?.length > 0)" type="button" class="conversation-menu-action" @click="promoteConversationToWork(); $event.currentTarget.closest('details.conversation-menu').open = false"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" /></svg>{{ t('promoteToWorkBtn') }}</button>
          <button v-if="activeDrawer === 'chat' && !remoteConversation && (!sessionId || sessionId === assistantConversationId)" type="button" class="conversation-menu-action" @click="jarvisHome.widgetSheetOpen.value = !jarvisHome.widgetSheetOpen.value; jarvisHome.editingWidgets.value = jarvisHome.widgetSheetOpen.value; $event.currentTarget.closest('details.conversation-menu').open = false"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/></svg>{{ t(jarvisHome.widgetSheetOpen.value ? 'jarvisCloseWidgetsSheet' : 'jarvisCustomizeWidgets') }}</button>
          <div class="conversation-menu-divider" role="separator"></div>
          <TopbarQuotaList :items="subscriptionQuotas" :checkpoint="quotaCheckpoint" />

        </div>
      </details>
      <DesktopWindowControls />
    </header>

    <div v-if="!securityLock.isBlocked.value" class="app-body-container">
      <!-- Desktop Left Rail (3 Primary Destinations + QuickNote + Settings) -->
      <nav v-if="!layoutState.isCompact" class="desktop-rail" role="navigation" aria-label="Desktop Rail">
        <template v-for="dest in PRIMARY_DESTINATIONS" :key="dest.id">
          <button
            type="button"
            class="rail-item"
            :data-dest="dest.id"
            :aria-expanded="dest.id === 'chat' ? showDesktopWorkspacePanels : undefined"
            :class="{ on: activeDrawer === dest.id && !settingsOpen }"
            :title="t(dest.navLabelKey)"
            @click="switchPrimaryDrawer(dest.id)"
          >
            <PrimaryNavIcon :id="dest.id" class="rail-icon" />
            <span v-if="dest.id === 'chat' && totalUnreadCount > 0" class="dot-badge">{{ totalUnreadCount }}</span>
            <span v-if="dest.id === 'knowledge' && inboxBadgeCount > 0" class="dot-badge">{{ inboxBadgeCount }}</span>
            <span>{{ t(dest.navLabelKey) }}</span>
          </button>
        </template>
        <span class="rail-spacer"></span>
        <span class="rail-divider" role="separator"></span>
        <button
          type="button"
          class="rail-item rail-capture-btn"
          :title="`${t('railQuickNote')} (Ctrl+Shift+N)`"
          :aria-label="t('railQuickNote')"
          @click="openQuickNoteOverlay"
        >
          <svg class="rail-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M12 20h9" />
            <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z" />
          </svg>
          <span>{{ t('railQuickNote') }}</span>
        </button>
        <button
          type="button"
          class="rail-item"
          data-dest="settings"
          :class="{ on: settingsOpen || activeDrawer === 'settings' }"
          :title="t('navSettings')"
          :aria-label="t('navSettingsAria')"
          @click="switchPrimaryDrawer('settings')"
        >
          <svg class="rail-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M4 7h16M4 17h16" />
            <circle cx="9" cy="7" r="2.5" />
            <circle cx="15" cy="17" r="2.5" />
          </svg>
          <span>{{ t('navSettings') }}</span>
        </button>
      </nav>
      <NavigationDrawer v-if="!layoutState.isCompact && showDesktopWorkspacePanels && !securityLock.isBlocked.value" :docked="true" />

      <!-- Main Content Views -->
      <div class="app-content-area">
        <div v-if="personalFault" class="notice" role="alert">
          <span>{{ personalFault }}</span>
          <button type="button" @click="personalFault = null">×</button>
        </div>

        <SettingsView />

        <ScheduleView
          v-if="activeDrawer === 'schedule'"
          :schedules="personalOps.schedules"
          :notes="personalOps.notes"
          :recognizing-ticket="recognizingTicket"
          :save-item="saveCalendarItem"
          :projects="projectList"
          :online-projects="onlineState.projects || []"
          :busy="personalBusy"
          @create-schedule="handleCreateSchedule"
          @update-status="handleUpdateScheduleStatus"
          @delete-schedule="handleDeleteSchedule"
          @open-project-todo="handleOpenProjectTodo"
          @promote-todo-project="handlePromoteTodoToProject"
          @save-ticket="handleSaveTicket"
          @delete-ticket="handleDeleteTicket"
          @recognize-ticket-file="handleRecognizeTicketFile"
        />

        <KnowledgeView
          v-if="activeDrawer === 'knowledge' || activeDrawer === 'inbox'"
          :notes="personalOps.notes"
          :captures="personalOps.captures"
          :memories="personalOps.memories"
          :decisions="personalOps.decisions"
          :busy="personalBusy"
          :recognizing-ticket="recognizingTicket"
          @save-note="handleSaveNote"
          @delete-note="handleDeleteNote"
          @save-ticket="handleSaveTicket"
          @delete-ticket="handleDeleteTicket"
          @recognize-ticket-file="handleRecognizeTicketFile"
          @create-capture="handleCreateCapture"
          @update-memory="handleUpdateMemory"
          @create-decision="handleCreateDecision"
          @update-decision="handleUpdateDecision"
        />

        <PrimaryChatPane />
      </div>
    </div>

    <!-- Mobile Sliding Modal Drawer -->
    <NavigationDrawer v-if="layoutState.isCompact && !securityLock.isBlocked.value" :docked="false" />

    <QuickNoteOverlay v-if="!securityLock.isBlocked.value" />
    <DesktopWelcomeOverlay v-if="!securityLock.isBlocked.value" />
    <div v-if="projectDetailOpen && !securityLock.isBlocked.value" class="project-detail-overlay" role="dialog" :aria-label="t('manageProjects')" @click.self="closeProjectDetail">
      <div class="project-detail-modal">
        <header class="project-detail-header">
          <h2>{{ t('manageProjects') }}</h2>
          <button type="button" class="icon-button" :aria-label="t('closeProjectDetail')" @click="closeProjectDetail">×</button>
        </header>
        <div class="project-detail-body">
          <WorkView :project-filter-id="projectDetailModalId || ''" :readiness="readiness" :catalog="catalog" :schedules="personalOps.schedules" :active-session-id="sessionId" :active-main-role="activeMainRole" :online-state="onlineState" :remote-nodes="modelHub.state.remote_nodes || []" :paired-online="deviceOnline" :move-conversation="moveLocalConversation" @open-conversation="id => { closeProjectDetail(); handleWorkOpenConversation(id); }" @move-conversation="({ conversationId, projectId }) => moveLocalConversation(conversationId, projectId)" @create-project="handleWorkCreateProject" @create-conversation="pid => { closeProjectDetail(); handleWorkCreateConversation(pid); }" @open-settings-tab="tab => { closeProjectDetail(); handleWorkOpenSettingsTab(tab); }" @create-project-todo="handleCreateProjectTodo" @toggle-todo-status="handleUpdateScheduleStatus" @start-todo-session="payload => { closeProjectDetail(); handleStartTodoSession(payload); }" @online-update-origin="handleOnlineUpdateOrigin" @online-save-node="handleOnlineSaveNode" @online-begin-pairing="handleOnlineBeginPairing" @online-exchange-pairing="handleOnlineExchangePairing" @online-refresh="handleOnlineRefresh" @online-select-project="handleOnlineSelectProject" @online-load-more-messages="handleOnlineLoadMoreMessages" @online-submit-operation="handleOnlineSubmitOperation" @online-disconnect="handleOnlineDisconnect" @online-revoke="handleOnlineRevoke" />
        </div>
      </div>
    </div>
    <SidebarCreateForm v-if="!securityLock.isBlocked.value" />

    <!-- Mobile Bottom 3-Tab Navigation Bar: 对话 | 今天 | 资料 -->
    <nav v-if="!securityLock.isBlocked.value" class="bottom-nav" role="navigation">
      <button
        v-for="dest in PRIMARY_DESTINATIONS"
        :key="dest.id"
        type="button"
        class="bottom-nav-item"
        :data-dest="dest.id"
        :class="{ active: activeDrawer === dest.id && !settingsOpen }"
        @click="switchPrimaryDrawer(dest.id)"
      >
        <PrimaryNavIcon :id="dest.id" />
        <span v-if="dest.id === 'knowledge' && inboxBadgeCount > 0" class="nav-badge" :aria-label="t('inboxUnsortedBadge', { count: inboxBadgeCount })">{{ inboxBadgeCount }}</span>
        <span>{{ t(dest.navLabelKey) }}</span>
      </button>
    </nav>
    <MobileSecurityGate :security-lock="securityLock" />
  </div>
</template>
