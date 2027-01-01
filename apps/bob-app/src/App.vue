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
import TopbarMoreMenu from './components/TopbarMoreMenu.vue';
import HtmlDeliveryReviewPanel from './components/HtmlDeliveryReviewPanel.vue';
import ShareIntakeSheet from './components/ShareIntakeSheet.vue';
import { PRIMARY_DESTINATIONS, isTopbarSessionConfigVisible } from './navigation-ia.mjs';
import { resolveSettingsTopbarTitleKey } from './settings-ia.mjs';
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
  settingsMobileRoot,
  openSettings,
  backFromSettings,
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
  projectDetailOpen, closeProjectDetail, moveLocalConversation,
  renameProject, archiveProject, deleteProject, mergeProjects, listArchivedProjects,
} = useChatSession(shell);

const isMainAssistantView = computed(() => activeDrawer.value === 'chat' && !settingsOpen.value && !remoteConversation.value && (!sessionId.value || sessionId.value === assistantConversationId.value));
const showDesktopWorkspacePanels = computed(() => shouldShowDesktopWorkspacePanels({ isCompact: layoutState.value.isCompact, activeDrawer: activeDrawer.value, settingsOpen: settingsOpen.value, isMainAssistant: isMainAssistantView.value, hasRemoteConversation: Boolean(remoteConversation.value), userExpanded: workspacePanelsOpen.value }));
const showRemoteSessionConfigBtn = computed(() => isTopbarSessionConfigVisible({ activeDrawer: activeDrawer.value, settingsOpen: settingsOpen.value, hasRemoteConversation: Boolean(remoteConversation.value) }));
const inboxBadgeCount = computed(() => inbox?.unsortedCount?.value ?? inbox?.unsortedCount ?? 0);
const topbarTitle = computed(() => {
  const settingsKey = resolveSettingsTopbarTitleKey({ settingsOpen: settingsOpen.value, activeDrawer: activeDrawer.value, settingsView: settingsView.value, settingsTab: settingsTab.value, settingsMobileRoot: settingsMobileRoot.value, isCompact: layoutState.value.isCompact });
  if (settingsKey) return t(settingsKey);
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
const orbContextKey = computed(() => `${activeDrawer.value}:${settingsOpen.value}:${settingsView.value}:${settingsTab.value}:${settingsMobileRoot.value}:${sessionId.value || ''}:${remoteConversation.value?.session?.id || ''}`);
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
const globalHtmlReviewDraft = ref(null);
shell.openHtmlDeliveryReview = (d = {}) => { globalHtmlReviewDraft.value = { projectId: d.projectId || 'demo-qian-studio', taskId: d.taskId || 'task-open-day', candidateHtml: d.candidateHtml || '', candidateName: d.candidateName || '' }; };
const remoteDecisionBadge = ref({ count: 0, node: null, session: null });
shell.setRemoteDecisionBadge = next => { remoteDecisionBadge.value = next?.count > 0 ? next : { count: 0, node: null, session: null }; };
const globalPendingDecisionCount = computed(() => (liveAgentPendingCount.value || 0) + (remoteDecisionBadge.value?.count || 0));
const aiForumPlugin = ref(null);
shell.aiForumPlugin = aiForumPlugin;
shell.setAiForumPluginState = entry => { aiForumPlugin.value = entry || null; };
async function refreshAiForumPluginState() {
  if (typeof kernelBridge?.pluginsList !== 'function') return;
  const res = await kernelBridge.pluginsList().catch(() => null);
  aiForumPlugin.value = (res?.plugins || []).find(p => p.id === 'ai-forum') || null;
}
function handleOpenPendingDecision() {
  if (remoteDecisionBadge.value?.count > 0 && remoteDecisionBadge.value?.node && remoteDecisionBadge.value?.session) {
    void selectRemoteConversation({ node: remoteDecisionBadge.value.node, session: remoteDecisionBadge.value.session });
    return;
  }
  openAssistant();
}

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
    if (securityLock.isBlocked.value || settingsOpen.value || projectDetailOpen.value) return;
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
    return;
  }
  if (event.key === 'Escape' && settingsOpen.value && !jarvisHome?.activeTakeover?.value) {
    event.preventDefault();
    backFromSettings();
  }
}

function handleVisibilityChange() {
  if (typeof document !== 'undefined' && !document.hidden) resetSyncBackoffAndReload();
}

function handleConversationMenuOpen() {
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
  document.addEventListener('keydown', handleGlobalKeydown);
  document.addEventListener('visibilitychange', handleVisibilityChange);
  await securityLock.refresh();
  const bootAfterUnlock = async () => {
    await startup();
    void jarvisHome.refreshJarvisState(sessionId.value);
    void refreshAiForumPluginState();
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
    <header v-if="!securityLock.isBlocked.value" class="topbar" :class="{ 'topbar-centered-orb': isMainAssistantView, 'topbar-compact-settings': layoutState.isCompact && settingsOpen }">
      <button v-if="layoutState.isCompact && settingsOpen" type="button" class="topbar-back-btn" :aria-label="t('backToSettings')" @click="backFromSettings()">
        <svg class="topbar-svg" viewBox="0 0 24 24" aria-hidden="true"><path d="m15 18-6-6 6-6" /></svg>
        <span>{{ t(settingsMobileRoot ? 'close' : 'settings') }}</span>
      </button>
      <button v-else-if="layoutState.isCompact && activeDrawer === 'chat' && !settingsOpen" type="button" class="icon-button topbar-nav-toggle" :aria-label="t('openNavigation')" :aria-expanded="navigationOpen" @click="navigationOpen = !navigationOpen">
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
      <TopbarNodeMenu v-if="!(layoutState.isCompact && settingsOpen)" :device-paired="devicePaired" :device-online="deviceOnline" :device-sync-phase="deviceSyncPhase" :home-fault="homeFault" :remote-conversation="remoteConversation" :connection-target="connectionTarget" :connection-label="connectionLabel" :nodes="modelHub.state.remote_nodes || []" :active-runs="jarvisHome?.activeOrchestrationRuns?.value || []" :context-key="orbContextKey" @refresh="forceRefreshActiveConversation" @manage-nodes="handleWorkOpenSettingsTab('connection')" />
      <button v-if="globalPendingDecisionCount > 0 && !(layoutState.isCompact && settingsOpen)" type="button" class="topbar-decision-pill" @click="handleOpenPendingDecision"><span class="topbar-decision-dot" aria-hidden="true"></span><span>{{ t('topbarPendingDecisions', { count: globalPendingDecisionCount }) }}</span></button>
      <button v-if="showRemoteSessionConfigBtn" type="button" class="icon-button topbar-session-config" :aria-expanded="remoteSessionConfigOpen" :aria-label="t('sessionConfigTitle')" :title="t('sessionConfigTitle')" @click="remoteSessionConfigOpen = !remoteSessionConfigOpen">
        <svg class="topbar-svg" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6" /></svg>
      </button>
      <TopbarMoreMenu v-if="!(layoutState.isCompact && settingsOpen)" :is-compact="layoutState.isCompact" :immersive="immersive" :can-promote-to-work="Boolean(activeDrawer === 'chat' && !remoteConversation && !isMainAssistantView && messages?.length > 0)" :can-customize-widgets="Boolean(activeDrawer === 'chat' && !remoteConversation && (!sessionId || sessionId === assistantConversationId))" :widget-sheet-open="Boolean(jarvisHome?.widgetSheetOpen?.value)" :subscription-quotas="subscriptionQuotas" :quota-checkpoint="quotaCheckpoint" :context-key="orbContextKey" @open="handleConversationMenuOpen" @toggle-immersive="immersive = !immersive" @open-settings="openSettings()" @promote-to-work="promoteConversationToWork()" @toggle-widgets="jarvisHome.widgetSheetOpen.value = !jarvisHome.widgetSheetOpen.value; jarvisHome.editingWidgets.value = jarvisHome.widgetSheetOpen.value" />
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
          v-if="!settingsOpen && activeDrawer === 'schedule'"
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
          v-if="!settingsOpen && (activeDrawer === 'knowledge' || activeDrawer === 'inbox')"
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
    <ShareIntakeSheet v-if="!securityLock.isBlocked.value" />
    <HtmlDeliveryReviewPanel v-if="globalHtmlReviewDraft && !securityLock.isBlocked.value" :project-id="globalHtmlReviewDraft.projectId" :task-id="globalHtmlReviewDraft.taskId" :initial-candidate-html="globalHtmlReviewDraft.candidateHtml" :initial-candidate-name="globalHtmlReviewDraft.candidateName" @close="globalHtmlReviewDraft = null" />
    <DesktopWelcomeOverlay v-if="!securityLock.isBlocked.value" />
    <div v-if="projectDetailOpen && !securityLock.isBlocked.value" class="project-detail-overlay" role="dialog" :aria-label="t('manageProjects')" @click.self="closeProjectDetail">
      <div class="project-detail-modal">
        <header class="project-detail-header">
          <h2>{{ t('manageProjects') }}</h2>
          <button type="button" class="icon-button" :aria-label="t('closeProjectDetail')" @click="closeProjectDetail">×</button>
        </header>
        <div class="project-detail-body">
          <WorkView :project-filter-id="projectDetailModalId || ''" :readiness="readiness" :catalog="catalog" :schedules="personalOps.schedules" :active-session-id="sessionId" :active-main-role="activeMainRole" :online-state="onlineState" :remote-nodes="modelHub.state.remote_nodes || []" :paired-online="deviceOnline" :move-conversation="moveLocalConversation" :rename-project="renameProject" :archive-project="archiveProject" :delete-project="deleteProject" :merge-projects="mergeProjects" :list-archived-projects="listArchivedProjects" @open-conversation="id => { closeProjectDetail(); handleWorkOpenConversation(id); }" @move-conversation="({ conversationId, projectId }) => moveLocalConversation(conversationId, projectId)" @create-project="handleWorkCreateProject" @create-conversation="pid => { closeProjectDetail(); handleWorkCreateConversation(pid); }" @open-settings-tab="tab => { closeProjectDetail(); handleWorkOpenSettingsTab(tab); }" @create-project-todo="handleCreateProjectTodo" @toggle-todo-status="handleUpdateScheduleStatus" @start-todo-session="payload => { closeProjectDetail(); handleStartTodoSession(payload); }" @online-update-origin="handleOnlineUpdateOrigin" @online-save-node="handleOnlineSaveNode" @online-begin-pairing="handleOnlineBeginPairing" @online-exchange-pairing="handleOnlineExchangePairing" @online-refresh="handleOnlineRefresh" @online-select-project="handleOnlineSelectProject" @online-load-more-messages="handleOnlineLoadMoreMessages" @online-submit-operation="handleOnlineSubmitOperation" @online-disconnect="handleOnlineDisconnect" @online-revoke="handleOnlineRevoke" />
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
