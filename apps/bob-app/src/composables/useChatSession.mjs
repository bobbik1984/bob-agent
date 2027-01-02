import { normalizePrimaryDrawer } from '../navigation-ia.mjs';
import { normalizeSettingsTab, normalizeSettingsView } from '../settings-ia.mjs';
import {markRecentProject} from '../recent-projects.mjs';
import { computed, nextTick, ref, watch } from 'vue';
import { isBobNodeRuntime } from '../http-bridge.mjs';
import { loadClientState, saveClientState, chooseStartupConversation } from '../client-view-state.mjs';
import {
  loadWorkspacePanelsPref,
  resolveAssistantFirstStartup,
  saveWorkspacePanelsPref,
} from '../assistant-home-entry.mjs';
import { classifyUniversalDrop, detectQuickTodoPrefix } from '../quick-todo-parser.mjs';
import { createLayoutState } from '../layout-mode.mjs';
import { kernelBridge } from '../native-bridge.mjs';
import { getHomeModeState, HOME_MODE_REMOTE } from '../home-mode.mjs';
import { createSendController } from '../send-controller.mjs';
import {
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
} from '../chat-queue.mjs';
import {
  buildHarnessEffortOptions,
  buildHarnessModelOptions,
  deriveConversationTitle,
  isAbsoluteWorkspacePath,
  mapCreationErrorKey,
  splitParentAndSlug,
} from '../harness-models.mjs';
import {
  createExecutionController,
  canCancelExecution,
  executionStatusKey,
  singleFlight,
  blocksNewExecution,
} from '../execution-controller.mjs';

export function useChatSession(ctx) {
  const { t, locale } = ctx;

const sessionId = ref(null);
const assistantConversationId = ref(null);
const assistantLinks = ref([]);
const assistantPollFailed = ref(false);
let assistantPolling = false;
let assistantNextPoll = 0;
async function refreshAssistantResults() {
  if (!browserClient || assistantPolling || sessionId.value !== assistantConversationId.value || Date.now() < assistantNextPoll) return;
  const current = sessionId.value;
  assistantPolling = true;
  try {
    const result = await kernelBridge.assistantPoll(current);
    if (current === sessionId.value) {
      assistantLinks.value = result.links || [];
      assistantPollFailed.value = Boolean(result.errors?.length);
    }
  } catch { if (current === sessionId.value) assistantPollFailed.value = true; }
  finally { assistantPolling = false; assistantNextPoll = Date.now() + (assistantPollFailed.value ? 30000 : 8000); }
}
function assistantLink(message) { return assistantLinks.value.find(link => link.request_id === message.request_id); }
function openAssistantTarget(link) {
  const node = (ctx.modelHub.value.state.remote_nodes || []).find(n => n.id === link.connection_id);
  if (node) void selectRemoteConversation({node,session:{id:link.native_session_id,title:link.target_title}});
}
const browserClient = isBobNodeRuntime();
const newConversationPending = ref(false);
const clientState = loadClientState();
const messages = ref([]);
const readiness = ref(null);
const executions = ref([]);
const executionFault = ref(null);
const homeFault = ref(false);
const cancelPending = ref(new Set());
const dispatchPending = ref(false);
const catalog = ref(null);
const directorySyncRevision = ref(0);
const sidebarGroupMode = ref('project');
const sidebarSearch = ref('');
const remoteConversation = ref(null);
const resumeTarget = ref(null);
const workspacePanelsOpen = ref(loadWorkspacePanelsPref());
function setWorkspacePanelsOpen(open) {
  const next = Boolean(open);
  if (workspacePanelsOpen.value === next) return;
  workspacePanelsOpen.value = next;
  saveWorkspacePanelsPref(next);
}
function toggleWorkspacePanels() {
  if (settingsOpen.value || activeDrawer.value !== 'chat') {
    void switchPrimaryDrawer('chat');
    setWorkspacePanelsOpen(true);
    return;
  }
  setWorkspacePanelsOpen(!workspacePanelsOpen.value);
}
async function resumeLastWorkSession() {
  const target = resumeTarget.value;
  if (!target) return false;
  try {
    if (target.kind === 'remote' && target.node && target.session?.id) {
      await selectRemoteConversation({ node: target.node, session: target.session });
      resumeTarget.value = null;
      return true;
    }
    if (target.kind === 'local' && target.id) {
      const ok = await selectConversation(target.id);
      if (ok === false) return false;
      resumeTarget.value = null;
      return true;
    }
  } catch {
    fault.value = 'startupFailed';
    return false;
  }
  return false;
}
function dismissResumeTarget() {
  resumeTarget.value = null;
  try { localStorage.removeItem('bob-active-remote'); } catch {}
}
async function selectRemoteConversation(target) {
  restoreRemoteSelection.value = false;
  clearEphemeralShareContext();
  remoteConversation.value = target;
  try {
    localStorage.setItem(
      'bob-active-remote',
      JSON.stringify({ nodeId: target.node.id, session: { id: target.session.id, title: target.session.title } }),
    );
  } catch {}
  activeDrawer.value = 'chat';
  settingsOpen.value = false;
  navigationOpen.value = false;
  void flushCurrentViewState();
}

const restoreRemoteSelection = ref(true);
const expandedProjects = ref({});
const showLegacy = ref(false);
const matchesSidebar = item => !sidebarSearch.value.trim() || String(item.title || '').toLocaleLowerCase().includes(sidebarSearch.value.trim().toLocaleLowerCase());
const recentFirst = items => [...items].sort((a,b) => (Number(b.updated_at)||0)-(Number(a.updated_at)||0) || String(a.id).localeCompare(String(b.id)));
const isLegacyProject = item => item.source_kind === 'legacy_import' || (catalog.value?.imported_project_ids || []).includes(item.id);
const projectExpanded = id => expandedProjects.value[id] ?? (Boolean(sidebarSearch.value.trim()) || activeConversationItem.value?.project_id === id);
function toggleProject(id) { expandedProjects.value[id] = !projectExpanded(id); }
function activityText(item) { return Number(item.updated_at) > 0 ? new Date(Number(item.updated_at) * (Number(item.updated_at) < 1e12 ? 1000 : 1)).toLocaleDateString() : t('sidebarTimeUnknown'); }
const theme = ref('system');
const creatingKind = ref(null); // 'project' | 'conversation' | null
const REMOTE_NODE_PREFIX = 'node:';
function nodeCreationKey(node) {
  const id = typeof node === 'string' ? node : node?.id;
  if (!id) return '';
  const text = String(id);
  return text.startsWith(REMOTE_NODE_PREFIX) ? text : `${REMOTE_NODE_PREFIX}${text}`;
}
function parseNodeConnectionId(deviceId) {
  const text = String(deviceId || '');
  if (!text || text === 'none' || text === 'local') return '';
  return text.startsWith(REMOTE_NODE_PREFIX) ? text.slice(REMOTE_NODE_PREFIX.length) : text;
}
const creatingForProjectId = ref(null);
const newItemTitle = ref('');
const creationMode = ref('local');
const firstSessionMessage = ref('');
const nativeSetupReply = ref('');
const remoteHarnesses = {dsh:'DSH',claude:'Claude Code',grok:'Grok',codex:'Codex',agy:'AGY',pi:'Pi',copilot:'Copilot',kimi:'Kimi Code',qoder:'Qoder',zcode:'ZCode',workbuddy:'WorkBuddy',goose:'Goose'};
let nativeSetupTimer;
let nativeSetupCheckRetries = 0;
let nativeSetupPollStartedAt = 0;
const creationConnectionId = ref('');
const creationDeviceId = ref('');
const creationWorkspace = ref('');
const creationWorkspaceManual = ref(false);
const creationWorkspaces = ref([]);
const creationNodeSessionsCache = ref({});
const creationLoading = ref(false);
const creationNodeLoading = ref(false);
const creationBusy = ref(false);
const creationError = ref('');
const creationErrorDetail = ref('');
const creationModel = ref('');
const creationEffort = ref('');
const creationApprovalMode = ref('full_auto');
const creationModeKind = ref('standard');
const creationStartFirstSession = ref(true);
const creationProgressStatus = ref('');
const creationBackground = ref(false);
const showUnavailableTools = ref(false);
const remoteCreation = ref(null);
const directoryCreationRevision = ref(0);
const creationJournalKey = 'bob-dsh-create-v1';
const CREATE_PREFS_KEY = 'bob.createPrefs:v1';
const creationToolOrder = ['dsh', 'claude', 'codex', 'grok', 'agy', 'pi', 'copilot', 'kimi', 'qoder', 'zcode', 'workbuddy', 'goose'];
function loadSavedCreatePrefs() {
  try {
    if (typeof localStorage === 'undefined') return null;
    const raw = localStorage.getItem(CREATE_PREFS_KEY);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function saveCreatePrefs(prefs) {
  try {
    if (typeof localStorage === 'undefined') return;
    localStorage.setItem(CREATE_PREFS_KEY, JSON.stringify(prefs));
  } catch {}
}
const creationNodes = computed(() => (ctx.modelHub.value?.state?.remote_nodes || []).filter(node => node.enabled !== false));
const pairedCreationOwners = computed(() => browserClient ? [] : creationNodes.value.filter(node =>
  node.remark === 'web_host' || node.selectedProjectId === 'web_host'));
const pairedCreationOwner = computed(() => pairedCreationOwners.value.length === 1 ? pairedCreationOwners.value[0] : null);
const remoteCreationEnabled = computed(() => browserClient || Boolean(pairedCreationOwner.value));
function dshSetupBridge(owner) {
  if (!owner) return kernelBridge;
  const mapTarget = (connectionId) => (connectionId === owner.id ? 'local' : connectionId);
  const call = (command, args) => kernelBridge.pairedSessionSetup(owner.id, command, args);
  return {
    catalog: () => call('app_catalog'),
    projectLinks: () => call('app_project_links'),
    createProject: (projectId, title) => call('app_project_create', { projectId, title }),
    renameProject: (projectId, title, expectedVersion = null) =>
      call('app_project_rename', { projectId, title, ...(expectedVersion != null ? { expectedVersion } : {}) }),
    archiveProject: (projectId, archived = true, expectedVersion = null) =>
      call('app_project_archive', { projectId, archived, ...(expectedVersion != null ? { expectedVersion } : {}) }),
    deleteProject: (projectId, expectedVersion = null) =>
      call('app_project_delete', { projectId, ...(expectedVersion != null ? { expectedVersion } : {}) }),
    mergeProjects: (sourceProjectId, targetProjectId, expectedSourceVersion = null, expectedTargetVersion = null) =>
      call('app_project_merge', {
        sourceProjectId,
        targetProjectId,
        ...(expectedSourceVersion != null ? { expectedSourceVersion } : {}),
        ...(expectedTargetVersion != null ? { expectedTargetVersion } : {}),
      }),
    archivedProjects: () => call('app_project_archived_list', {}),
    dshInventory: (connectionId, refresh = false) =>
      call('app_dsh_inventory', { connectionId: mapTarget(connectionId), refresh }),
    dshWorkspaceGrant: (connectionId, path) =>
      call('app_dsh_workspace_grant', { connectionId: mapTarget(connectionId), path }),
    nodeBootstrapWorkspace: ({
      connectionId = 'local',
      slug,
      gitUrl = null,
      branch = null,
      parentDir = null,
      title = null,
    }) =>
      call('app_node_bootstrap_workspace', {
        connectionId: mapTarget(connectionId),
        slug,
        gitUrl: gitUrl ?? null,
        branch: branch ?? null,
        parentDir: parentDir ?? null,
        title: title ?? null,
      }),
    dshList: (connectionId) => call('app_dsh_list', { connectionId: mapTarget(connectionId) }),
    dshCreate: async (connectionId, sessionId, workspace, title) => {
      const res = await call('app_dsh_create', {
        connectionId: mapTarget(connectionId),
        sessionId,
        workspace,
        title,
      });
      if (connectionId === owner.id && res?.address?.connection_id === 'local') {
        return { ...res, address: { ...res.address, connection_id: connectionId } };
      }
      return res;
    },
    nativeSetup: async (args) => {
      const targetId = mapTarget(args?.connectionId);
      const res = await call('app_native_setup', { ...args, connectionId: targetId });
      if (args?.connectionId === owner.id && res?.address?.connection_id === 'local') {
        return { ...res, address: { ...res.address, connection_id: args.connectionId } };
      }
      return res;
    },
    projectLinkSet: (args) =>
      call('app_project_link_set', {
        ...args,
        ...(args?.connectionId ? { connectionId: mapTarget(args.connectionId) } : {}),
      }),
  };
}
const creationNode = computed(() => creationNodes.value.find(node => node.id === creationConnectionId.value));
let workspaceRead = 0;

function isInternalTestWorkspacePath(path) {
  const norm = String(path || '').replace(/\\/g, '/').toLowerCase();
  return /(^|\/)(tmp|temp|intake_runs|verification-workspaces|bob-agy-candidates|bob-codex-candidates|bob-native-setup)(\/|$)/i.test(norm);
}

function workspacesForNodeTool(inventory, tool) {
  return [...new Set((inventory?.workspaces || [])
    .filter(w => w.read_only !== true)
    .map(w => w.path)
    .filter(p => p && !isInternalTestWorkspacePath(p)))].sort();
}
let inventoryTimer;
async function pollCreationInventory(connectionId, deviceId) {
  if(!creatingKind.value || creationDeviceId.value!==deviceId)return;
  try {
    const inventory=await dshSetupBridge(pairedCreationOwner.value).dshInventory(connectionId,false);
    if(!creatingKind.value || creationDeviceId.value!==deviceId)return;
    creationNodeSessionsCache.value={...creationNodeSessionsCache.value,[connectionId]:inventory};
    if(!creationMode.value){const tool=inventory.tools?.find(t=>t.installed===true&&t.can_create);if(tool)selectCreationTool(tool.id);}
    if(inventory.refreshing)inventoryTimer=setTimeout(()=>pollCreationInventory(connectionId,deviceId),2000);
  }catch{creationError.value='createNodeUnavailable';}
}

const creationAvailableTools = computed(() => {
  const deviceId = creationDeviceId.value;
  if (!deviceId) return [];
  if (deviceId === 'none') {
    return [{ id: 'none', labelKey: 'createProjectOnly', kind: 'projectOnly', workspaces: [], count: 0, available: true, loaded: true }];
  }
  if (deviceId === 'local') {
    return [{ id: 'local', labelKey: 'createLocalAssistant', kind: 'local', workspaces: [], count: 0, available: true, loaded: true }];
  }
  if (!remoteCreationEnabled.value) return [];
  const connectionId = parseNodeConnectionId(deviceId);
  if (!connectionId) return [];
  const hasCache = Object.hasOwn(creationNodeSessionsCache.value, connectionId);
  const rows = creationNodeSessionsCache.value[connectionId] || [];
  return creationToolOrder.map((tool) => {
    const workspaces = workspacesForNodeTool(rows, tool);
    return {
      id: tool,
      label: remoteHarnesses[tool],
      kind: 'remote',
      workspaces,
      count: workspaces.length,
      available: rows?.tools?.some(item=>item.id===tool && item.installed===true && item.can_create===true) || false,
      state: rows?.tools?.find(item=>item.id===tool)?.auth_state || 'unknown',
      stale: rows?.stale===true || rows?.tools?.find(item=>item.id===tool)?.stale===true,
      loaded: hasCache,
    };
  });
});

const creationSupportsModel = computed(() =>
  ['codex', 'claude', 'grok', 'copilot', 'pi', 'dsh'].includes(creationMode.value),
);
const creationSupportsEffort = computed(() =>
  ['codex', 'claude', 'grok', 'pi', 'dsh'].includes(creationMode.value),
);
const creationModelOptions = computed(() => {
  const dynamicList = creationNodeSessionsCache.value[creationConnectionId.value]?.tools?.find(
    item => item.id === creationMode.value,
  )?.models;
  return buildHarnessModelOptions(creationMode.value, dynamicList, t('modelNodeDefault'));
});
const creationEffortOptions = computed(() => {
  const dynamicList = creationNodeSessionsCache.value[creationConnectionId.value]?.tools?.find(
    item => item.id === creationMode.value,
  )?.models;
  return buildHarnessEffortOptions(
    creationMode.value,
    creationModel.value,
    dynamicList,
    t('effortNodeDefault'),
    t,
  );
});

async function loadCreationWorkspaces() {
  const read = ++workspaceRead;
  creationWorkspace.value = '';
  creationWorkspaces.value = [];
  creationError.value = '';
  const node = creationNode.value;
  const tool = creationMode.value;
  if (node?.id && !parseNodeConnectionId(creationDeviceId.value)) {
    creationDeviceId.value = nodeCreationKey(node);
  }
  creationLoading.value = Boolean(node && Object.hasOwn(remoteHarnesses,tool));
  if (!creationLoading.value) return;
  try {
    const rows = await dshSetupBridge(pairedCreationOwner.value).dshInventory(node.id);
    if (read !== workspaceRead) return;
    if (!Array.isArray(rows?.tools)) throw Error('DSH_DIRECTORY_INVALID');
    const normalized = rows;
    creationNodeSessionsCache.value = { ...creationNodeSessionsCache.value, [node.id]: normalized };
    creationWorkspaces.value = workspacesForNodeTool(normalized, tool);

  } catch {
    if (read === workspaceRead) creationError.value = 'createNodeUnavailable';
  } finally {
    if (read === workspaceRead) creationLoading.value = false;
  }
}

const layoutState = ref(
  createLayoutState(
    typeof window !== 'undefined' ? window : { innerWidth: 1180, innerHeight: 757 },
    typeof navigator !== 'undefined' ? navigator : { userAgent: '' },
  ),
);
function updateLayoutState() {
  if (typeof window === 'undefined') return;
  layoutState.value = createLayoutState(window, navigator);
}

let poll = null;
let disposed = false;
let releaseViewport = () => {};
let draftSaveTimer = null;
let scrollSaveTimer = null;
const locallyAccepted = new Map();
let unconfirmedRequest = null;

const executionController = createExecutionController(kernelBridge);
const directProviderEnabled = computed(
  () =>
    readiness.value?.mode === 'direct_provider' &&
    readiness.value?.execution_available === true,
);
const executionEnabled = computed(
  () =>
    (readiness.value?.mode === 'codex_readonly' ||
      readiness.value?.mode === 'direct_provider') &&
    readiness.value?.execution_available === true,
);
const homeConfigured = computed(() => readiness.value?.mode === 'home_configured');
const pairingStatusState = ref(null);
const hasOnlineDeviceGroup = computed(() =>
  (catalog.value?.device_groups || []).some(
    g => g.availability_state === 'online' || g.immediate_execution_available,
  ),
);
const devicePaired = computed(
  () =>
    homeConfigured.value ||
    Boolean(ctx.onlineState?.connected) ||
    ['connected', 'confirmed', 'paired', 'home_ready'].includes(
      pairingStatusState.value?.state,
    ) ||
    Boolean(pairingStatusState.value?.paired_home) ||
    Boolean(pairingStatusState.value?.online_node) ||
    hasOnlineDeviceGroup.value,
);
const homeReachable = ref(false);
const homeSyncPending = ref(false);
const hasRemoteSyncTarget = computed(
  () =>
    !browserClient &&
    (homeConfigured.value ||
      Boolean(ctx.onlineState?.connected) ||
      ['connected', 'confirmed', 'paired', 'home_ready'].includes(
        pairingStatusState.value?.state,
      ) ||
      Boolean(pairingStatusState.value?.paired_home) ||
      Boolean(pairingStatusState.value?.online_node) ||
      (ctx.modelHub?.value?.state?.remote_nodes || []).some(n => n && n.enabled !== false)),
);
const deviceOnline = computed(() => homeReachable.value && !homeFault.value);
// The badge identifies the connected target, never infers it from this screen's size.
const pairedHomeIdentity = computed(() => catalog.value?.device_groups?.find(group => group.role === 'paired_home')?.device_id);
const connectionTarget = computed(() => browserClient
  ? { kind: 'server', label: t('connectionWebNode') }
  : homeConfigured.value || pairingStatusState.value?.role === 'replica'
    ? { kind: 'home', label: pairedHomeIdentity.value ? t('connectionHome') + ' · ' + pairedHomeIdentity.value.slice(0, 6) : t('connectionHome') }
    : { kind: 'local', label: t('connectionLocal') });
const connectionLabel = computed(() => t('connectionTargetDetails', {
  target: connectionTarget.value.label,
  status: t(deviceOnline.value ? 'connectionStatusOnline' : 'connectionStatusUnknown'),
}));

const sendLabel = computed(() => executionEnabled.value || homeConfigured.value);
const byMessage = computed(() => new Map(executions.value.map(run => [run.message_id, run])));

function messageExecution(message) {
  return (
    byMessage.value.get(message.id) ||
    executions.value.find(run => run.request_id === message.request_id && !!message.request_id)
  );
}
function messageStatus(message) {
  if (message.role === 'assistant') {
    return [
      'codex_execution',
      'home_codex_execution',
      'direct_provider',
      'replica_direct_provider',
      'native_session_result',
    ].includes(message.source)
      ? 'replySaved'
      : 'probeReplySaved';
  }
  return executionStatusKey(messageExecution(message)) || statusKeys[message.send_state] || 'unknown';
}

const available = kernelBridge.available();
const connectionKey = computed(() =>
  !available
    ? 'nativeRequired'
    : directProviderEnabled.value
      ? 'directProviderReady'
      : executionEnabled.value
        ? 'codexReadOnlyReady'
        : homeConfigured.value
          ? 'homeConfiguredHint'
          : readiness.value
            ? 'providerUnconfigured'
            : 'loading',
);

const activeDrawer = ref('chat');
const previousNonSettingsDrawer = ref('chat');
const settingsOpen = ref(false);
const immersive = ref(false);
try { immersive.value = localStorage.getItem('bob-immersive') === 'true'; } catch {}
watch(immersive, value => { try { localStorage.setItem('bob-immersive', String(value)); } catch {} });
const immersiveActive = computed(() => immersive.value && activeDrawer.value === 'chat' && !settingsOpen.value);
const settingsView = ref('home'); // 'home' | 'device' | 'provider'
const settingsTab = ref('model'); // 'model' | 'connection' | 'workspace' | 'tasks' | 'privacy' | 'plugins' | 'appearance'
const settingsMobileRoot = ref(false);
const knowledgeSubtab = ref('notes'); // 'notes' | 'tickets' | 'memories' | 'decisions'
const navigationOpen = ref(false);
const devicePanel = ref(null);
const deviceCapabilities = ref(null);

const fallbackConversationTitle = computed(
  () => messages.value.find(m => m.role === 'user')?.content?.slice(0, 60) || t('conversation'),
);
const activeConversationItem = computed(() =>
  catalog.value?.conversations?.find(c => c.id === sessionId.value) || null,
);
const currentConversation = computed(
  () => sessionId.value === assistantConversationId.value ? t('defaultAssistant') : (messages.value.length ? (activeConversationItem.value?.title || fallbackConversationTitle.value) : t('conversation')),
);
const totalUnreadCount = computed(() =>
  (catalog.value?.conversations || []).reduce((sum, c) => sum + (c.unread_count || 0), 0),
);
const standaloneList = computed(() => {
  if (catalog.value?.standalone_conversations) return recentFirst(catalog.value.standalone_conversations.filter(matchesSidebar));
  if (!sessionId.value) return [];
  return [
    {
      id: sessionId.value,
      title: fallbackConversationTitle.value,
      unread_count: 0,
      target_device_online: true,
      status_reason: '',
    },
  ];
});
const projectList = computed(() => recentFirst((catalog.value?.projects || []).map(p => ({...p, updated_at: Math.max(Number(p.updated_at)||0, ...(catalog.value?.conversations || []).filter(c => c.project_id === p.id).map(c => Number(c.updated_at)||0))}))).filter(p => (showLegacy.value || sidebarSearch.value.trim() || !isLegacyProject(p)) && (matchesSidebar(p) || projectConversations(p.id).length)));
const legacyCount = computed(() => (catalog.value?.projects || []).filter(isLegacyProject).length);
const deviceGroupList = computed(() => (catalog.value?.device_groups || []).map(g => ({...g, conversations: recentFirst((g.conversations || []).filter(c => !(catalog.value?.imported_project_ids || []).includes(c.project_id) && matchesSidebar(c)))})));
function projectConversations(projectId) {
  return (recentFirst(catalog.value?.conversations || [])).filter(c => c.project_id === projectId && (matchesSidebar(c) || matchesSidebar((catalog.value?.projects || []).find(p => p.id === projectId) || {})));
}

const projectDetailModalId = ref(null);
const projectDetailOpen = computed(() => projectDetailModalId.value !== null);
function openProjectDetail(projectId) {
  navigationOpen.value = false;
  projectDetailModalId.value = projectId || '';
  void ctx.loadPersonalOps();
  void ctx.loadModelHub();
}
function closeProjectDetail() {
  projectDetailModalId.value = null;
}
function openProjectDirectory() {
  void switchPrimaryDrawer('chat');
  sidebarGroupMode.value = 'project';
  if (layoutState.value.isCompact) navigationOpen.value = true;
  else setWorkspacePanelsOpen(true);
}

async function switchPrimaryDrawer(drawer) {
  if (drawer === 'work') return openProjectDirectory();
  if (drawer === 'settings') {
    navigationOpen.value = false;
    toggleSettingsHome();
    return;
  }
  drawer = normalizePrimaryDrawer(drawer);
  if (drawer === 'chat' && activeDrawer.value === 'chat' && !settingsOpen.value) {
    if (layoutState.value.isCompact) {
      navigationOpen.value = !navigationOpen.value;
    } else {
      toggleWorkspacePanels();
    }
    return;
  }
  navigationOpen.value = false;
  closeProjectDetail();
  previousNonSettingsDrawer.value = drawer;
  activeDrawer.value = drawer;
  settingsOpen.value = false;
  settingsMobileRoot.value = false;
  if (drawer === 'schedule' || drawer === 'knowledge' || drawer === 'inbox') {
    if (available && kernelBridge.syncHome) {
      void kernelBridge.syncHome().then(async status => {
        if (status !== 'sync_checked' || disposed) return;
        directorySyncRevision.value += 1;
        const snap = await kernelBridge.catalog().catch(() => null);
        if (snap && !disposed) applyCatalogPreferences(snap);
        void ctx.loadModelHub();
        void ctx.loadPersonalOps();
        if (ctx.inbox?.loadInbox) void ctx.inbox.loadInbox();
      }).catch(() => {});
    }
    await ctx.loadPersonalOps();
    if ((drawer === 'inbox' || drawer === 'knowledge') && ctx.inbox?.loadInbox) {
      await ctx.inbox.loadInbox();
      void ctx.inbox.loadTriageDraft?.(false);
    }
  }
}

function navigateToChat() {
  navigationOpen.value = false;
  closeProjectDetail();
  previousNonSettingsDrawer.value = 'chat';
  activeDrawer.value = 'chat';
  settingsOpen.value = false;
  settingsMobileRoot.value = false;
}

let attachmentSessionEpoch = 0;

async function activateLocalConversation(cid, { draftText = '' } = {}) {
  attachmentSessionEpoch += 1;
  remoteConversation.value = null;
  try {
    localStorage.removeItem('bob-active-remote');
  } catch {}
  clearEphemeralShareContext();
  locallyAccepted.clear();
  messages.value = [];
  executions.value = [];
  composerAttachments.value = [];
  fault.value = null;
  executionFault.value = null;
  sessionId.value = cid;
  newConversationPending.value = false;
  clientState.selectedConversation = cid;
  saveClientState(clientState);
  draft.value = draftText;
  controller.loadDraft(draftText, 0);
  previousNonSettingsDrawer.value = 'chat';
  activeDrawer.value = 'chat';
  settingsOpen.value = false;
  settingsMobileRoot.value = false;
  navigationOpen.value = false;
  closeProjectDetail();
  await reload();
}

async function openSettings({ tab = null, view = 'home' } = {}) {
  if (activeDrawer.value !== 'settings' && !settingsOpen.value) {
    previousNonSettingsDrawer.value = normalizePrimaryDrawer(activeDrawer.value);
  }
  const normalizedView = normalizeSettingsView(view);
  activeDrawer.value = 'settings';
  navigationOpen.value = false;
  closeProjectDetail();
  settingsView.value = normalizedView;
  settingsOpen.value = true;
  if (tab) {
    const normalized = normalizeSettingsTab(tab);
    settingsTab.value = normalized;
    settingsMobileRoot.value = false;
    await switchSettingsTab(normalized, { view: normalizedView });
    return;
  }
  if (normalizedView === 'about') {
    settingsMobileRoot.value = false;
    return;
  }
  settingsTab.value = 'model';
  settingsMobileRoot.value = Boolean(layoutState.value.isCompact);
  void ctx.loadModelHub?.();
  void ctx.loadPersonalOps?.();
  if (available && !remoteConversation.value && sessionId.value && kernelBridge.routeGet) {
    const targetSession = sessionId.value;
    void kernelBridge.routeGet(targetSession).then(r => {
      if (r && sessionId.value === targetSession && !remoteConversation.value) {
        ctx.executionRoute.value = r;
      }
    }).catch(() => {});
  }
}

function closeSettings() {
  settingsOpen.value = false;
  settingsView.value = 'home';
  settingsMobileRoot.value = false;
  activeDrawer.value = previousNonSettingsDrawer.value || 'chat';
}

function backFromSettings() {
  if (!settingsOpen.value) return;
  if (settingsView.value === 'provider') {
    settingsView.value = 'home';
    settingsTab.value = 'model';
    settingsMobileRoot.value = false;
    return;
  }
  if (settingsView.value === 'about') {
    settingsView.value = 'home';
    settingsMobileRoot.value = Boolean(layoutState.value.isCompact);
    return;
  }
  if (layoutState.value.isCompact && !settingsMobileRoot.value) {
    settingsMobileRoot.value = true;
    return;
  }
  closeSettings();
}

function toggleSettingsHome() {
  if (settingsOpen.value && settingsView.value === 'home') {
    closeSettings();
  } else {
    void openSettings();
  }
}

async function switchSettingsTab(tab, { view = 'home' } = {}) {
  const normalized = normalizeSettingsTab(tab);
  settingsTab.value = normalized;
  settingsView.value = normalizeSettingsView(view);
  settingsMobileRoot.value = false;
  if (normalized === 'connection') {
    await nextTick();
    await devicePanel.value?.openDetails();
  } else if (normalized === 'model') {
    await ctx.loadModelHub?.();
    if (available && !remoteConversation.value && sessionId.value && kernelBridge.routeGet) {
      const targetSession = sessionId.value;
      const r = await kernelBridge.routeGet(targetSession).catch(() => null);
      if (r && sessionId.value === targetSession && !remoteConversation.value) {
        ctx.executionRoute.value = r;
      }
    }
  } else if (normalized === 'workspace') {
    await ctx.loadPersonalOps?.();
  } else if (normalized === 'tasks') {
    if (available && !remoteConversation.value && sessionId.value && kernelBridge.routeGet) {
      const targetSession = sessionId.value;
      const r = await kernelBridge.routeGet(targetSession).catch(() => null);
      if (r && sessionId.value === targetSession && !remoteConversation.value) {
        ctx.executionRoute.value = r;
      }
    }
  }
}

async function openDevices() {
  await openSettings({ tab: 'connection' });
}

const settingsPanel = ref(null);
let settingsTrigger = null;
function focusFirstVisibleSettingsControl() {
  const root = settingsPanel.value;
  if (!root) return;
  const candidates = root.querySelectorAll('button,select,input,textarea,summary,[tabindex="0"]');
  for (const el of candidates) {
    if (el.disabled) continue;
    if (typeof el.getClientRects === 'function' && el.getClientRects().length === 0) continue;
    el.focus?.();
    return;
  }
  root.focus?.();
}
watch(settingsOpen, async open => {
  if (open) settingsTrigger = document.activeElement;
  else if (activeDrawer.value === 'settings') {
    activeDrawer.value = previousNonSettingsDrawer.value || 'chat';
  }
  await nextTick();
  if (open) focusFirstVisibleSettingsControl();
  else if (settingsTrigger && settingsTrigger.isConnected) settingsTrigger.focus?.();
});
watch([settingsView, settingsMobileRoot], async () => {
  if (!settingsOpen.value) return;
  await nextTick();
  focusFirstVisibleSettingsControl();
});

function settingsKeydown(event) {
  if (event.key === 'Escape') {
    event.preventDefault();
    event.stopPropagation();
    backFromSettings();
    return;
  }
  if (event.key !== 'Tab') return;
  const controls = [
    ...settingsPanel.value.querySelectorAll('button,select,input,textarea,summary,[tabindex="0"]'),
  ].filter(el => !el.disabled && (typeof el.getClientRects !== 'function' || el.getClientRects().length > 0));
  const first = controls[0];
  const last = controls.at(-1);
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last?.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first?.focus();
  }
}

function formatMessageTime(ts) {
  if (ts === null || ts === undefined || ts === '' || typeof ts === 'boolean') return '';
  const raw = typeof ts === 'number' ? ts : Number(ts);
  if (Number.isFinite(raw) && raw <= 0) return '';
  const ms = Number.isFinite(raw) ? (raw < 1e12 && raw > 1e9 ? raw * 1000 : raw) : Date.parse(String(ts));
  if (!Number.isFinite(ms) || ms < 946684800000) return '';
  const d = new Date(ms);
  const now = new Date();
  const p = n => String(n).padStart(2, '0');
  const hm = `${p(d.getHours())}:${p(d.getMinutes())}`;
  if (d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate()) return hm;
  if (d.getFullYear() === now.getFullYear()) return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${hm}`;
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${hm}`;
}

const copyState = ref({});
async function copyReply(message) {
  try {
    await navigator.clipboard.writeText(message.content);
    copyState.value = { ...copyState.value, [message.id]: 'copied' };
    setTimeout(() => {
      if (copyState.value[message.id] === 'copied') {
        const next = { ...copyState.value };
        delete next[message.id];
        copyState.value = next;
      }
    }, 1600);
  } catch {
    copyState.value = { ...copyState.value, [message.id]: 'copyFailed' };
  }
}

const draft = ref('');
const saving = ref(false);
const loading = ref(true);
const fault = ref(null);
const input = ref(null);
const historyRegion = ref(null);
const composerAttachments = ref([]);
const composerFileInput = ref(null);
// Pure in-memory ephemeral context for WP-P1.4 "Just this once" share handoffs.
// Never persisted to SQLite drafts or localStorage; cleared on send, cancel, or conversation switch.
const ephemeralShareContext = ref(null);
function setEphemeralShareContext(entry) {
  const prev = ephemeralShareContext.value;
  if (prev?.batchId && prev.batchId !== entry?.batchId && prev.ephemeralPaths?.length) {
    void kernelBridge.shareIntakeClearEphemeral?.({ batchId: prev.batchId }).catch(() => {});
  }
  const text = String(entry?.text ?? '').trim();
  if (!text) {
    ephemeralShareContext.value = null;
    return;
  }
  ephemeralShareContext.value = {
    batchId: String(entry?.batchId ?? '').trim() || 'ephemeral',
    text,
    summaryLabel: String(entry?.summaryLabel ?? '').trim() || text.slice(0, 48),
    itemCount: Math.max(1, Number(entry?.itemCount) || 1),
    ephemeralPaths: Array.isArray(entry?.ephemeralPaths) ? [...entry.ephemeralPaths] : [],
  };
}
function clearEphemeralShareContext() {
  const prev = ephemeralShareContext.value;
  ephemeralShareContext.value = null;
  if (prev?.batchId && prev.ephemeralPaths?.length && available && kernelBridge.shareIntakeClearEphemeral) {
    void kernelBridge.shareIntakeClearEphemeral({ batchId: prev.batchId }).catch(() => {});
  }
}
const historyPullUpDistance = ref(0);
let historyTouchStartY = null;
let historyWheelOverscroll = 0;
let historyWheelResetTimer = null;

function openComposerFilePicker() {
  composerFileInput.value?.click?.();
}

function isTextComposerFile(f) {
  const m = String(f?.type || '').toLowerCase();
  const n = String(f?.name || '').toLowerCase();
  if (m.startsWith('image/') || m.startsWith('audio/') || m.startsWith('video/') || m === 'application/pdf') return false;
  if (m.startsWith('text/') || m.includes('json') || m.includes('yaml') || m.includes('xml') || m.includes('javascript')) return true;
  return /\.(txt|md|json|ya?ml|csv|tsv|py|rs|js|mjs|cjs|ts|tsx|jsx|vue|html|css|scss|sh|bat|ps1|toml|ini|cfg|log|sql|gd|tscn)$/i.test(n);
}

function isImageComposerFile(f) {
  const m = String(f?.type || '').toLowerCase();
  const n = String(f?.name || '').toLowerCase();
  if (m.startsWith('image/')) return true;
  return /\.(png|jpe?g|webp|gif|bmp|heic|heif)$/i.test(n);
}

function isDocumentComposerFile(f) {
  const m = String(f?.type || '').toLowerCase();
  const n = String(f?.name || '').toLowerCase();
  if (
    m === 'application/pdf' ||
    m === 'application/vnd.openxmlformats-officedocument.wordprocessingml.document' ||
    m === 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet' ||
    m === 'application/vnd.openxmlformats-officedocument.presentationml.presentation' ||
    m === 'application/vnd.ms-excel' ||
    m === 'application/vnd.oasis.opendocument.spreadsheet'
  ) {
    return true;
  }
  return /\.(pdf|docx|xlsx|xls|xlsb|ods|pptx)$/i.test(n);
}

function guessDocumentMimeType(f) {
  const m = String(f?.type || '').toLowerCase();
  if (m) return m;
  const n = String(f?.name || '').toLowerCase();
  if (n.endsWith('.pdf')) return 'application/pdf';
  if (n.endsWith('.docx')) return 'application/vnd.openxmlformats-officedocument.wordprocessingml.document';
  if (n.endsWith('.xlsx')) return 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet';
  if (n.endsWith('.xls')) return 'application/vnd.ms-excel';
  if (n.endsWith('.pptx')) return 'application/vnd.openxmlformats-officedocument.presentationml.presentation';
  return 'application/octet-stream';
}

async function readBinaryComposerAttachment(f, fallbackMime, onProgress) {
  if (typeof FileReader === 'undefined' || typeof Blob === 'undefined' || !(f instanceof Blob)) {
    return null;
  }
  const rawDataUrl = await new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onprogress = evt => {
      if (evt.lengthComputable && evt.total > 0) {
        onProgress?.(Math.min(95, Math.max(5, Math.round((evt.loaded / evt.total) * 100))));
      }
    };
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(reader.error || new Error('FILE_READ_FAILED'));
    reader.readAsDataURL(f);
  });
  const commaIdx = rawDataUrl.indexOf(',');
  if (commaIdx < 0) return null;
  const header = rawDataUrl.slice(0, commaIdx);
  const b64 = rawDataUrl.slice(commaIdx + 1).trim();
  const mimeMatch = /^data:([^;]+);base64$/i.exec(header);
  const mimeType = mimeMatch ? mimeMatch[1].toLowerCase() : fallbackMime;
  return { mimeType, dataBase64: b64 };
}

function guessImageMimeType(f) {
  const m = String(f?.type || '').toLowerCase();
  if (m.startsWith('image/')) return m;
  const n = String(f?.name || '').toLowerCase();
  if (n.endsWith('.jpg') || n.endsWith('.jpeg')) return 'image/jpeg';
  if (n.endsWith('.webp')) return 'image/webp';
  if (n.endsWith('.gif')) return 'image/gif';
  return 'image/png';
}

async function readImageComposerAttachment(f, onProgress) {
  if (typeof FileReader === 'undefined' || typeof Blob === 'undefined' || !(f instanceof Blob)) {
    return null;
  }
  const rawDataUrl = await new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onprogress = evt => {
      if (evt.lengthComputable && evt.total > 0) {
        onProgress?.(Math.min(95, Math.max(5, Math.round((evt.loaded / evt.total) * 100))));
      }
    };
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(reader.error || new Error('FILE_READ_FAILED'));
    reader.readAsDataURL(f);
  });
  let finalDataUrl = rawDataUrl;
  // Preserve original crisp PNG/JPEG up to 2 MB (keeps QR codes razor-sharp); downscale larger photos cleanly.
  if (
    rawDataUrl.length > 2.8 * 1024 * 1024 &&
    typeof Image !== 'undefined' &&
    typeof document !== 'undefined'
  ) {
    try {
      const img = await new Promise((resolve, reject) => {
        const el = new Image();
        el.onload = () => resolve(el);
        el.onerror = reject;
        el.src = rawDataUrl;
      });
      const maxDim = 1600;
      const scale = Math.min(1, maxDim / Math.max(img.width || 1, img.height || 1));
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round((img.width || 1) * scale));
      canvas.height = Math.max(1, Math.round((img.height || 1) * scale));
      const ctx2d = canvas.getContext('2d');
      if (ctx2d) {
        ctx2d.drawImage(img, 0, 0, canvas.width, canvas.height);
        finalDataUrl = canvas.toDataURL('image/jpeg', 0.88);
      }
    } catch {
      // Fall back to original data URL if canvas resize fails.
    }
  }
  const commaIdx = finalDataUrl.indexOf(',');
  if (commaIdx < 0) return null;
  const header = finalDataUrl.slice(0, commaIdx);
  const b64 = finalDataUrl.slice(commaIdx + 1).trim();
  const mimeMatch = /^data:([^;]+);base64$/i.exec(header);
  const mimeType = mimeMatch ? mimeMatch[1].toLowerCase() : guessImageMimeType(f);
  return { mimeType, dataBase64: b64 };
}

async function handleComposerFiles(event) {
  const files = Array.from(event?.target?.files || []);
  const startSession = sessionId.value;
  const startEpoch = attachmentSessionEpoch;
  for (const f of files) {
    if (sessionId.value !== startSession || attachmentSessionEpoch !== startEpoch) break;
    const id = crypto.randomUUID();
    const textCandidate =
      isTextComposerFile(f) && (f.size || 0) <= 256 * 1024;
    const imageCandidate =
      !textCandidate && isImageComposerFile(f) && (f.size || 0) <= 12 * 1024 * 1024;
    const docCandidate =
      !textCandidate && !imageCandidate && isDocumentComposerFile(f) && (f.size || 0) <= 7.5 * 1024 * 1024;
    const needsRead = textCandidate || imageCandidate || docCandidate;
    const item = {
      id,
      name: f.name || 'file',
      size: f.size || 0,
      type: f.type || '',
      content: '',
      mimeType: '',
      dataBase64: '',
      status: needsRead ? 'reading' : 'ready',
      progress: needsRead ? 5 : 100,
      errorReason: '',
    };
    composerAttachments.value = [...composerAttachments.value, item];
    const updateItem = patch => {
      if (sessionId.value !== startSession || attachmentSessionEpoch !== startEpoch) return;
      composerAttachments.value = composerAttachments.value.map(att =>
        att.id === id ? { ...att, ...patch } : att,
      );
    };
    if (textCandidate) {
      try {
        let content = '';
        if (typeof FileReader !== 'undefined' && typeof Blob !== 'undefined' && f instanceof Blob) {
          content = await new Promise((resolve, reject) => {
            const reader = new FileReader();
            reader.onprogress = evt => {
              if (evt.lengthComputable && evt.total > 0) {
                const pct = Math.min(99, Math.max(5, Math.round((evt.loaded / evt.total) * 100)));
                updateItem({ progress: pct });
              }
            };
            reader.onload = () => resolve(String(reader.result || ''));
            reader.onerror = () => reject(reader.error || new Error('FILE_READ_FAILED'));
            reader.readAsText(f);
          });
        } else if (typeof f.text === 'function') {
          updateItem({ progress: 50 });
          content = await f.text();
        }
        updateItem({ content, status: 'ready', progress: 100 });
      } catch {
        updateItem({ status: 'error', progress: 0, errorReason: 'FILE_READ_FAILED' });
      }
    } else if (imageCandidate) {
      try {
        const parsed = await readImageComposerAttachment(f, pct => updateItem({ progress: pct }));
        if (parsed?.dataBase64) {
          updateItem({
            mimeType: parsed.mimeType,
            dataBase64: parsed.dataBase64,
            status: 'ready',
            progress: 100,
          });
        } else {
          updateItem({ status: 'ready', progress: 100 });
        }
      } catch {
        updateItem({ status: 'error', progress: 0, errorReason: 'FILE_READ_FAILED' });
      }
    } else if (docCandidate) {
      try {
        const parsed = await readBinaryComposerAttachment(
          f,
          guessDocumentMimeType(f),
          pct => updateItem({ progress: pct }),
        );
        if (parsed?.dataBase64) {
          updateItem({
            mimeType: parsed.mimeType,
            dataBase64: parsed.dataBase64,
            status: 'ready',
            progress: 100,
          });
        } else {
          updateItem({ status: 'ready', progress: 100 });
        }
      } catch {
        updateItem({ status: 'error', progress: 0, errorReason: 'FILE_READ_FAILED' });
      }
    }
  }
  if (event?.target) event.target.value = '';
}

const composerAttachmentsUploading = computed(() =>
  composerAttachments.value.some(att => att.status === 'reading' || att.status === 'uploading'),
);

const composerUploadSummary = computed(() => {
  const list = composerAttachments.value;
  const active = list.filter(att => att.status === 'reading' || att.status === 'uploading');
  const totalCount = list.length;
  if (totalCount === 0) return { activeCount: 0, totalCount: 0, pct: 0 };
  const sumPct = list.reduce((sum, att) => {
    if (att.status === 'ready' || att.status === 'staged') return sum + 100;
    if (att.status === 'error') return sum;
    return sum + (Number(att.progress) || 0);
  }, 0);
  return {
    activeCount: active.length,
    totalCount,
    pct: Math.round(sumPct / totalCount),
  };
});

function removeComposerAttachment(id) {
  composerAttachments.value = composerAttachments.value.filter(a => a.id !== id);
}

function formatComposerAttachments(list) {
  if (!list?.length) return '';
  return list
    .map(a =>
      a.content
        ? `[Attachment: ${a.name}]\n\`\`\`\n${String(a.content).slice(0, 16384)}\n\`\`\``
        : `[Attachment: ${a.name} (${a.size || 0} bytes)]`,
    )
    .join('\n\n');
}

function onHistoryTouchStart(event) {
  const el = historyRegion.value;
  const atBottom = !el || el.scrollHeight - el.scrollTop - el.clientHeight <= 16;
  historyTouchStartY = atBottom ? (event?.touches?.[0]?.clientY ?? null) : null;
  historyPullUpDistance.value = 0;
}

function onHistoryTouchMove(event) {
  if (historyTouchStartY === null) return;
  const y = event?.touches?.[0]?.clientY;
  if (typeof y !== 'number') return;
  const delta = historyTouchStartY - y;
  const el = historyRegion.value;
  const atBottom = !el || el.scrollHeight - el.scrollTop - el.clientHeight <= 20;
  if (delta > 8 && atBottom) {
    historyPullUpDistance.value = Math.min(72, Math.round((delta - 8) * 0.75));
  } else if (delta <= 0) {
    historyPullUpDistance.value = 0;
  }
}

function onHistoryTouchEnd() {
  const dist = historyPullUpDistance.value;
  historyTouchStartY = null;
  historyPullUpDistance.value = 0;
  if (dist >= 36) {
    void forceRefreshActiveConversation();
  }
}

function onHistoryWheel(event) {
  if (!(event?.deltaY > 24)) return;
  const el = historyRegion.value;
  const atBottom = !el || el.scrollHeight - el.scrollTop - el.clientHeight <= 8;
  if (!atBottom) {
    historyWheelOverscroll = 0;
    return;
  }
  historyWheelOverscroll += event.deltaY;
  if (historyWheelResetTimer) clearTimeout(historyWheelResetTimer);
  historyWheelResetTimer = setTimeout(() => {
    historyWheelOverscroll = 0;
  }, 450);
  if (historyWheelOverscroll >= 140) {
    historyWheelOverscroll = 0;
    void forceRefreshActiveConversation();
  }
}

const remoteSyncPhase = ref('');
const mainSyncPhase = ref('synced');
let mainSyncPulseTimer = null;
globalThis.__bobSetRemoteSyncPhase = phase => {
  remoteSyncPhase.value = phase || '';
};

const deviceSyncPhase = computed(() => {
  if (remoteConversation.value) {
    return remoteSyncPhase.value || (deviceOnline.value ? 'synced' : homeSyncPending.value ? 'checking' : 'offline');
  }
  if (saving.value || dispatchPending.value || activeExecution.value || mainSyncPhase.value === 'syncing') {
    return 'syncing';
  }
  if (loading.value || mainSyncPhase.value === 'checking' || (!deviceOnline.value && homeSyncPending.value)) {
    return 'checking';
  }
  if (homeFault.value || (devicePaired.value && !deviceOnline.value)) {
    return 'offline';
  }
  return 'synced';
});

async function forceRefreshActiveConversation() {
  if (remoteConversation.value && typeof globalThis.__bobForceRefreshDsh === 'function') {
    await globalThis.__bobForceRefreshDsh();
    return;
  }
  mainSyncPhase.value = 'checking';
  resetSyncBackoffAndReload();
  void ctx.loadModelHub?.();
}

const hasJarvisBackgroundWorker = computed(
  () =>
    Boolean(
      sessionId.value &&
        sessionId.value === assistantConversationId.value &&
        ctx.jarvisHome?.activeWorkerTasks?.value?.length > 0,
    ),
);
const executionBlocked = computed(() => {
  if (hasJarvisBackgroundWorker.value) {
    return Boolean(ctx.jarvisHome?.jarvisStreaming?.value);
  }
  return blocksNewExecution(executions.value);
});
const activeExecution = computed(() => {
  if (hasJarvisBackgroundWorker.value) {
    return null;
  }
  return executions.value.find(run => canCancelExecution(run));
});

const queuedMessages = ref([]);
const queuedPreview = computed(() => queuePreviewText(queuedMessages.value));
const queuePaused = ref(false);
const pendingSteerItem = ref(null);
let mainStoppedByUser = false;
let flushMainQueueAfterStop = false;
let steerDispatching = false;
let steerSafetyTimer = null;
let activeBusySessionId = null;

function clearSteerSafetyTimer() {
  if (steerSafetyTimer) {
    clearTimeout(steerSafetyTimer);
    steerSafetyTimer = null;
  }
}

function mainQueueStorageKey(sid = sessionId.value) {
  return sid ? `bob-main-queue:${sid}` : '';
}

function persistMainQueue(
  sid = sessionId.value,
  items = queuedMessages.value,
  paused = queuePaused.value,
) {
  const key = mainQueueStorageKey(sid);
  if (key) saveQueueState(key, { items, paused });
}

function restoreItemToSessionQueue(targetSid, item, originalIndex = 0) {
  if (!targetSid || !item) return;
  const cleanItem = {
    id: item.id,
    text: item.text,
    attachments: Array.isArray(item.attachments) ? item.attachments : [],
    createdAt: Number(item.createdAt) || Date.now(),
  };
  if (targetSid === sessionId.value) {
    queuedMessages.value = insertQueuedMessageAt(queuedMessages.value, cleanItem, originalIndex);
    queuePaused.value = queuedMessages.value.length > 0;
    persistMainQueue(targetSid, queuedMessages.value, queuePaused.value);
    return;
  }
  const key = mainQueueStorageKey(targetSid);
  if (!key) return;
  const existing = loadQueueState(key);
  const restored = insertQueuedMessageAt(existing.items, cleanItem, originalIndex);
  saveQueueState(key, { items: restored, paused: true });
}

function restoreBatchToSessionQueue(targetSid, failedItems) {
  if (!targetSid || !Array.isArray(failedItems) || failedItems.length === 0) return;
  if (targetSid === sessionId.value) {
    queuedMessages.value = prependQueuedMessages(queuedMessages.value, failedItems);
    queuePaused.value = queuedMessages.value.length > 0;
    persistMainQueue(targetSid, queuedMessages.value, queuePaused.value);
    return;
  }
  const key = mainQueueStorageKey(targetSid);
  if (!key) return;
  const existing = loadQueueState(key);
  const merged = prependQueuedMessages(existing.items, failedItems);
  saveQueueState(key, { items: merged, paused: true });
}

watch(
  sessionId,
  (sid, prevSid) => {
    clearSteerSafetyTimer();
    if (pendingSteerItem.value) {
      const orphan = pendingSteerItem.value;
      const targetSid = orphan.targetSessionId || orphan.sessionId || prevSid;
      if (targetSid && targetSid !== sid) {
        pendingSteerItem.value = null;
        restoreItemToSessionQueue(targetSid, orphan, orphan.originalIndex ?? 0);
      }
    }
    if (prevSid && prevSid !== sid && isMainTurnBusy.value && !activeBusySessionId) {
      activeBusySessionId = prevSid;
    }
    const loaded = sid ? loadQueueState(mainQueueStorageKey(sid)) : { items: [], paused: false };
    queuedMessages.value = loaded.items;
    queuePaused.value = loaded.paused && loaded.items.length > 0;
    mainStoppedByUser = false;
    flushMainQueueAfterStop = false;
    steerDispatching = false;
  },
  { immediate: true },
);

const isMainTurnBusy = computed(() =>
  Boolean(
    saving.value ||
      dispatchPending.value ||
      activeExecution.value ||
      ctx.jarvisHome?.jarvisStreaming?.value,
  ),
);

const canStopMainTurn = computed(() =>
  Boolean(
    activeExecution.value ||
      dispatchPending.value ||
      ctx.jarvisHome?.jarvisStreaming?.value,
  ),
);

const canSend = computed(
  () =>
    !!sessionId.value &&
    (!!draft.value.trim() ||
      !!ephemeralShareContext.value?.text ||
      composerAttachments.value.length > 0) &&
    !loading.value &&
    !composerAttachmentsUploading.value,
);

function resolveEffectiveTheme(value) {
  if (value === 'light' || value === 'dark') return value;
  return globalThis.matchMedia?.('(prefers-color-scheme: dark)')?.matches ? 'dark' : 'light';
}

function applyTheme(value) {
  if (value === 'light' || value === 'dark') {
    document.documentElement.dataset.theme = value;
  } else {
    delete document.documentElement.dataset.theme;
  }
  const effective = resolveEffectiveTheme(value);
  if (available && kernelBridge.systemBarAppearance) {
    void kernelBridge.systemBarAppearance(effective === 'light').catch(() => {});
  }
}

if (typeof globalThis.matchMedia === 'function') {
  const mq = globalThis.matchMedia('(prefers-color-scheme: dark)');
  mq?.addEventListener?.('change', () => {
    if (theme.value === 'system') applyTheme('system');
  });
}

watch(locale, value => {
  document.documentElement.lang = value;
  if (available && kernelBridge.savePreferences) {
    void kernelBridge.savePreferences({ locale: value }).catch(() => {});
  }
});

watch(theme, value => {
  applyTheme(value);
  if (available && kernelBridge.savePreferences) {
    void kernelBridge.savePreferences({ theme: value }).catch(() => {});
  }
});

async function switchSidebarMode(mode) {
  sidebarGroupMode.value = mode;
  try { localStorage.setItem('bob-sidebar-mode', mode); } catch {}
  if (available && kernelBridge.savePreferences && (mode === 'project' || mode === 'device')) {
    await kernelBridge.savePreferences({ sidebarGroupMode: mode }).catch(() => {});
  }
}

let pendingOrganizeRequest = false;

async function organizeSessionsViaAgent() {
  await openAssistant();
  const promptText = t('smartGroupAgentPrompt');
  draft.value = promptText;
  controller.setDraft(promptText);
  pendingOrganizeRequest = true;
  try {
    await send();
  } finally {
    pendingOrganizeRequest = false;
  }
}

const controller = createSendController({
  bridge: kernelBridge,
  createIntent: (content, sentRevision) => ({
    request_id: crypto.randomUUID(),
    message_id: crypto.randomUUID(),
    session_id: sessionId.value,
    content,
    expected_draft_revision: sentRevision,
  }),
  onAccepted: () => {},
});

let draftMutationEpoch = 0;

function persistConversationDraftSnapshot(convId, text) {
  if (!convId) return;
  const item = catalog.value?.conversations?.find(c => c.id === convId);
  if (item) {
    item.view_state = { ...(item.view_state || {}), draft: text };
  }
  if (available && kernelBridge.saveViewState) {
    void kernelBridge
      .saveViewState({ conversationId: convId, draft: text, markRead: false })
      .catch(() => {});
  }
}

function scheduleDraftSave(convId, text) {
  if (newConversationPending.value) { clientState.blankDraft = text; saveClientState(clientState); return; }
  if (!available || !convId || !kernelBridge.saveViewState) return;
  if (draftSaveTimer) clearTimeout(draftSaveTimer);
  draftSaveTimer = setTimeout(() => {
    draftSaveTimer = null;
    void kernelBridge
      .saveViewState({ conversationId: convId, draft: text, markRead: false })
      .catch(() => {});
  }, 180);
}

function setComposerDraft(next, { persist = false, focus = true } = {}) {
  const text = String(next ?? '');
  if (draftSaveTimer) {
    clearTimeout(draftSaveTimer);
    draftSaveTimer = null;
  }
  draftMutationEpoch += 1;
  draft.value = text;
  controller.setDraft(text);
  if (persist) {
    if (newConversationPending.value) {
      clientState.blankDraft = text;
      saveClientState(clientState);
    } else if (sessionId.value) {
      persistConversationDraftSnapshot(sessionId.value, text);
    }
  }
  if (focus) {
    void nextTick().then(() => input.value?.focus());
  }
}

async function captureQuickTodoFromComposer(preClassified = null) {
  const raw = String(draft.value || '');
  if (
    !raw.trim() ||
    !sessionId.value ||
    sessionId.value !== assistantConversationId.value ||
    composerAttachments.value.length
  ) {
    return { ok: false, error: 'INVALID_STATE' };
  }
  if (ctx.quickTodoBusy?.value) {
    return { ok: false, error: 'BUSY' };
  }
  const sourceSessionId = sessionId.value;
  const sourceEpoch = draftMutationEpoch;
  const sourceNewPending = newConversationPending.value;
  const res = preClassified
    ? await ctx.captureUniversalDrop?.(raw, preClassified)
    : await ctx.captureQuickTodo?.(raw);
  if (res?.ok) {
    fault.value = null;
    if (sessionId.value === sourceSessionId && draftMutationEpoch === sourceEpoch) {
      setComposerDraft('', { persist: true, focus: false });
    } else if (sessionId.value !== sourceSessionId && !sourceNewPending) {
      persistConversationDraftSnapshot(sourceSessionId, '');
    }
    return res;
  }
  fault.value = 'ux1QuickTodoFailed';
  return res || { ok: false, error: 'SCHEDULE_CREATE_FAILED' };
}

async function sendQuickCaptureAsChat() {
  const restored = await ctx.undoQuickTodo?.();
  if (!restored) return false;
  await send({ directText: restored });
  return true;
}

async function undoQuickTodoFromComposer() {
  if (!sessionId.value || sessionId.value !== assistantConversationId.value || remoteConversation.value) {
    return false;
  }
  const restored = await ctx.undoQuickTodo?.();
  if (!restored) {
    fault.value = 'ux1QuickTodoFailed';
    return false;
  }
  if (!sessionId.value || sessionId.value !== assistantConversationId.value || remoteConversation.value) {
    return true;
  }
  const current = String(draft.value || '');
  const nextText = current.trim() ? `${current.trimEnd()}\n${restored}` : restored;
  setComposerDraft(nextText, { persist: true, focus: true });
  return true;
}

function updateDraft(event) {
  draftMutationEpoch += 1;
  draft.value = event.target.value;
  controller.setDraft(draft.value);
  if (sessionId.value) {
    void controller.prewarm();
    scheduleDraftSave(sessionId.value, draft.value);
  }
}

function focusComposer() {
  if (sessionId.value) void controller.prewarm();
}

function onHistoryScroll() {
  if (newConversationPending.value || !available || !sessionId.value || !historyRegion.value || !kernelBridge.saveViewState) return;
  const offset = Math.max(0, Math.round(historyRegion.value.scrollTop));
  const convId = sessionId.value;
  if (scrollSaveTimer) clearTimeout(scrollSaveTimer);
  scrollSaveTimer = setTimeout(() => {
    void kernelBridge
      .saveViewState({ conversationId: convId, scrollOffset: offset, markRead: false })
      .catch(() => {});
  }, 220);
}

function nearBottom() {
  const region = historyRegion.value;
  return !region || region.scrollHeight - region.scrollTop - region.clientHeight < 48;
}

function applyCatalogPreferences(snap) {
  if (!snap) return;
  if (JSON.stringify(catalog.value) !== JSON.stringify(snap)) catalog.value = snap;
  let localMode = null;
  try { localMode = localStorage.getItem('bob-sidebar-mode'); } catch {}
  if (localMode === 'smart' || localMode === 'recent') {
    sidebarGroupMode.value = localMode;
  } else if (snap.preferences?.sidebar_group_mode) {
    sidebarGroupMode.value = snap.preferences.sidebar_group_mode;
  }
  if (snap.preferences?.locale === 'zh-CN' || snap.preferences?.locale === 'en-US') {
    locale.value = snap.preferences.locale;
  }
  if (snap.preferences?.theme) {
    theme.value = snap.preferences.theme;
    applyTheme(theme.value);
  }
}

let syncFailureStreak = 0;
let nextAllowedSyncAt = 0;
let activeHomeSyncs = 0;

const reload = singleFlight(async () => {
  if (!sessionId.value || disposed) return;
  const loadingSession = sessionId.value;
  const prevMsgCount = messages.value.length;
  mainSyncPhase.value = 'checking';
  void refreshAssistantResults();
  if (Date.now() >= nextAllowedSyncAt) {
    activeHomeSyncs += 1;
    homeSyncPending.value = true;
    void kernelBridge
      .syncHome()
      .then(async status => {
        if (disposed) return;
        const isReachablePayload = Boolean(status && typeof status === 'object' && status.reachable === true);
        if (status !== 'sync_in_progress') {
          syncFailureStreak = 0;
          nextAllowedSyncAt = 0;
          homeFault.value = false;
          if (status === 'sync_checked' || isReachablePayload) {
            homeReachable.value = true;
          } else if (status === 'provider_unconfigured' && !hasRemoteSyncTarget.value && readiness.value) {
            homeReachable.value = true;
          }
          if (status === 'sync_checked') {
            directorySyncRevision.value += 1;
            void ctx.loadModelHub();
            void ctx.loadPersonalOps();
            if (activeDrawer.value === 'inbox') void ctx.inbox?.loadInbox();
            const snap = await kernelBridge.catalog().catch(() => null);
            if (snap && !disposed) applyCatalogPreferences(snap);
          }
        }
      })
      .catch(() => {
        syncFailureStreak += 1;
        const backoffMs = Math.min(60000, 3000 * Math.pow(2, syncFailureStreak - 1));
        nextAllowedSyncAt = Date.now() + backoffMs;
        homeFault.value = true;
      })
      .finally(() => {
        activeHomeSyncs = Math.max(0, activeHomeSyncs - 1);
        if (activeHomeSyncs === 0) homeSyncPending.value = false;
      });
  }
  const tasks = [
    newConversationPending.value ? Promise.resolve([]) : kernelBridge.history(loadingSession),
    kernelBridge.readiness(),
    newConversationPending.value ? Promise.resolve([]) : kernelBridge.executions(loadingSession),
    kernelBridge.catalog ? kernelBridge.catalog() : Promise.resolve(null),
    kernelBridge.pairingStatus ? kernelBridge.pairingStatus() : Promise.resolve(null),
  ];
  const results = await Promise.allSettled(tasks);
  if (disposed || loadingSession !== sessionId.value) return;
  const follow = nearBottom();
  if (results[0].status === 'fulfilled') {
    const stored = results[0].value;
    for (const message of stored) locallyAccepted.delete(message.id);
    messages.value = [...stored, ...locallyAccepted.values()];
    fault.value = null;
  } else {
    fault.value = 'historyFailed';
  }
  if (results[1].status === 'fulfilled') {
    readiness.value = results[1].value;
    if (browserClient || !hasRemoteSyncTarget.value) homeReachable.value = true;
  }
  else {
    readiness.value = null;
    homeReachable.value = false;
    fault.value ||= 'statusFailed';
  }
  if (results[2].status === 'fulfilled') {
    executions.value = results[2].value;
    if (
      unconfirmedRequest &&
      executions.value.some(run => run.request_id === unconfirmedRequest)
    ) {
      unconfirmedRequest = null;
      executionFault.value = null;
    }
  } else {
    fault.value ||= 'executionReadFailed';
  }
  if (results[3].status === 'fulfilled' && results[3].value) {
    applyCatalogPreferences(results[3].value);
  }
  if (results[4]?.status === 'fulfilled' && results[4].value) {
    pairingStatusState.value = results[4].value;
  }
  if (fault.value || homeFault.value) {
    mainSyncPhase.value = 'offline';
  } else if (messages.value.length > prevMsgCount && prevMsgCount > 0) {
    mainSyncPhase.value = 'syncing';
    if (mainSyncPulseTimer) clearTimeout(mainSyncPulseTimer);
    mainSyncPulseTimer = setTimeout(() => {
      mainSyncPhase.value = 'synced';
    }, 700);
  } else {
    mainSyncPhase.value = 'synced';
  }
  await nextTick();
  if (follow && historyRegion.value) {
    historyRegion.value.scrollTop = historyRegion.value.scrollHeight;
  }
});

async function flushCurrentViewState() {
  if (newConversationPending.value || !available || !sessionId.value || !kernelBridge.saveViewState) return;
  if (draftSaveTimer) {
    clearTimeout(draftSaveTimer);
    draftSaveTimer = null;
  }
  const offset = historyRegion.value ? Math.max(0, Math.round(historyRegion.value.scrollTop)) : 0;
  await kernelBridge
    .saveViewState({
      conversationId: sessionId.value,
      draft: draft.value,
      scrollOffset: offset,
      markRead: true,
    })
    .catch(() => {});
}

async function openAssistant() {
  projectDetailModalId.value = null;
  navigationOpen.value = false;
  settingsOpen.value = false;
  activeDrawer.value = 'chat';
  if (remoteConversation.value) clearEphemeralShareContext();
  remoteConversation.value = null;
  try { localStorage.removeItem('bob-active-remote'); } catch {}
  if (assistantConversationId.value) {
    await selectConversation(assistantConversationId.value);
    return;
  }
  try {
    const entry = await kernelBridge.assistantConversation();
    assistantConversationId.value = entry.conversation_id;
    await selectConversation(entry.conversation_id);
  } catch { fault.value = 'startupFailed'; }
}

async function selectConversation(targetId, { replacingDeleted = false } = {}) {
  projectDetailModalId.value = null;
  const keepRemote = replacingDeleted && remoteConversation.value;
  if (!keepRemote) {
    remoteConversation.value = null;
    try { localStorage.removeItem('bob-active-remote'); } catch {}
    activeDrawer.value = 'chat';
    settingsOpen.value = false;
    navigationOpen.value = false;
  }
  if (!targetId) return;
  if (targetId === sessionId.value) {
    return;
  }
  clearEphemeralShareContext();
  if (replacingDeleted) {
    clearTimeout(draftSaveTimer);
    clearTimeout(scrollSaveTimer);
  } else {
    void flushCurrentViewState();
  }
  const prevSessionId = sessionId.value;
  const prevMessages = messages.value;
  const prevExecutions = executions.value;
  const prevSelected = clientState.selectedConversation;
  const prevNewPending = newConversationPending.value;
  locallyAccepted.clear();
  messages.value = [];
  executions.value = [];
  sessionId.value = targetId;
  newConversationPending.value = false;
  clientState.selectedConversation = targetId;
  saveClientState(clientState);
  if (available && kernelBridge.selectConversation) {
    let bridgeFailed = false;
    const snap = await kernelBridge.selectConversation(targetId).catch(() => {
      bridgeFailed = true;
      return null;
    });
    if (bridgeFailed) {
      sessionId.value = prevSessionId;
      messages.value = prevMessages;
      executions.value = prevExecutions;
      newConversationPending.value = prevNewPending;
      clientState.selectedConversation = prevSelected;
      saveClientState(clientState);
      fault.value = 'startupFailed';
      return false;
    }
    if (snap) applyCatalogPreferences(snap);
  }
  const targetItem = catalog.value?.conversations?.find(c => c.id === targetId);
  const restoredDraft = targetItem?.view_state?.draft ?? '';
  const restoredRev = targetItem?.view_state?.draft_revision ?? 0;

  draftMutationEpoch += 1;
  draft.value = restoredDraft;
  controller.loadDraft(restoredDraft, restoredRev);
  if (!keepRemote) navigationOpen.value = false;
  await reload();
  await nextTick();
  if (historyRegion.value) historyRegion.value.scrollTop = historyRegion.value.scrollHeight;
  return true;
}

async function deleteLocalConversation(id) {
  const snapshot = await kernelBridge.deleteConversation(id);
  applyCatalogPreferences(snapshot);
  if (sessionId.value === id) {
    await selectConversation(assistantConversationId.value || snapshot.selected_conversation_id, { replacingDeleted: true });
  }
}

async function renameLocalConversation(id, title) {
  const clean = String(title || '').trim();
  if (!id || !clean) throw new Error('CONVERSATION_RENAME_FAILED');
  const snapshot = await kernelBridge.renameConversation(id, clean);
  applyCatalogPreferences(snapshot);
  directorySyncRevision.value += 1;
  return snapshot;
}

async function moveLocalConversation(id, projectId) {
  if (!id || !available || !kernelBridge.moveConversation) {
    return { ok: false, error: 'UNAVAILABLE' };
  }
  try {
    const snapshot = await kernelBridge.moveConversation(id, projectId || null);
    if (!snapshot) {
      return { ok: false, error: 'CONVERSATION_MOVE_FAILED' };
    }
    applyCatalogPreferences(snapshot);
    directorySyncRevision.value += 1;
    return { ok: true, snapshot };
  } catch {
    return { ok: false, error: 'CONVERSATION_MOVE_FAILED' };
  }
}

function projectCatalogVersion(projectId) {
  const proj = (catalog.value?.projects || []).find(p => p && p.id === projectId);
  return typeof proj?.version === 'number' ? proj.version : null;
}

function projectLifecycleBridge() {
  return dshSetupBridge(pairedCreationOwner.value);
}

async function renameProject(projectId, title) {
  const clean = String(title || '').trim();
  const bridge = projectLifecycleBridge();
  if (!projectId || !clean || !available || typeof bridge.renameProject !== 'function') {
    throw Error('PROJECT_RENAME_FAILED');
  }
  const snapshot = await bridge.renameProject(projectId, clean, projectCatalogVersion(projectId));
  if (!snapshot) throw Error('PROJECT_RENAME_FAILED');
  if (!pairedCreationOwner.value) applyCatalogPreferences(snapshot);
  else void reload();
  directorySyncRevision.value += 1;
  return snapshot;
}

async function archiveProject(projectId, archived = true) {
  const bridge = projectLifecycleBridge();
  if (!projectId || !available || typeof bridge.archiveProject !== 'function') {
    throw Error('PROJECT_ARCHIVE_FAILED');
  }
  const snapshot = await bridge.archiveProject(projectId, archived, projectCatalogVersion(projectId));
  if (!snapshot) throw Error('PROJECT_ARCHIVE_FAILED');
  if (!pairedCreationOwner.value) applyCatalogPreferences(snapshot);
  else void reload();
  directorySyncRevision.value += 1;
  return snapshot;
}

async function deleteProject(projectId) {
  const bridge = projectLifecycleBridge();
  if (!projectId || !available || typeof bridge.deleteProject !== 'function') {
    throw Error('PROJECT_DELETE_FAILED');
  }
  const snapshot = await bridge.deleteProject(projectId, projectCatalogVersion(projectId));
  if (!snapshot) throw Error('PROJECT_DELETE_FAILED');
  if (!pairedCreationOwner.value) applyCatalogPreferences(snapshot);
  else void reload();
  directorySyncRevision.value += 1;
  return snapshot;
}

async function mergeProjects(sourceProjectId, targetProjectId) {
  const bridge = projectLifecycleBridge();
  if (!sourceProjectId || !targetProjectId || sourceProjectId === targetProjectId || !available || typeof bridge.mergeProjects !== 'function') {
    throw Error('PROJECT_MERGE_FAILED');
  }
  const snapshot = await bridge.mergeProjects(
    sourceProjectId,
    targetProjectId,
    projectCatalogVersion(sourceProjectId),
    projectCatalogVersion(targetProjectId),
  );
  if (!snapshot) throw Error('PROJECT_MERGE_FAILED');
  if (!pairedCreationOwner.value) applyCatalogPreferences(snapshot);
  else void reload();
  directorySyncRevision.value += 1;
  return snapshot;
}

async function listArchivedProjects() {
  const bridge = projectLifecycleBridge();
  if (!available || typeof bridge.archivedProjects !== 'function') return [];
  try {
    const res = await bridge.archivedProjects();
    return Array.isArray(res?.projects) ? res.projects : [];
  } catch {
    return [];
  }
}

function beginCreateItem(kind, projectId) {
  if (creationBusy.value) return;
  let saved;
  try {
    saved = JSON.parse(localStorage.getItem(creationJournalKey) || 'null');
  } catch {}
  remoteCreation.value = saved || null;
  creatingKind.value = saved?.kind || kind;
  creatingForProjectId.value = saved?.projectId ?? projectId;
  newItemTitle.value = saved?.title || '';
  firstSessionMessage.value = saved?.text || '';
  nativeSetupReply.value = '';
  creationNodeLoading.value = false;
  creationLoading.value = false;
  creationError.value = saved ? 'createRemoteRetry' : '';
  creationErrorDetail.value = '';
  showUnavailableTools.value = false;
  workspaceRead++;
  navigationOpen.value = false;

  if (saved) {
    creationMode.value = saved.harness || 'dsh';
    creationConnectionId.value = saved.connectionId || '';
    creationDeviceId.value = saved.connectionId ? nodeCreationKey(saved.connectionId) : 'local';
    creationWorkspace.value = saved.workspace || '';
    creationWorkspaces.value = saved.workspace ? [saved.workspace] : [];
    creationModel.value = saved.model || '';
    creationEffort.value = saved.effort || '';
    creationApprovalMode.value = saved.approvalMode || 'full_auto';
    return;
  }

  creationNodeSessionsCache.value = {};
  creationWorkspaces.value = [];
  creationWorkspace.value = '';
  creationWorkspaceManual.value = false;
  creationStartFirstSession.value = true;
  const prefs = kind === 'conversation' ? loadSavedCreatePrefs() : null;
  const savedDevice = String(prefs?.deviceId || '');
  const savedConn = parseNodeConnectionId(savedDevice);
  const matchingNode = savedConn
    ? creationNodes.value.find(n => n.id === savedConn)
    : (remoteCreationEnabled.value && creationNodes.value.length === 1 ? creationNodes.value[0] : null);

  if (matchingNode) {
    const devKey = nodeCreationKey(matchingNode);
    creationMode.value = typeof prefs?.mode === 'string' && Object.hasOwn(remoteHarnesses, prefs.mode) ? prefs.mode : '';
    creationModel.value = typeof prefs?.model === 'string' ? prefs.model : '';
    creationEffort.value = typeof prefs?.effort === 'string' ? prefs.effort : '';
    creationApprovalMode.value = typeof prefs?.approvalMode === 'string' && prefs.approvalMode ? prefs.approvalMode : 'full_auto';
    void selectCreationDevice(devKey, false);
    if (kind === 'conversation' && projectId) {
      void applyProjectRouteHintForCreation(projectId);
    }
    return;
  }

  if (kind === 'conversation' && savedDevice === 'local') {
    creationMode.value = 'local';
    creationConnectionId.value = '';
    creationDeviceId.value = 'local';
  } else {
    creationMode.value = kind === 'project' ? 'none' : 'local';
    creationConnectionId.value = '';
    creationDeviceId.value = kind === 'project' ? 'none' : 'local';
  }
  creationModel.value = typeof prefs?.model === 'string' ? prefs.model : '';
  creationEffort.value = typeof prefs?.effort === 'string' ? prefs.effort : '';
  creationApprovalMode.value = typeof prefs?.approvalMode === 'string' && prefs.approvalMode ? prefs.approvalMode : 'full_auto';
  if (kind === 'conversation' && projectId) {
    void applyProjectRouteHintForCreation(projectId);
  }
}

function unlockRemoteCreation() {
  if (creationBusy.value) return;
  clearTimeout(nativeSetupTimer);
  remoteCreation.value = null;
  creationError.value = '';
  creationErrorDetail.value = '';
  try {
    localStorage.removeItem(creationJournalKey);
  } catch {}
}

function loadProjectWorkspaceHint(projectId) {
  if (!projectId || typeof localStorage === 'undefined') return null;
  try {
    const raw = localStorage.getItem(`bob.projectWorkspaceHint:${projectId}`);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function saveProjectWorkspaceHint(projectId, connectionId, workspace) {
  if (!projectId || !workspace || typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(
      `bob.projectWorkspaceHint:${projectId}`,
      JSON.stringify({ connectionId: connectionId || '', workspace }),
    );
  } catch {}
}

let projectRouteLookupSeq = 0;
async function applyProjectRouteHintForCreation(projectId) {
  if (!projectId || !remoteCreationEnabled.value || creationBusy.value || remoteCreation.value) return;
  const savedHint = loadProjectWorkspaceHint(projectId);
  const bridge = dshSetupBridge(pairedCreationOwner.value);
  const seq = ++projectRouteLookupSeq;
  try {
    let targetConnId = savedHint?.connectionId || '';
    let targetHarness = '';
    if (typeof bridge?.projectLinks === 'function') {
      const data = await bridge.projectLinks();
      if (seq !== projectRouteLookupSeq) return;
      const links = Array.isArray(data?.links) ? data.links : [];
      const matched = links.find(l => l && l.project_id === projectId && l.connection_id);
      if (matched) {
        targetConnId = matched.connection_id;
        targetHarness = Object.hasOwn(remoteHarnesses, matched.harness) ? matched.harness : '';
      }
    }
    if (creatingKind.value !== 'conversation' || creatingForProjectId.value !== projectId || creationBusy.value || remoteCreation.value) {
      return;
    }
    if (!targetConnId) return;
    const node = creationNodes.value.find(
      n => n.id === targetConnId || (targetConnId === 'local' && (n.isLocal || n.remark === 'web_host')),
    );
    if (!node) return;
    const targetDevKey = nodeCreationKey(node);
    if (creationDeviceId.value !== targetDevKey) {
      if (targetHarness) creationMode.value = targetHarness;
      await selectCreationDevice(targetDevKey, false);
      if (targetHarness && creationNodeSessionsCache.value[node.id]?.tools?.some(t => t.id === targetHarness && t.installed && t.can_create)) {
        selectCreationTool(targetHarness);
      }
    } else if (targetHarness && creationMode.value !== targetHarness) {
      if (creationNodeSessionsCache.value[node.id]?.tools?.some(t => t.id === targetHarness && t.installed && t.can_create)) {
        selectCreationTool(targetHarness);
      }
    }
    if (savedHint?.workspace && !creationWorkspaceManual.value) {
      creationWorkspace.value = savedHint.workspace;
    }
  } catch {}
}

function switchCreateKind(nextKind) {
  if (creationBusy.value || remoteCreation.value || creationModeKind.value === 'fork') return;
  if (nextKind !== 'conversation' && nextKind !== 'project') return;
  if (creatingKind.value === nextKind) return;
  creatingKind.value = nextKind;
  creationError.value = '';
  creationErrorDetail.value = '';
  creationWorkspaceManual.value = false;
  if (nextKind === 'project') {
    creatingForProjectId.value = null;
    creationStartFirstSession.value = true;
    if (creationDeviceId.value === 'local') {
      creationDeviceId.value = 'none';
      creationMode.value = 'none';
      creationConnectionId.value = '';
    } else if (Object.hasOwn(remoteHarnesses, creationMode.value)) {
      creationWorkspace.value = suggestProjectSlug(newItemTitle.value);
    }
  } else {
    if (creationDeviceId.value === 'none') {
      creationDeviceId.value = 'local';
      creationMode.value = 'local';
      creationConnectionId.value = '';
    } else if (Object.hasOwn(remoteHarnesses, creationMode.value)) {
      creationWorkspace.value = chooseBestWorkspaceForSelection(creationWorkspaces.value);
    }
  }
}

function suggestProjectSlug(title) {
  const ascii = String(title || '')
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, '-')
    .replace(/^[-.]+|[-.]+$/g, '')
    .slice(0, 48);
  if (ascii.length >= 2) return ascii;
  const now = new Date();
  const stamp = `${now.getFullYear()}${String(now.getMonth() + 1).padStart(2, '0')}${String(now.getDate()).padStart(2, '0')}-${String(now.getHours()).padStart(2, '0')}${String(now.getMinutes()).padStart(2, '0')}`;
  return ascii ? `proj-${ascii}-${stamp}` : `project-${stamp}`;
}

function workspaceBasename(rawPath) {
  const clean = String(rawPath || '').trim().replace(/[\\/]+$/, '');
  if (!clean) return '';
  return (clean.split(/[\\/]/).filter(Boolean).pop() || '').toLowerCase();
}

function chooseBestWorkspaceForSelection(workspaces) {
  if (creatingKind.value === 'project') {
    return suggestProjectSlug(newItemTitle.value);
  }
  const list = Array.isArray(workspaces) ? workspaces : [];
  if (typeof catalog !== 'undefined' && creatingForProjectId.value) {
    const savedHint = loadProjectWorkspaceHint(creatingForProjectId.value);
    if (savedHint?.workspace && (!savedHint.connectionId || savedHint.connectionId === creationConnectionId.value)) {
      return savedHint.workspace;
    }
    const project = (catalog.value?.projects || []).find(item => item.id === creatingForProjectId.value);
    const hint = String(project?.workspace || '').trim();
    if (hint && list.includes(hint)) return hint;
    const title = String(project?.title || '').trim();
    const slug = title ? suggestProjectSlug(title) : '';
    const candidates = new Set([slug.toLowerCase(), title.toLowerCase()].filter(Boolean));
    if (candidates.size > 0) {
      const basenameMatch = list.find(ws => candidates.has(workspaceBasename(ws)));
      if (basenameMatch) return basenameMatch;
    }
    // Never silently steal an unrelated project's workspace (e.g. list[0]).
    // Fall back to this project's own slug so the node bootstraps its dedicated folder, or empty if untitled.
    return slug;
  }
  return '';
}

function syncCreationWorkspaceForProject() {
  if (
    creatingKind.value !== 'conversation' ||
    creationModeKind.value === 'fork' ||
    creationBusy.value ||
    remoteCreation.value ||
    !Object.hasOwn(remoteHarnesses, creationMode.value)
  ) {
    return;
  }
  creationWorkspaceManual.value = false;
  creationWorkspace.value = chooseBestWorkspaceForSelection(creationWorkspaces.value);
}

if (typeof watch === 'function') {
  watch(creatingForProjectId, (pid) => {
    syncCreationWorkspaceForProject();
    if (creatingKind.value === 'conversation' && pid && creationModeKind.value !== 'fork') {
      void applyProjectRouteHintForCreation(pid);
    }
  });
}

async function selectCreationDevice(deviceId, forceRefresh = false, options = {}) {
  if (creationBusy.value || remoteCreation.value) return;
  const preservePrefill = Boolean(options?.preservePrefill);
  const prefillMode = preservePrefill ? creationMode.value : '';
  const prefillWs = preservePrefill ? creationWorkspace.value : '';
  const prefillModel = preservePrefill ? creationModel.value : '';
  const prefillEffort = preservePrefill ? creationEffort.value : '';
  clearTimeout(inventoryTimer);
  creationDeviceId.value = deviceId;
  creationError.value = '';
  if (!preservePrefill) {
    creationWorkspace.value = '';
    creationWorkspaces.value = [];
    creationWorkspaceManual.value = false;
  }
  nativeSetupReply.value = '';
  if (deviceId === 'none' || deviceId === 'local') {
    creationMode.value = deviceId;
    creationConnectionId.value = '';
    creationNodeLoading.value = false;
    creationLoading.value = false;
    return;
  }
  const connectionId = parseNodeConnectionId(deviceId);
  if (!connectionId) {
    creationMode.value = '';
    creationConnectionId.value = '';
    creationNodeLoading.value = false;
    creationLoading.value = false;
    return;
  }
  creationConnectionId.value = connectionId;
  creationLoading.value = false;
  creationNodeLoading.value = true;
  const read = ++workspaceRead;
  try {
    let rows = creationNodeSessionsCache.value[connectionId];
    { // Read the node-owned snapshot, never rescan history from the UI.
      rows = await dshSetupBridge(pairedCreationOwner.value).dshInventory(connectionId,forceRefresh);
      if (read !== workspaceRead) return;
      if (!Array.isArray(rows?.tools)) throw Error('DSH_DIRECTORY_INVALID');
      creationNodeSessionsCache.value = {
        ...creationNodeSessionsCache.value,
        [connectionId]: rows,
      };
    }
    const cached = creationNodeSessionsCache.value[connectionId] || [];
    const usableTools = creationToolOrder.filter(tool => cached.tools?.some(item=>item.id===tool && item.installed===true && item.can_create===true));
    if(cached.refreshing)inventoryTimer=setTimeout(()=>pollCreationInventory(connectionId,deviceId),2000);
    if (usableTools.includes(creationMode.value)) {
      selectCreationTool(creationMode.value);
    } else if (usableTools.length) {
      selectCreationTool(usableTools[0]);
    } else {
      creationMode.value = '';
      creationError.value = cached.refreshing ? '' : 'createNoToolsOnDevice';
    }
    if (preservePrefill) {
      if (prefillMode && (!usableTools.length || usableTools.includes(prefillMode))) creationMode.value = prefillMode;
      if (prefillWs) {
        creationWorkspace.value = prefillWs;
        if (!creationWorkspaces.value.includes(prefillWs)) {
          creationWorkspaces.value = [prefillWs, ...creationWorkspaces.value];
        }
      }
      if (prefillModel) creationModel.value = prefillModel;
      if (prefillEffort) creationEffort.value = prefillEffort;
    }
  } catch {
    if (read === workspaceRead) {
      creationMode.value = '';
      creationError.value = 'createNodeUnavailable';
    }
  } finally {
    if (read === workspaceRead) creationNodeLoading.value = false;
  }
}

function selectCreationTool(toolId) {
  if (creationBusy.value || remoteCreation.value) return;
  creationError.value = '';
  creationErrorDetail.value = '';
  if (creationMode.value && creationMode.value !== toolId) {
    creationModel.value = '';
    creationEffort.value = '';
  }
  creationMode.value = toolId;
  if (toolId === 'none' || toolId === 'local') {
    creationDeviceId.value = toolId;
    creationConnectionId.value = '';
    creationWorkspaces.value = [];
    creationWorkspace.value = '';
    return;
  }
  const rows = creationNodeSessionsCache.value[creationConnectionId.value];
  if (!rows) {
    void loadCreationWorkspaces();
    return;
  }
  const workspaces = workspacesForNodeTool(rows, toolId);
  creationWorkspaces.value = workspaces;
  if (!creationWorkspaceManual.value || !creationWorkspace.value.trim()) {
    creationWorkspace.value = chooseBestWorkspaceForSelection(workspaces);
  }

}

function startCreateProject() {
  creationModeKind.value = 'standard';
  creationProgressStatus.value = '';
  creationBackground.value = false;
  beginCreateItem('project', null);
}

function startCreateConversation(projectId = null) {
  creationModeKind.value = 'standard';
  creationProgressStatus.value = '';
  creationBackground.value = false;
  beginCreateItem('conversation', projectId);
}

function expandForkToFullForm() {
  creationModeKind.value = 'standard';
}

function minimizeCreationToBackground() {
  creatingKind.value = null;
  creationBackground.value = true;
}

function reopenBackgroundCreation() {
  creatingKind.value = 'conversation';
  creationBackground.value = false;
}

function startHandoffConversation({
  nodeId = '',
  harness = 'codex',
  workspace = '',
  projectId = null,
  title = '',
  prompt = '',
  model = '',
  effort = '',
  approvalMode = '',
} = {}) {
  if (creationBusy.value) return;
  clearTimeout(nativeSetupTimer);
  clearTimeout(inventoryTimer);
  workspaceRead++;
  remoteCreation.value = null;
  creationModeKind.value = 'fork';
  creationProgressStatus.value = '';
  creationBackground.value = false;
  creationError.value = '';
  creationErrorDetail.value = '';
  nativeSetupReply.value = '';
  showUnavailableTools.value = false;
  navigationOpen.value = false;
  creatingKind.value = 'conversation';
  creatingForProjectId.value = projectId ?? null;
  newItemTitle.value = String(title || '').trim();
  firstSessionMessage.value = String(prompt || '').trim();
  creationMode.value = String(harness || 'codex');
  creationModel.value = String(model || '');
  creationEffort.value = String(effort || '');
  creationApprovalMode.value = String(approvalMode || 'workspace_auto');
  const cleanWs = String(workspace || '').trim();
  creationWorkspace.value = cleanWs;
  creationWorkspaces.value = cleanWs ? [cleanWs] : [];
  if (nodeId) {
    const devKey = nodeCreationKey(nodeId);
    creationConnectionId.value = String(nodeId);
    creationDeviceId.value = devKey;
    void selectCreationDevice(devKey, false, { preservePrefill: true });
  } else {
    creationConnectionId.value = '';
    creationDeviceId.value = 'local';
  }
}

function cancelCreateItem() {
  if (creationBusy.value) return;
  if (creationProgressStatus.value && remoteCreation.value) {
    minimizeCreationToBackground();
    return;
  }
  clearTimeout(nativeSetupTimer);
  clearTimeout(inventoryTimer);
  workspaceRead++;
  creationModeKind.value = 'standard';
  creationProgressStatus.value = '';
  creationBackground.value = false;
  creatingKind.value = null;
}

async function resolveAndGrantCreationWorkspace(bridge, nodeId, rawWorkspace, resolvedTitle) {
  const wsInput = String(rawWorkspace || '').trim();
  if (!wsInput) {
    creationError.value = 'createWorkspaceRequired';
    return '';
  }
  if (!isAbsoluteWorkspacePath(wsInput)) {
    const booted = await bridge.nodeBootstrapWorkspace({
      connectionId: nodeId,
      slug: wsInput,
      title: resolvedTitle || wsInput,
    });
    const resolved = String(booted?.path || '').trim();
    if (!resolved) throw Error('BOOTSTRAP_PATH_UNRESOLVED');
    creationWorkspace.value = resolved;
    return resolved;
  }
  try {
    await bridge.dshWorkspaceGrant(nodeId, wsInput);
    return wsInput;
  } catch (err) {
    const msg = String(err?.message || err || '');
    if (!msg.includes('HOST_DIR_NOT_FOUND')) throw err;
    const parts = splitParentAndSlug(wsInput);
    if (!parts) throw err;
    const booted = await bridge.nodeBootstrapWorkspace({
      connectionId: nodeId,
      slug: parts.slug,
      parentDir: parts.parentDir,
      title: resolvedTitle || parts.slug,
    });
    const resolved = String(booted?.path || '').trim();
    if (!resolved) throw Error('BOOTSTRAP_PATH_UNRESOLVED');
    creationWorkspace.value = resolved;
    return resolved;
  }
}

async function submitRemoteCreation(title, checking) {
  const harness = creationMode.value;
  const isDsh = harness === 'dsh';
  const workspaceOnlyProject = !checking && creatingKind.value === 'project' && !creationStartFirstSession.value;
  const text = firstSessionMessage.value;
  if (!workspaceOnlyProject && !isDsh && (!text.trim() || new TextEncoder().encode(text).length > 32000)) {
    creationError.value = 'createFirstMessageRequired';
    return;
  }
  const node = creationNode.value;
  const rawWs = creationWorkspace.value.trim();
  if (!node) {
    creationError.value = 'createNodeUnavailable';
    return;
  }
  if (!rawWs) {
    creationError.value = 'createWorkspaceRequired';
    return;
  }
  const owner = pairedCreationOwner.value;
  if (!remoteCreationEnabled.value) {
    creationError.value = 'createProjectLinkUnavailable';
    return;
  }
  const bridge = dshSetupBridge(owner);
  if (workspaceOnlyProject) {
    const resolvedWs = await resolveAndGrantCreationWorkspace(bridge, node.id, rawWs, title);
    if (!resolvedWs) return;
    const existingSnap = await bridge.catalog().catch(() => null);
    const existingProj = (existingSnap?.projects || []).find(
      p => p && String(p.title || '').trim().toLowerCase() === title.trim().toLowerCase(),
    );
    let pid = existingProj?.id || '';
    let snap = existingSnap;
    if (!pid) {
      const wsKey = `bob.wsProjectPending:${node.id}:${title.trim().toLowerCase()}`;
      try {
        pid = localStorage.getItem(wsKey) || '';
        if (!pid) {
          pid = 'proj-' + crypto.randomUUID().slice(0, 8);
          localStorage.setItem(wsKey, pid);
        }
      } catch {
        pid = 'proj-' + crypto.randomUUID().slice(0, 8);
      }
      snap = await bridge.createProject(pid, title);
      if (!snap?.projects?.some(project => project.id === pid)) throw Error('PROJECT_CREATE_FAILED');
      try { localStorage.removeItem(wsKey); } catch {}
    }
    saveProjectWorkspaceHint(pid, node.id, resolvedWs);
    markRecentProject(pid);
    if (!owner && snap) applyCatalogPreferences(snap);
    else void reload();
    creatingKind.value = null;
    newItemTitle.value = '';
    creationError.value = '';
    creationErrorDetail.value = '';
    directoryCreationRevision.value++;
    return;
  }
  let resolvedTitle = String(title || '').trim();
  if (!resolvedTitle && creatingKind.value === 'conversation') {
    resolvedTitle = deriveConversationTitle(text, rawWs);
  }
  let attempt = remoteCreation.value;
  if (!attempt) {
    const resolvedWs = await resolveAndGrantCreationWorkspace(bridge, node.id, rawWs, resolvedTitle);
    if (!resolvedWs) return;
    if (!resolvedTitle && creatingKind.value === 'conversation') {
      resolvedTitle = deriveConversationTitle(text, resolvedWs);
    }
    attempt = {
      ownerId: owner?.id || null,
      ownerEndpoint: owner?.url || owner?.baseUrl || null,
      kind: creatingKind.value,
      title: resolvedTitle,
      projectId: creatingKind.value === 'project'
        ? 'proj-' + crypto.randomUUID()
        : creatingForProjectId.value,
      connectionId: node.id,
      endpoint: node.url || node.baseUrl || '',
      workspace: resolvedWs,
      sessionId: 'session-' + crypto.randomUUID(),
      ...(isDsh
        ? {}
        : {
            harness,
            text,
            requestId: 'setup-' + crypto.randomUUID(),
            model: creationModel.value || '',
            effort: creationEffort.value || '',
            approvalMode: creationApprovalMode.value || 'full_auto',
          }),
    };
  }
  if (attempt.endpoint !== (node.url || node.baseUrl || '') || (attempt.ownerId || null) !== (owner?.id || null)
      || (attempt.ownerEndpoint || null) !== (owner?.url || owner?.baseUrl || null)) {
    creationError.value = 'createTargetChanged';
    return;
  }
  if (!checking && attempt.projectId) {
    const links = await bridge.projectLinks();
    if (links?.writable === false || !Array.isArray(links?.links)) {
      creationError.value = 'createProjectLinkUnavailable';
      return;
    }
    if (attempt.kind !== 'project') {
      const snap = await bridge.catalog();
      if (!snap?.projects?.some(project => project.id === attempt.projectId)) {
        creationError.value = 'createProjectMissing';
        return;
      }
    }
  }
  if (!checking && remoteCreation.value) {
    await resolveAndGrantCreationWorkspace(bridge, attempt.connectionId, attempt.workspace, attempt.title);
  }
  try {
    localStorage.setItem(creationJournalKey, JSON.stringify(attempt));
  } catch {
    creationError.value = 'createRetryStorageError';
    return;
  }
  remoteCreation.value = attempt;
  let result;
  let sessionId = attempt.sessionId;
  if (isDsh) {
    const dispatched = { ...attempt, sent: true };
    localStorage.setItem(creationJournalKey, JSON.stringify(dispatched));
    remoteCreation.value = dispatched;
    result = await bridge.dshCreate(node.id, sessionId, attempt.workspace, attempt.title || t('newConversation'));
    if (result?.address?.connection_id !== node.id || result.address.session_id !== sessionId
        || result.workspace !== attempt.workspace || result.source_kind !== 'dsh_native' || !result.title) {
      throw Error('DSH_IDENTITY_MISMATCH');
    }
  } else {
    const request = {connectionId:node.id, harness, workspace:attempt.workspace, requestId:attempt.requestId};
    result = await bridge.nativeSetup({...request,action:'check'});
    if (!checking && !attempt.sent && result?.request_id === attempt.requestId && result.status === 'missing') {
      const dispatched = {...attempt,sent:true};
      localStorage.setItem(creationJournalKey, JSON.stringify(dispatched));
      remoteCreation.value = dispatched;
      result = await bridge.nativeSetup({
        ...request,
        action: 'start',
        text: attempt.text,
        ...(attempt.model ? { model: attempt.model } : {}),
        ...(attempt.effort ? { reasoningEffort: attempt.effort } : {}),
        approvalMode: attempt.approvalMode || 'full_auto',
      });
    }
    if (result?.error) throw Error(result.error);
    if (result?.request_id !== attempt.requestId) throw Error(result?.error || 'HARNESS_IDENTITY_UNCONFIRMED');
    nativeSetupCheckRetries = 0;
    nativeSetupReply.value = result.reply || '';
    const prefix = harness === 'claude' ? 'claude-jsonl:' : harness + ':';
    const handoffId = result.address?.session_id;
    const canInstantEnter = result.stream_ready === true
      && result.address?.connection_id === node.id
      && typeof handoffId === 'string'
      && handoffId.startsWith(prefix)
      && handoffId === result.session_id;
    if (['accepted','running','persisting'].includes(result.status) && !canInstantEnter) {
      creationProgressStatus.value = result.status;
      creationError.value = '';
      creationErrorDetail.value = '';
      if (!nativeSetupPollStartedAt) nativeSetupPollStartedAt = Date.now();
      const elapsed = Date.now() - nativeSetupPollStartedAt;
      const delay = result.status === 'persisting' ? 3000 : (elapsed < 10000 ? 900 : 2200);
      clearTimeout(nativeSetupTimer);
      nativeSetupTimer = setTimeout(() => {
        if ((creatingKind.value || creationBackground.value) && remoteCreation.value?.requestId === attempt.requestId) {
          void submitCreateItem(true);
        }
      }, delay);
      return;
    }
    nativeSetupPollStartedAt = 0;
    creationProgressStatus.value = '';
    if (result.status !== 'ready' && !canInstantEnter) {
      creationError.value = result.status === 'missing' && !remoteCreation.value?.sent ? 'createRemoteRetry' : 'createNativeUnconfirmed';
      return;
    }
    sessionId = result.address?.session_id;
    if (result.address?.connection_id !== node.id || !sessionId?.startsWith(prefix) || sessionId !== result.session_id) {
      throw Error('HARNESS_IDENTITY_UNCONFIRMED');
    }
    result = {
      title: attempt.title || t('newConversation'),
      workspace: attempt.workspace,
      source_kind: harness + '_native',
      initialRequestId: canInstantEnter ? attempt.requestId : null,
    };
  }
  // Persist new project ONLY after remote session creation succeeds (prevents orphan empty projects)
  if (attempt.kind === 'project' && attempt.projectId) {
    const snap = await bridge.createProject(attempt.projectId, attempt.title);
    if (!snap?.projects?.some(project => project.id === attempt.projectId)) throw Error('PROJECT_CREATE_FAILED');
    saveProjectWorkspaceHint(attempt.projectId, node.id, attempt.workspace);
    markRecentProject(attempt.projectId);
    if (!owner) applyCatalogPreferences(snap);
  }
  if (attempt.projectId) {
    const expectedLinkConn = owner && node.id === owner.id ? 'local' : node.id;
    try {
      const links = await bridge.projectLinks();
      const findLink = link => link.connection_id === expectedLinkConn && link.harness === harness && link.session_id === sessionId;
      const existing = links.links.find(findLink);
      if (!existing) {
        const saved = await bridge.projectLinkSet({connectionId: node.id, harness, sessionId,
          projectId: attempt.projectId, expectedVersion: 0});
        if (saved?.links?.find(findLink)?.project_id !== attempt.projectId) throw Error('PROJECT_LINK_UNCONFIRMED');
      } else if (existing.project_id !== attempt.projectId) {
        throw Error('PROJECT_LINK_CONFLICT');
      }
    } catch (err) {
      creationError.value = 'createLinkUnconfirmed';
      throw err;
    }
  }
  saveCreatePrefs({
    deviceId: creationDeviceId.value,
    mode: harness,
    model: attempt.model || '',
    effort: attempt.effort || '',
    approvalMode: attempt.approvalMode || 'full_auto',
  });
  if (sessionId && (attempt.model || attempt.effort)) {
    try {
      if (typeof localStorage !== 'undefined') {
        localStorage.setItem(
          `bob.sessionModelPrefs:${node.id}:${sessionId}`,
          JSON.stringify({ model: attempt.model || '', effort: attempt.effort || '' }),
        );
      }
    } catch {}
  }
  if (sessionId && attempt.title) {
    try {
      if (typeof localStorage !== 'undefined') {
        localStorage.setItem(`bob.sessionTitle:${node.id}:${sessionId}`, attempt.title);
      }
    } catch {}
    if (typeof kernelBridge.setRemoteSessionTitle === 'function') {
      void Promise.resolve().then(() => kernelBridge.setRemoteSessionTitle(node.id, sessionId, attempt.title)).catch(() => {});
    }
  }
  localStorage.removeItem(creationJournalKey);
  remoteCreation.value = null;
  creationModeKind.value = 'standard';
  creationProgressStatus.value = '';
  creationBackground.value = false;
  creationError.value = '';
  creationErrorDetail.value = '';
  creatingKind.value = null;
  nativeSetupCheckRetries = 0;
  nativeSetupPollStartedAt = 0;
  directoryCreationRevision.value++;
  if (owner) void reload();
  await selectRemoteConversation({
    node,
    session: {
      id: sessionId,
      harness,
      title: result.title,
      workspace: result.workspace,
      source_kind: result.source_kind,
      resumable: true,
      ...(result.initialRequestId ? { initialRequestId: result.initialRequestId } : {}),
    },
  });
}

async function submitCreateItem(checking = false) {
  const isBgPoll = checking === true && creationBackground.value && Boolean(remoteCreation.value);
  if (!available || (!creatingKind.value && !isBgPoll) || creationBusy.value) return;
  if (checking !== true) {
    nativeSetupCheckRetries = 0;
    nativeSetupPollStartedAt = 0;
  }
  const rawTitle = newItemTitle.value.trim();
  const title = rawTitle || ((creatingKind.value === 'conversation' || isBgPoll)
    ? deriveConversationTitle(firstSessionMessage.value, creationWorkspace.value)
    : '');
  if (!isBgPoll && creatingKind.value === 'project' && !title) return;
  if (!['none', 'local'].includes(creationMode.value) && !Object.hasOwn(remoteHarnesses, creationMode.value)) {
    creationError.value = 'createNoToolsOnDevice';
    return;
  }
  if (new TextEncoder().encode(title).length > 256) {
    creationError.value = 'createTitleTooLong';
    return;
  }
  creationBusy.value = true;
  creationError.value = '';
  creationErrorDetail.value = '';
  try {
    if (Object.hasOwn(remoteHarnesses,creationMode.value)) await submitRemoteCreation(title, checking === true);
    else await submitLocalCreation(title);
  } catch (err) {
    const rawMsg = String(err?.message || err || '');
    const deterministicErr = ['HARNESS_REQUEST_CONFLICT', 'HARNESS_SETUP_INVALID', 'HARNESS_WORKSPACE_MISMATCH', 'PROJECT_LINK_CONFLICT', 'PROJECT_LINK_UNCONFIRMED'].some(code => rawMsg.includes(code));
    if (checking === true && !deterministicErr && remoteCreation.value?.sent && (creatingKind.value || creationBackground.value) && nativeSetupCheckRetries < 4) {
      nativeSetupCheckRetries += 1;
      if (!creationProgressStatus.value) creationProgressStatus.value = 'running';
      creationError.value = '';
      creationErrorDetail.value = '';
      clearTimeout(nativeSetupTimer);
      const retryReqId = remoteCreation.value.requestId;
      nativeSetupTimer = setTimeout(() => {
        if ((creatingKind.value || creationBackground.value) && remoteCreation.value?.requestId === retryReqId) {
          void submitCreateItem(true);
        }
      }, 2500);
      return;
    }
    nativeSetupPollStartedAt = 0;
    creationProgressStatus.value = '';
    const mapped = mapCreationErrorKey(err);
    creationErrorDetail.value = mapped.detail;
    if (!creationError.value) {
      creationError.value = remoteCreation.value?.sent ? 'createRemoteRetry' : mapped.key;
    }
  } finally {
    creationBusy.value = false;
  }
}

async function submitLocalCreation(title) {
  if (creatingKind.value === 'project') {
    if (!title || !kernelBridge.createProject) return;
    const pid = `proj-${crypto.randomUUID().slice(0, 8)}`;
    const snap = await kernelBridge.createProject(pid, title).catch(() => null);
    if (!snap) throw Error('PROJECT_CREATE_FAILED');
    markRecentProject(pid);
    applyCatalogPreferences(snap);
    if (creationMode.value === 'local') {
      creatingKind.value = 'conversation';
      creatingForProjectId.value = pid;
      await submitLocalCreation(title);
      return;
    }
    creatingKind.value = null;
    newItemTitle.value = '';
  } else if (creatingKind.value === 'conversation') {
    if (!kernelBridge.createConversation) return;
    await flushCurrentViewState();
    const cid = `conv-${crypto.randomUUID().slice(0, 8)}`;
    const pid = creatingForProjectId.value;
    const snap = await kernelBridge
      .createConversation(cid, pid, title || t('newConversation'))
      .catch(() => null);
    if (!snap) throw Error('CONVERSATION_CREATE_FAILED');
    creatingKind.value = null;
    creatingForProjectId.value = null;
    newItemTitle.value = '';
    remoteConversation.value = null;
    try { localStorage.removeItem('bob-active-remote'); } catch {}
    applyCatalogPreferences(snap);
    clearEphemeralShareContext();
    locallyAccepted.clear();
    sessionId.value = cid;
    draft.value = '';
    controller.loadDraft('', 0);
    navigationOpen.value = false;
    await reload();
  }
}

async function cancel(execution) {
  if (!canCancelExecution(execution) || cancelPending.value.has(execution.id)) return;
  cancelPending.value = new Set([...cancelPending.value, execution.id]);
  try {
    const receipt = await executionController.cancel(execution);
    executions.value = executions.value.map(run => (run.id === receipt.id ? receipt : run));
    executionFault.value = null;
  } catch {
    executionFault.value = 'cancelUnconfirmed';
  } finally {
    const pending = new Set(cancelPending.value);
    pending.delete(execution.id);
    cancelPending.value = pending;
    await reload();
  }
}

async function focusPairedComposer() {
  await reload();
  await ctx.loadModelHub?.();
  await ctx.loadPersonalOps?.();
  await nextTick();
  input.value?.focus();
}

async function startup() {
  loading.value = true;
  fault.value = null;
  if (!available) {
    loading.value = false;
    return;
  }
  try {
    await kernelBridge.bootstrap();
    const hubPromise = ctx.loadModelHub();
    const opsPromise = ctx.loadPersonalOps();
    const [initialCatalog, entry] = await Promise.all([
      kernelBridge.catalog(),
      kernelBridge.assistantConversation(),
    ]);
    applyCatalogPreferences(initialCatalog);
    assistantConversationId.value = entry.conversation_id;
    const selected = chooseStartupConversation(clientState, initialCatalog);
    const startupPlan = resolveAssistantFirstStartup({
      assistantConversationId: entry.conversation_id,
      selectedLocalId: selected,
      catalog: initialCatalog,
    });
    newConversationPending.value = false;
    sessionId.value = startupPlan.initialSessionId;
    if (startupPlan.resumeTarget && !resumeTarget.value) {
      resumeTarget.value = startupPlan.resumeTarget;
    }
    if (newConversationPending.value) {
      draft.value = clientState.blankDraft || '';
      controller.loadDraft(draft.value, 0);
    }
    await reload();
    void hubPromise;
    void opsPromise;
    void ctx.jarvisHome?.refreshJarvisState?.(sessionId.value);
    const activeItem = catalog.value?.conversations?.find(c => c.id === sessionId.value);
    if (activeItem?.view_state && !draft.value) {
      draft.value = activeItem.view_state.draft || '';
      controller.loadDraft(draft.value, activeItem.view_state.draft_revision || 0);
    }
  } catch {
    fault.value = 'startupFailed';
  } finally {
    loading.value = false;
  }
}

async function openAssistantSessionDraft(text) {
  const [command, ...fields] = text.split('|').map(part => part.trim());
  const natural = /^新建\s*(DSH|Claude(?: Code)?|Codex|AGY|Pi|Copilot)\s*(?:会话|对话)$/i.exec(command);
  const tool = natural ? natural[1].split(' ')[0].toLowerCase() : command.startsWith('/new-') ? command.slice(5) : '';
  if (!Object.hasOwn(remoteHarnesses,tool)) return false;
  startCreateConversation();
  if (remoteCreation.value) return true;
  if (!remoteCreationEnabled.value || fields.length > 4) {
    creationError.value = 'createAssistantCommandHelp';
    return true;
  }
  creationMode.value = tool;
  const [device, workspace, project, title] = fields;
  newItemTitle.value = title || '';
  if (project) {
    const matches = (catalog.value?.projects || []).filter(p => p.id === project || p.title === project);
    if (matches.length === 1) creatingForProjectId.value = matches[0].id;
    else {
      creationError.value = 'createProjectMissing';
      return true;
    }
  }
  if (device) {
    const matches = creationNodes.value.filter(node => [node.id,node.name,node.label].includes(device));
    if (matches.length !== 1) {
      creationError.value = 'createAssistantDeviceMissing';
      return true;
    }
    creationConnectionId.value = matches[0].id;
    await loadCreationWorkspaces();
    if (workspace && creationWorkspaces.value.includes(workspace)) creationWorkspace.value = workspace;
    else if (workspace && !creationError.value) creationError.value = 'createNoToolWorkspaces';
  }
  return true;
}

function lastUserPromptForSteer() {
  const list = messages.value || [];
  for (let i = list.length - 1; i >= 0; i -= 1) {
    if (list[i]?.role === 'user' && String(list[i]?.content || '').trim()) {
      return String(list[i].content).trim();
    }
  }
  return '';
}

async function dispatchPendingSteerIfReady() {
  if (steerDispatching || isMainTurnBusy.value) return false;
  const pending = pendingSteerItem.value;
  if (!pending) return false;
  const targetSid = pending.targetSessionId || pending.sessionId || sessionId.value;
  clearSteerSafetyTimer();
  pendingSteerItem.value = null;
  if (targetSid && targetSid !== sessionId.value) {
    restoreItemToSessionQueue(targetSid, pending, pending.originalIndex ?? 0);
    return false;
  }
  steerDispatching = true;
  try {
    const textToSend = String(pending.prompt || pending.text || '').trim();
    const ok = textToSend
      ? await send({ fromQueue: true, queuedText: textToSend, isSteer: true })
      : false;
    if (!ok) {
      restoreItemToSessionQueue(targetSid, pending, pending.originalIndex ?? 0);
      return false;
    }
    return true;
  } finally {
    steerDispatching = false;
  }
}

async function stopActiveTurn({ keepQueueStopped = true, forSteer = false } = {}) {
  mainStoppedByUser = keepQueueStopped;
  flushMainQueueAfterStop = false;
  if (!forSteer) {
    if (pendingSteerItem.value) {
      const orphan = pendingSteerItem.value;
      pendingSteerItem.value = null;
      restoreItemToSessionQueue(
        orphan.targetSessionId || orphan.sessionId || sessionId.value,
        orphan,
        orphan.originalIndex ?? 0,
      );
    }
    clearSteerSafetyTimer();
  }
  if (keepQueueStopped) {
    queuePaused.value = queuedMessages.value.length > 0;
    persistMainQueue();
  }
  if (typeof ctx.jarvisHome?.stopJarvisTurn === 'function') {
    await ctx.jarvisHome.stopJarvisTurn({ sessionId: sessionId.value, cancelWorkers: false }).catch(() => null);
  }
  if (activeExecution.value) {
    await cancel(activeExecution.value);
  }
}

const stopMainTurn = stopActiveTurn;

async function steerQueuedMessage(id) {
  const targetSid = sessionId.value;
  const originalIndex = queuedMessages.value.findIndex(entry => entry?.id === id);
  const { item, rest } = takeQueuedMessage(queuedMessages.value, id);
  if (!item) return false;
  queuedMessages.value = rest;
  queuePaused.value = rest.length > 0;
  persistMainQueue(targetSid, rest, queuePaused.value);
  const isChinese = !String(locale?.value || 'zh-CN').toLowerCase().startsWith('en');
  if (isMainTurnBusy.value) {
    activeBusySessionId = activeBusySessionId || targetSid;
    const prompt = buildSteerContinuationPrompt(item.text, {
      priorPrompt: lastUserPromptForSteer(),
      isChinese,
    });
    pendingSteerItem.value = {
      ...item,
      sessionId: targetSid,
      targetSessionId: targetSid,
      originalIndex: originalIndex >= 0 ? originalIndex : 0,
      prompt: prompt || item.text,
    };
    await stopActiveTurn({ keepQueueStopped: true, forSteer: true });
    if (!isMainTurnBusy.value && pendingSteerItem.value) {
      return dispatchPendingSteerIfReady();
    }
    if (pendingSteerItem.value) {
      clearSteerSafetyTimer();
      steerSafetyTimer = setTimeout(() => {
        steerSafetyTimer = null;
        if (!isMainTurnBusy.value && pendingSteerItem.value) {
          void dispatchPendingSteerIfReady();
        }
      }, 250);
    }
    return true;
  }
  clearSteerSafetyTimer();
  pendingSteerItem.value = null;
  const ok = item.text
    ? await send({ fromQueue: true, queuedText: item.text, isSteer: false })
    : false;
  if (!ok) {
    restoreItemToSessionQueue(targetSid, item, originalIndex >= 0 ? originalIndex : 0);
    return false;
  }
  return true;
}

async function sendQueuedItemNow(id) {
  if (isMainTurnBusy.value) return false;
  const targetSid = sessionId.value;
  const originalIndex = queuedMessages.value.findIndex(entry => entry?.id === id);
  const { item, rest } = takeQueuedMessage(queuedMessages.value, id);
  if (!item) return false;
  queuedMessages.value = rest;
  queuePaused.value = rest.length > 0;
  persistMainQueue(targetSid, rest, queuePaused.value);
  const ok = item.text ? await send({ fromQueue: true, queuedText: item.text }) : false;
  if (!ok) {
    restoreItemToSessionQueue(targetSid, item, originalIndex >= 0 ? originalIndex : 0);
    return false;
  }
  return true;
}

async function resumeQueuedMessages() {
  const targetSid = sessionId.value;
  queuePaused.value = false;
  mainStoppedByUser = false;
  if (queuedMessages.value.length === 0) {
    persistMainQueue(targetSid, [], false);
    return false;
  }
  if (isMainTurnBusy.value) {
    flushMainQueueAfterStop = false;
    persistMainQueue(targetSid, queuedMessages.value, false);
    return true;
  }
  const snapshotItems = [...queuedMessages.value];
  const merged = coalesceQueuedMessages(snapshotItems);
  queuedMessages.value = [];
  persistMainQueue(targetSid, [], false);
  flushMainQueueAfterStop = false;
  const ok = merged.text ? await send({ fromQueue: true, queuedText: merged.text }) : false;
  if (!ok) {
    restoreBatchToSessionQueue(targetSid, snapshotItems);
    return false;
  }
  return true;
}

async function flushMainQueueNow() {
  if (queuedMessages.value.length === 0) return;
  if (isMainTurnBusy.value) {
    flushMainQueueAfterStop = true;
    queuePaused.value = false;
    persistMainQueue();
    await stopActiveTurn({ keepQueueStopped: false });
    return;
  }
  await resumeQueuedMessages();
}

function editQueuedMessage(id) {
  const { item, rest } = takeQueuedMessage(queuedMessages.value, id);
  if (!item) return false;
  queuedMessages.value = rest;
  if (rest.length === 0) queuePaused.value = false;
  persistMainQueue();
  const nextDraft = [draft.value.trim(), item.text].filter(Boolean).join('\n\n');
  setComposerDraft(nextDraft, { persist: true, focus: true });
  return true;
}

function saveEditedQueuedMessage(id, nextText) {
  const updated = updateQueuedMessage(queuedMessages.value, id, nextText);
  queuedMessages.value = updated;
  if (updated.length === 0) queuePaused.value = false;
  persistMainQueue();
  return true;
}

function removeQueuedMessageById(id) {
  const updated = removeQueuedMessage(queuedMessages.value, id);
  queuedMessages.value = updated;
  if (updated.length === 0) queuePaused.value = false;
  persistMainQueue();
  return true;
}

function editMainQueue() {
  if (queuedMessages.value.length === 0) return;
  const merged = coalesceQueuedMessages(queuedMessages.value);
  queuedMessages.value = [];
  queuePaused.value = false;
  persistMainQueue();
  const nextDraft = [draft.value.trim(), merged.text].filter(Boolean).join('\n\n');
  setComposerDraft(nextDraft, { persist: true, focus: true });
}

function clearMainQueue() {
  queuedMessages.value = [];
  queuePaused.value = false;
  persistMainQueue();
  pendingSteerItem.value = null;
  clearSteerSafetyTimer();
}

watch(
  isMainTurnBusy,
  (busyNow, wasBusy) => {
    if (busyNow && !wasBusy) {
      activeBusySessionId = sessionId.value || null;
      return;
    }
    if (wasBusy && !busyNow) {
      const finishedBusySessionId = activeBusySessionId;
      activeBusySessionId = null;
      if (pendingSteerItem.value) {
        mainStoppedByUser = false;
        flushMainQueueAfterStop = false;
        void dispatchPendingSteerIfReady();
        return;
      }
      const sameSession = !finishedBusySessionId || finishedBusySessionId === sessionId.value;
      if (!sameSession) {
        // Turn belonged to another session: never auto-flush the current session's queue.
        flushMainQueueAfterStop = false;
        mainStoppedByUser = false;
        return;
      }
      if (queuedMessages.value.length > 0) {
        if (flushMainQueueAfterStop || (!mainStoppedByUser && !queuePaused.value)) {
          flushMainQueueAfterStop = false;
          mainStoppedByUser = false;
          queuePaused.value = false;
          const targetSid = sessionId.value;
          const snapshotItems = [...queuedMessages.value];
          const merged = coalesceQueuedMessages(snapshotItems);
          queuedMessages.value = [];
          persistMainQueue(targetSid, [], false);
          if (merged.text) {
            void send({ fromQueue: true, queuedText: merged.text }).then(ok => {
              if (!ok) {
                restoreBatchToSessionQueue(targetSid, snapshotItems);
              }
            });
          }
        } else {
          if (mainStoppedByUser) {
            queuePaused.value = true;
            persistMainQueue();
          }
          mainStoppedByUser = false;
          flushMainQueueAfterStop = false;
        }
      } else {
        flushMainQueueAfterStop = false;
        mainStoppedByUser = false;
        queuePaused.value = false;
      }
    }
  },
  { immediate: true },
);

async function send(opts = {}) {
  const fromQueue = opts?.fromQueue === true;
  const directText = typeof opts?.directText === 'string' ? opts.directText.trim() : '';
  const isolatedPrompt = fromQueue || Boolean(directText);
  if (!isolatedPrompt && sessionId.value && sessionId.value === assistantConversationId.value && !composerAttachments.value.length
      && /^(?:\/new-(?:dsh|claude|grok|codex|agy|pi|copilot|kimi|qoder|zcode|workbuddy|goose)|新建\s*(?:DSH|Claude(?: Code)?|Grok|Codex|AGY|Pi|Copilot|Kimi(?: Code)?|Qoder|ZCode|WorkBuddy|Goose)\s*(?:会话|对话))(?:\s*\||$)/i.test(draft.value.trim())
      && await openAssistantSessionDraft(draft.value.trim())) return;
  if (!isolatedPrompt && sessionId.value && sessionId.value === assistantConversationId.value && !composerAttachments.value.length && !ephemeralShareContext.value?.text) {
    const drop = classifyUniversalDrop(draft.value, {
      now: new Date(),
      projects: ctx.catalog?.value?.projects || ctx.projectList?.value || [],
    });
    if (drop.intent !== 'chat') {
      await captureQuickTodoFromComposer(drop);
      return;
    }
  }
  if (!isolatedPrompt && !canSend.value) return;
  const pendingMediaAttachments = isolatedPrompt
    ? []
    : composerAttachments.value
        .filter(a => a.dataBase64 && a.mimeType)
        .slice(0, 4)
        .map(a => ({ name: a.name, mimeType: a.mimeType, dataBase64: a.dataBase64 }));
  const attBlock = isolatedPrompt ? '' : formatComposerAttachments(composerAttachments.value);
  const ephemeralBlock = isolatedPrompt ? '' : String(ephemeralShareContext.value?.text || '').trim();
  const preSendDraft = draft.value;
  const sendSessionId = sessionId.value;
  const sendDraftEpoch = draftMutationEpoch;
  const sentText = fromQueue
    ? String(opts.queuedText || '').trim()
    : directText || ([draft.value.trim(), ephemeralBlock, attBlock].filter(Boolean).join('\n\n') || draft.value);
  if (!sentText.trim()) return false;
  const preservedDraft = isolatedPrompt ? draft.value : null;
  const organizePrompt = typeof t === 'function' ? t('smartGroupAgentPrompt') : '';
  const isOrganizeTurn = Boolean(
    pendingOrganizeRequest || (organizePrompt && sentText.trim() === organizePrompt.trim()),
  );
  pendingOrganizeRequest = false;
  const isRemoteHomeMode = !browserClient && getHomeModeState().mode === HOME_MODE_REMOTE;
  if (!executionEnabled.value && !homeConfigured.value && !isOrganizeTurn && !isRemoteHomeMode) {
    fault.value = 'sendNotConfigured';
    input.value?.focus();
    return false;
  }
  if (!fromQueue && isMainTurnBusy.value) {
    if (ephemeralBlock) {
      // P0-5: Never persist one-time shared content into localStorage chat-queue.
      // Keep it strictly in memory until the active turn finishes.
      fault.value = 'shareIntakeOnceBusyNotice';
      return false;
    }
    try {
      queuedMessages.value = enqueueQueuedMessage(queuedMessages.value, { text: sentText });
      persistMainQueue();
      if (!directText) {
        if (draftSaveTimer) {
          clearTimeout(draftSaveTimer);
          draftSaveTimer = null;
        }
        draftMutationEpoch += 1;
        controller.setDraft('');
        draft.value = '';
        composerAttachments.value = [];
        clientState.blankDraft = '';
        saveClientState(clientState);
        if (available && sessionId.value && !newConversationPending.value && kernelBridge.saveViewState) {
          void kernelBridge
            .saveViewState({ conversationId: sessionId.value, draft: '', markRead: false })
            .catch(() => {});
        }
      }
      fault.value = null;
    } catch {
      fault.value = 'chatQueueLimitReached';
    }
    return false;
  }
  mainStoppedByUser = false;
  flushMainQueueAfterStop = false;
  activeBusySessionId = sendSessionId;
  saving.value = true;
  fault.value = null;
  if (attBlock || ephemeralBlock || isolatedPrompt) {
    controller.setDraft(sentText);
  }
  const shouldExecute = executionEnabled.value || isOrganizeTurn;
  let durablyAccepted = false;
  try {
    if (newConversationPending.value) {
      await kernelBridge.createConversation(sendSessionId, null, sentText.trim().slice(0, 60));
      newConversationPending.value = false;
      clientState.selectedConversation = sendSessionId;
      saveClientState(clientState);
    }
    const receipt = await controller.send();
    durablyAccepted = Boolean(receipt);
    const sameSessionUnchanged = sessionId.value === sendSessionId && draftMutationEpoch === sendDraftEpoch;
    if (receipt && sameSessionUnchanged) {
      if (!isolatedPrompt) {
        clearEphemeralShareContext();
        if (draftSaveTimer) {
          clearTimeout(draftSaveTimer);
          draftSaveTimer = null;
        }
        draftMutationEpoch += 1;
        draft.value = '';
        controller.setDraft('');
        composerAttachments.value = [];
        clientState.blankDraft = '';
        saveClientState(clientState);
        if (available && sendSessionId && !newConversationPending.value && kernelBridge.saveViewState) {
          void kernelBridge
            .saveViewState({ conversationId: sendSessionId, draft: '', markRead: false })
            .catch(() => {});
        }
      }
    }
    if (receipt && sessionId.value === sendSessionId && !messages.value.some(message => message.id === receipt.message_id)) {
      const message = {
        id: receipt.message_id,
        request_id: receipt.request_id,
        role: 'user',
        content: sentText,
        send_state: receipt.offline_queued ? 'queued_offline' : 'local_saved',
        created_at: Date.now(),
      };
      locallyAccepted.set(message.id, message);
      messages.value.push(message);
    }
    if (isolatedPrompt && sameSessionUnchanged) {
      controller.setDraft(preservedDraft ?? '');
      draft.value = preservedDraft ?? '';
    }
    await nextTick();
    if (sessionId.value === sendSessionId) {
      input.value?.focus();
    }
    if (receipt && shouldExecute && !receipt.offline_queued) {
      dispatchPending.value = true;
      executionFault.value = null;
      try {
        const execution = isOrganizeTurn && typeof kernelBridge.assistantExecute === 'function'
          ? await kernelBridge.assistantExecute(receipt.request_id)
          : (((browserClient && directProviderEnabled.value) || isRemoteHomeMode) && sendSessionId === assistantConversationId.value
              ? (typeof ctx.jarvisHome?.runJarvisTurn === 'function'
                  ? await ctx.jarvisHome.runJarvisTurn({
                      sessionId: sendSessionId,
                      requestId: receipt.request_id,
                      messageId: receipt.message_id,
                      content: sentText,
                      attachments: pendingMediaAttachments,
                    })
                  : await kernelBridge.assistantExecute(receipt.request_id))
              : await executionController.dispatch(receipt));
        assistantNextPoll = 0;
        void refreshAssistantResults();
        if (sessionId.value === sendSessionId) {
          executions.value = [
            ...executions.value.filter(run => run && (!execution || run.id !== execution.id)),
            ...(execution ? [execution] : []),
          ];
        }
        if (isOrganizeTurn) {
          directorySyncRevision.value += 1;
          const refreshedCatalog = await kernelBridge.catalog?.().catch(() => null);
          if (refreshedCatalog) applyCatalogPreferences(refreshedCatalog);
        }
      } catch {
        unconfirmedRequest = receipt.request_id;
        executionFault.value = 'executionStartUnconfirmed';
      } finally {
        dispatchPending.value = false;
      }
    }
    await reload();
    void ctx.loadPersonalOps();
    return durablyAccepted;
  } catch {
    const sameSessionUnchanged = sessionId.value === sendSessionId && draftMutationEpoch === sendDraftEpoch;
    if (sameSessionUnchanged) {
      if (isolatedPrompt) {
        controller.setDraft(preservedDraft ?? '');
        draft.value = preservedDraft ?? '';
      } else if (ephemeralBlock) {
        controller.setDraft(preSendDraft);
        draft.value = preSendDraft;
      } else {
        draft.value = controller.snapshot().draft;
      }
    }
    fault.value = 'saveFailed';
    if (fromQueue || queuedMessages.value.length > 0) {
      mainStoppedByUser = true;
      queuePaused.value = true;
      persistMainQueue();
    }
    return false;
  } finally {
    saving.value = false;
  }
}

function keydown(event) {
  if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    void send();
  }
}

const statusKeys = {
  reply_saved: 'probeReplySaved',
  local_saved: 'localSaved',
  queued_for_wakeup: 'waitingHome',
  not_dispatched: 'waitingHome',
  dispatching: 'sending',
  dispatched: 'waitingReceipt',
  unknown_send: 'unknown',
  peer_accepted: 'homeReceived',
  rejected: 'rejected',
  cancelled_local: 'cancelled',
  needs_attention: 'attention',
};

  function resetSyncBackoffAndReload() {
    if (!disposed && available) {
      nextAllowedSyncAt = 0;
      void reload();
    }
  }

  function startPolling() {
    if (!disposed && available) {
      let idleTick = 0;
      poll = setInterval(() => {
        if (typeof document !== 'undefined' && document.hidden) return;
        const isActiveExecution = Boolean(
          activeExecution.value ||
            dispatchPending.value ||
            saving.value ||
            ctx.jarvisHome?.activeWorkerTasks?.value?.length,
        );
        if (!isActiveExecution) {
          idleTick = (idleTick + 1) % 40;
          if (idleTick !== 0) return;
        } else {
          idleTick = 0;
        }
        void reload();
      }, 1500);
    }
  }

  function disposeChatSession() {
    disposed = true;
    clearTimeout(nativeSetupTimer);
    clearSteerSafetyTimer();
    if (pendingSteerItem.value) {
      const orphan = pendingSteerItem.value;
      pendingSteerItem.value = null;
      const targetSid = orphan.targetSessionId || orphan.sessionId || sessionId.value;
      if (targetSid) {
        const key = mainQueueStorageKey(targetSid);
        if (key) {
          const existing = loadQueueState(key);
          const restored = insertQueuedMessageAt(
            existing.items,
            {
              id: orphan.id,
              text: orphan.text,
              attachments: Array.isArray(orphan.attachments) ? orphan.attachments : [],
              createdAt: Number(orphan.createdAt) || Date.now(),
            },
            orphan.originalIndex ?? 0,
          );
          saveQueueState(key, { items: restored, paused: true });
        }
      }
    }
    if (draftSaveTimer) clearTimeout(draftSaveTimer);
    if (scrollSaveTimer) clearTimeout(scrollSaveTimer);
    if (historyWheelResetTimer) clearTimeout(historyWheelResetTimer);
    if (mainSyncPulseTimer) clearTimeout(mainSyncPulseTimer);
    if (poll) clearInterval(poll);
    ctx.jarvisHome?.stopWorkerPolling?.();
    ctx.jarvisHome?.stopOrchestrationPolling?.();
    ctx.dismissQuickTodoReceipt?.();
    clearEphemeralShareContext();
  }

  return Object.assign(ctx, {
    available,
    browserClient,
    kernelBridge,
    clientState,
    saveClientState,
    sessionId,
    assistantConversationId,
    jarvisHome: ctx.jarvisHome,
    assistantLinks,
    assistantPollFailed,
    assistantLink,
    openAssistantTarget,
    newConversationPending,
    restoreRemoteSelection,
    messages,
    readiness,
    executions,
    executionFault,
    homeFault,
    cancelPending,
    dispatchPending,
    catalog,
    directorySyncRevision,
    sidebarGroupMode,
    sidebarSearch,
    remoteConversation,
    selectRemoteConversation,
    resumeTarget,
    resumeLastWorkSession,
    dismissResumeTarget,
    workspacePanelsOpen,
    toggleWorkspacePanels,
    setWorkspacePanelsOpen, openProjectDirectory,
    projectDetailModalId, projectDetailOpen, openProjectDetail, closeProjectDetail,
    setComposerDraft,
    captureQuickTodoFromComposer,
    undoQuickTodoFromComposer,
    sendQuickCaptureAsChat,
    expandedProjects,
    showLegacy,
    projectExpanded,
    toggleProject,
    activityText,
    theme,
    creatingKind,
    creatingForProjectId,
    newItemTitle,
    firstSessionMessage,
    nativeSetupReply,
    remoteHarnesses,
    creationMode,
    creationConnectionId,
    creationDeviceId,
    creationWorkspace,
    creationWorkspaceManual,
    creationWorkspaces,
    creationLoading,
    creationNodeLoading,
    creationBusy,
    creationError,
    creationErrorDetail,
    creationModel,
    creationEffort,
    creationApprovalMode,
    showUnavailableTools,
    creationSupportsModel,
    creationSupportsEffort,
    creationModelOptions,
    creationEffortOptions,
    creationModeKind,
    creationStartFirstSession,
    creationProgressStatus,
    creationBackground,
    switchCreateKind,
    expandForkToFullForm,
    minimizeCreationToBackground,
    reopenBackgroundCreation,
    remoteCreation,
    remoteCreationEnabled,
    creationNodes,
    creationAvailableTools,
    loadCreationWorkspaces,
    selectCreationDevice,
    selectCreationTool,
    unlockRemoteCreation,
    cancelCreateItem,
    directoryCreationRevision,
    layoutState,
    updateLayoutState,
    locallyAccepted,
    directProviderEnabled,
    executionEnabled,
    homeConfigured,
    pairingStatusState,
    devicePaired,
    homeReachable,
    deviceOnline,
    connectionTarget,
    connectionLabel,
    sendLabel,
    messageExecution,
    messageStatus,
    connectionKey,
    activeDrawer,
    previousNonSettingsDrawer,
    settingsOpen,
    immersive,
    immersiveActive,
    settingsView,
    settingsTab,
    settingsMobileRoot,
    knowledgeSubtab,
    openSettings,
    closeSettings,
    backFromSettings,
    navigateToChat,
    activateLocalConversation,
    navigationOpen,
    devicePanel,
    deviceCapabilities,
    fallbackConversationTitle,
    activeConversationItem,
    currentConversation,
    totalUnreadCount,
    standaloneList,
    projectList,
    legacyCount,
    deviceGroupList,
    projectConversations,
    switchPrimaryDrawer,
    toggleSettingsHome,
    switchSettingsTab,
    openDevices,
    settingsPanel,
    settingsKeydown,
    formatMessageTime,
    copyState,
    copyReply,
    draft,
    saving,
    loading,
    fault,
    input,
    historyRegion,
    composerAttachments,
    composerAttachmentsUploading,
    composerUploadSummary,
    composerFileInput,
    ephemeralShareContext,
    setEphemeralShareContext,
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
    stopMainTurn,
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
    deviceSyncPhase,
    forceRefreshActiveConversation,
    executionBlocked,
    activeExecution,
    canSend,
    switchSidebarMode,
    organizeSessionsViaAgent,
    controller,
    updateDraft,
    focusComposer,
    onHistoryScroll,
    applyCatalogPreferences,
    reload,
    flushCurrentViewState,
    openAssistant,
    selectConversation,
    deleteLocalConversation,
    renameLocalConversation,
    moveLocalConversation,
    renameProject,
    archiveProject,
    deleteProject,
    mergeProjects,
    listArchivedProjects,
    startCreateProject,
    startCreateConversation,
    startHandoffConversation,
    submitCreateItem,
    cancel,
    focusPairedComposer,
    startup,
    send,
    keydown,
    resetSyncBackoffAndReload,
    startPolling,
    disposeChatSession,
  });
}
