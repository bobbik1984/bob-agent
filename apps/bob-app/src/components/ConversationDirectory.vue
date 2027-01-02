<script setup>
import { onUnmounted, ref } from 'vue';
import HarnessIcon from './HarnessIcon.vue';
import { useI18n } from 'vue-i18n';
import { useConversationDirectory } from '../composables/useConversationDirectory.mjs';
import { nodeLabel as label, directoryStamp as stamp, groupIconKind, TEST_ARCHIVE_PROJECT_ID } from '../conversation-directory.mjs';

const props = defineProps({
  nodes: Array,
  activeRuns: { type: Array, default: () => [] },
  orchestrationRuns: { type: Array, default: () => [] },
  activeTasks: { type: Array, default: () => [] },
  workerTasks: { type: Array, default: () => [] },
  pendingApprovals: { type: Array, default: () => [] },
  mainStreaming: { type: Boolean, default: false },
  activeSessionId: { type: String, default: '' },
  activeConnectionId: { type: String, default: '' },
  catalog: Object,
  search: String,
  mode: String,
  syncRevision: Number,
  creationRevision: Number,
  deleteLocal: Function,
  renameLocal: Function,
  renameProject: Function,
  archiveProject: Function,
  deleteProject: Function,
  mergeProjects: Function,
  compactMobile: { type: Boolean, default: false },
  toolsOpen: { type: Boolean, default: false },
});
const emit = defineEmits(['select-local', 'select-remote', 'create-in-project', 'open-project-detail']);
const { t } = useI18n();
const {
  filterOpen, selectedNodes, selectedHarnesses, selectedTopic, sortBy, showRyWorkSessions,
  toggleNodeFilter, toggleHarnessFilter, resetFilters, hasConnectedNodes, activeFilterCount,
  filterOptions, refresh, failures, loading, settledCount, totalCount, rodFrame, ryWorkCount,
  associationError, linksAvailable, linking, setProject, selectableProjectValue, activeCatalogProjects,
  isPinned, togglePin, groups, legacy, renameRemote, liveOverrides,
} = useConversationDirectory(props);

const deleteDialog = ref(null);
const deleting = ref(null);
const deleteBusy = ref(false);
const deleteError = ref(false);
const renameDialog = ref(null);
const renaming = ref(null);
const renameDraft = ref('');
const renameBusy = ref(false);
const renameError = ref(false);

const menuSession = ref(null);
const menuMode = ref(''); // 'popover' | 'sheet' | ''
const menuPos = ref({ left: '0px', top: '0px' });

const projectMenuGroup = ref(null);
const projectMenuMode = ref(''); // 'popover' | 'sheet' | ''
const projectMenuPos = ref({ left: '0px', top: '0px' });
const projectRenameDialog = ref(null);
const projectRenaming = ref(null);
const projectRenameDraft = ref('');
const projectRenameBusy = ref(false);
const projectRenameError = ref(false);
const projectDeleteDialog = ref(null);
const projectDeleting = ref(null);
const projectDeleteBusy = ref(false);
const projectDeleteError = ref(false);
const projectMergeDialog = ref(null);
const projectMerging = ref(null);
const projectMergeTargetId = ref('');
const projectMergeBusy = ref(false);
const projectMergeError = ref(false);

const canManageProjects = () =>
  typeof props.renameProject === 'function' ||
  typeof props.deleteProject === 'function' ||
  typeof props.archiveProject === 'function' ||
  typeof props.mergeProjects === 'function';

function closeProjectMenu() {
  projectMenuGroup.value = null;
  projectMenuMode.value = '';
}

function openProjectMenu(group, event) {
  closeMenu();
  const mode = props.compactMobile ? 'sheet' : 'popover';
  if (projectMenuGroup.value?.projectId === group.projectId && projectMenuMode.value === mode) {
    closeProjectMenu();
    return;
  }
  projectMenuGroup.value = group;
  projectMenuMode.value = mode;
  if (mode === 'popover' && event?.currentTarget && typeof window !== 'undefined') {
    const rect = event.currentTarget.getBoundingClientRect();
    const menuW = 216;
    const menuH = 190;
    const left = Math.min(window.innerWidth - menuW - 8, Math.max(8, rect.right - menuW + 24));
    const top = Math.min(window.innerHeight - menuH - 8, Math.max(8, rect.bottom + 4));
    projectMenuPos.value = { left: `${left}px`, top: `${top}px` };
  }
}

function confirmProjectRename(group) {
  closeProjectMenu();
  projectRenaming.value = group;
  projectRenameDraft.value = group?.fullName || group?.name || '';
  projectRenameError.value = false;
  projectRenameDialog.value?.showModal?.();
}

async function submitProjectRename() {
  if (!projectRenaming.value?.projectId || projectRenameBusy.value) return;
  const clean = projectRenameDraft.value.trim();
  if (!clean || typeof props.renameProject !== 'function') return;
  projectRenameBusy.value = true;
  projectRenameError.value = false;
  try {
    await props.renameProject(projectRenaming.value.projectId, clean);
    projectRenameDialog.value?.close?.();
  } catch {
    projectRenameError.value = true;
  } finally {
    projectRenameBusy.value = false;
  }
}

async function handleProjectArchive(group) {
  closeProjectMenu();
  if (!group?.projectId || typeof props.archiveProject !== 'function') return;
  try {
    await props.archiveProject(group.projectId, true);
  } catch {}
}

function confirmProjectDelete(group) {
  closeProjectMenu();
  projectDeleting.value = group;
  projectDeleteError.value = false;
  projectDeleteDialog.value?.showModal?.();
}

async function submitProjectDelete() {
  if (!projectDeleting.value?.projectId || projectDeleteBusy.value) return;
  if (typeof props.deleteProject !== 'function') return;
  projectDeleteBusy.value = true;
  projectDeleteError.value = false;
  try {
    await props.deleteProject(projectDeleting.value.projectId);
    projectDeleteDialog.value?.close?.();
  } catch {
    projectDeleteError.value = true;
  } finally {
    projectDeleteBusy.value = false;
  }
}

function mergeTargetOptions(sourceId) {
  return (activeCatalogProjects.value || []).filter(p => p && p.id !== sourceId);
}

function confirmProjectMerge(group) {
  closeProjectMenu();
  const options = mergeTargetOptions(group?.projectId);
  if (!options.length) return;
  projectMerging.value = group;
  projectMergeTargetId.value = options[0].id;
  projectMergeError.value = false;
  projectMergeDialog.value?.showModal?.();
}

async function submitProjectMerge() {
  if (!projectMerging.value?.projectId || !projectMergeTargetId.value || projectMergeBusy.value) return;
  if (typeof props.mergeProjects !== 'function') return;
  projectMergeBusy.value = true;
  projectMergeError.value = false;
  try {
    await props.mergeProjects(projectMerging.value.projectId, projectMergeTargetId.value);
    projectMergeDialog.value?.close?.();
  } catch {
    projectMergeError.value = true;
  } finally {
    projectMergeBusy.value = false;
  }
}

function closeMenu() {
  menuSession.value = null;
  menuMode.value = '';
}

function handleGlobalPointerDown(event) {
  const target = event?.target;
  if (menuSession.value && menuMode.value === 'popover') {
    if (!target?.closest?.('.dir-popover-menu') && !target?.closest?.('[data-dir-menu-trigger]')) {
      closeMenu();
    }
  }
  if (projectMenuGroup.value && projectMenuMode.value === 'popover') {
    if (!target?.closest?.('.dir-popover-menu') && !target?.closest?.('[data-dir-project-menu-trigger]')) {
      closeProjectMenu();
    }
  }
}

function handleGlobalKeydown(event) {
  if (event?.key === 'Escape') {
    if (menuSession.value) closeMenu();
    if (projectMenuGroup.value) closeProjectMenu();
  }
}

if (typeof document !== 'undefined') {
  document.addEventListener('pointerdown', handleGlobalPointerDown, true);
  document.addEventListener('keydown', handleGlobalKeydown);
}
onUnmounted(() => {
  if (typeof document !== 'undefined') {
    document.removeEventListener('pointerdown', handleGlobalPointerDown, true);
    document.removeEventListener('keydown', handleGlobalKeydown);
  }
});

function openSessionMenu(session, event, mode) {
  if (menuSession.value?.uid === session.uid && menuMode.value === mode) {
    closeMenu();
    return;
  }
  menuSession.value = session;
  menuMode.value = mode;
  if (mode === 'popover' && event?.currentTarget && typeof window !== 'undefined') {
    const rect = event.currentTarget.getBoundingClientRect();
    const menuW = 216;
    const menuH = 210;
    const left = Math.min(window.innerWidth - menuW - 8, Math.max(8, rect.right - menuW + 24));
    const top = Math.min(window.innerHeight - menuH - 8, Math.max(8, rect.bottom + 4));
    menuPos.value = { left: `${left}px`, top: `${top}px` };
  }
}

const canRename = s => Boolean(s && !s.legacy && (s.remote || (typeof props.renameLocal === 'function' && !String(s.id || '').startsWith('assistant:'))));
const isSessionActive = s => {
  if (!s || !props.activeSessionId) return false;
  if (s.remote) {
    return s.id === props.activeSessionId && (!props.activeConnectionId || s.node?.id === props.activeConnectionId);
  }
  return !props.activeConnectionId && s.id === props.activeSessionId;
};
const RECENT_ERROR_WINDOW_MS = 20 * 60 * 1000;
const sessionLiveState = s => {
  if (!s) return '';
  // 1. Live override from currently mounted remote session view (instant zero-latency sync)
  if (s.remote && s.uid) {
    const ov = liveOverrides.value?.[s.uid];
    if (ov && (Date.now() - ov.at) < 90_000) {
      if (ov.state === 'waiting' || ov.state === 'error' || ov.state === 'running') return ov.state;
      if (ov.state === 'idle' && isSessionActive(s)) return '';
    }
  }
  const now = Date.now();
  if (s.remote) {
    const matchingRuns = (props.orchestrationRuns || []).filter(
      r => r && r.connection_id === s.node?.id && r.session_id === s.id,
    );
    const activeMatch = (props.activeRuns || []).some(
      r => r && r.connection_id === s.node?.id && r.session_id === s.id,
    );
    // Waiting confirmation / review takes priority over running
    if (
      s.liveState === 'waiting' ||
      s.waitingApproval ||
      matchingRuns.some(r => ['review_ready', 'waiting_review', 'awaiting_approval'].includes(String(r.status || '').toLowerCase()))
    ) {
      return 'waiting';
    }
    // Active execution (running)
    if (
      s.liveState === 'running' ||
      s.has_running_execution ||
      s.running ||
      s.busy ||
      s.status === 'running' ||
      activeMatch ||
      matchingRuns.some(r => ['dispatched', 'running', 'verifying', 'reviewing'].includes(String(r.status || '').toLowerCase()))
    ) {
      return 'running';
    }
    // Recent error state
    if (
      s.liveState === 'error' ||
      s.hasError ||
      matchingRuns.some(r => String(r.status || '').toLowerCase() === 'failed' && (!r.updated_at || now - Number(r.updated_at) < RECENT_ERROR_WINDOW_MS))
    ) {
      return 'error';
    }
    return '';
  }
  // Local / Main Agent conversations
  const hasPendingApproval = (props.pendingApprovals || []).some(
    a => a && (!a.status || a.status === 'pending') && (a.conversationId === s.id || a.conversation_id === s.id),
  );
  if (hasPendingApproval || s.liveState === 'waiting' || s.waitingApproval) return 'waiting';
  const hasRunningLocal =
    Boolean(s.has_running_execution || s.running || s.busy || s.status === 'running') ||
    (props.activeTasks || []).some(tk => tk && tk.conversation_id === s.id) ||
    (props.mainStreaming && isSessionActive(s));
  if (hasRunningLocal) return 'running';
  const hasRecentFailedTask = (props.workerTasks || []).some(
    tk => tk && tk.conversation_id === s.id && String(tk.status || '').toLowerCase() === 'failed' && (!tk.updated_at || now - Number(tk.updated_at) < RECENT_ERROR_WINDOW_MS),
  );
  if (s.liveState === 'error' || s.hasError || hasRecentFailedTask) return 'error';
  return '';
};
const isSessionRunning = s => sessionLiveState(s) === 'running';
const isSessionOrchestrated = s => {
  if (!s?.remote) return false;
  const cid = s.node?.id;
  if (!cid || !s.id) return false;
  return (props.orchestrationRuns || []).some(r => r && r.connection_id === cid && r.session_id === s.id)
    || (props.activeRuns || []).some(r => r && r.connection_id === cid && r.session_id === s.id);
};
const sessionLiveTooltip = s => {
  const st = sessionLiveState(s);
  if (st === 'waiting') return t('sessionWaitingShort');
  if (st === 'error') return t('sessionErrorShort');
  if (st === 'running') return t('sessionRunningShort');
  return '';
};
const groupLiveCounts = group => {
  let error = 0, waiting = 0, running = 0;
  for (const item of (group?.items || [])) {
    const st = sessionLiveState(item);
    if (st === 'error') error += 1;
    else if (st === 'waiting') waiting += 1;
    else if (st === 'running') running += 1;
  }
  return { error, waiting, running };
};
const groupRunningCount = group => groupLiveCounts(group).running;

function confirmRename(session) {
  closeMenu();
  renaming.value = session;
  renameDraft.value = session?.customTitle || session?.title || '';
  renameError.value = false;
  renameDialog.value?.showModal?.();
}

async function submitRename() {
  if (!renaming.value || renameBusy.value) return;
  const clean = renameDraft.value.trim();
  if (!renaming.value.remote && !clean) return;
  renameBusy.value = true;
  renameError.value = false;
  try {
    if (renaming.value.remote) {
      await renameRemote(renaming.value, clean);
    } else {
      await props.renameLocal(renaming.value.id, clean);
    }
    renameDialog.value?.close?.();
  } catch {
    renameError.value = true;
  } finally {
    renameBusy.value = false;
  }
}

function confirmDelete(session) {
  closeMenu();
  deleting.value = session;
  deleteError.value = false;
  deleteDialog.value?.showModal?.();
}

async function deleteConversation() {
  if (!deleting.value || deleteBusy.value) return;
  const { id, uid } = deleting.value;
  deleteBusy.value = true;
  deleteError.value = false;
  try {
    await props.deleteLocal(id);
    if (isPinned(uid)) togglePin(uid);
    deleteDialog.value?.close?.();
  } catch {
    deleteError.value = true;
  } finally {
    deleteBusy.value = false;
  }
}

async function handleMenuProjectChange(session, event) {
  await setProject(session, event);
  closeMenu();
}

function select(s) {
  closeMenu();
  emit(s.remote ? 'select-remote' : 'select-local', s.remote ? { node: s.node, session: s } : s.id);
}

const fullDate = s => (stamp(s) ? new Date(stamp(s)).toLocaleDateString() : t('sidebarTimeUnknown'));
const shortDate = s => {
  const ts = stamp(s);
  if (!ts) return '';
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date();
  const mm = String(d.getMonth() + 1).padStart(2, '0');
  const dd = String(d.getDate()).padStart(2, '0');
  if (d.getFullYear() === now.getFullYear()) return `${mm}/${dd}`;
  return `${String(d.getFullYear()).slice(-2)}/${mm}/${dd}`;
};
const toolLabel = s => (s.remote ? (s.toolLabel || s.tool_label || (s.harness === 'claude' || s.source_kind === 'claude_native' ? t('claudeAgent') : '')) : '');
const showNodeTag = s => Boolean((s.remote || hasConnectedNodes.value) && props.mode !== 'device');
const nodeShortLabel = s => (s.remote ? label(s.node) : s.device);
const rowTooltip = s => {
  const parts = [s.title];
  const meta = [nodeShortLabel(s), toolLabel(s), fullDate(s)].filter(Boolean).join(' · ');
  if (meta) parts.push(meta);
  if (s.workspace) parts.push(s.workspace);
  return parts.join('\n');
};
</script>

<template>
 <section class="directory" :class="{ 'directory-mobile-cards': compactMobile }" :aria-label="t('conversations')">
  <div v-if="!compactMobile || toolsOpen || activeFilterCount > 0 || loading" class="directory-status">
   <div class="directory-filter-bar">
    <button type="button" class="directory-mini-btn" :class="{active:filterOpen||activeFilterCount>0}" :aria-expanded="filterOpen" @click="filterOpen=!filterOpen">
     <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.9" aria-hidden="true"><path d="M4 6h16M7 12h10M10 18h4"/></svg>
     <span>{{t('filterToggleBtn')}}</span>
     <small v-if="activeFilterCount>0" class="filter-count-badge">{{activeFilterCount}}</small>
    </button>
    <button v-if="activeFilterCount>0" type="button" class="directory-filter-reset" @click="resetFilters">{{t('filterResetBtn')}}</button>
    <button v-if="activeCatalogProjects.length" type="button" class="directory-mini-btn" @click="emit('open-project-detail', null)">{{ t('manageProjects') }}</button>
   </div>
   <div v-if="hasConnectedNodes" class="directory-refresh-bar">
    <span v-if="loading" class="terminal-status-line" role="status"><span class="terminal-rod" aria-hidden="true">[{{rodFrame}}]</span><small v-if="totalCount>1" class="directory-progress-count">{{settledCount}}/{{totalCount}}</small></span>
    <button type="button" class="directory-mini-btn" :disabled="loading" @click="refresh">{{t('dshRefresh')}}</button>
   </div>
  </div>

  <div v-if="filterOpen" class="directory-filter-panel">
   <div v-if="hasConnectedNodes && filterOptions.nodes.length>1" class="filter-group">
    <span class="filter-label">{{t('filterNodesLabel')}}</span>
    <div class="filter-chips">
     <button type="button" class="filter-chip" :class="{active:selectedNodes.length===0}" @click="selectedNodes=[]">{{t('filterAllOption')}}</button>
     <button v-for="n in filterOptions.nodes" :key="n.key" type="button" class="filter-chip" :class="{active:selectedNodes.includes(n.key)}" @click="toggleNodeFilter(n.key)">{{n.label}} <small>{{n.count}}</small></button>
    </div>
   </div>
   <div v-if="filterOptions.harnesses.length>1" class="filter-group">
    <span class="filter-label">{{t('filterHarnessesLabel')}}</span>
    <div class="filter-chips">
     <button type="button" class="filter-chip" :class="{active:selectedHarnesses.length===0}" @click="selectedHarnesses=[]">{{t('filterAllOption')}}</button>
     <button v-for="h in filterOptions.harnesses" :key="h.key" type="button" class="filter-chip" :class="{active:selectedHarnesses.includes(h.key)}" @click="toggleHarnessFilter(h.key)">{{h.label}} <small>{{h.count}}</small></button>
    </div>
   </div>
   <div class="filter-select-grid">
    <label class="filter-select-field">
     <span>{{t('filterTopicLabel')}}</span>
     <select v-model="selectedTopic" :aria-label="t('filterTopicLabel')">
      <option value="all">{{t('filterTopicAll')}}</option>
      <option value="pinned">{{t('filterTopicPinned')}}</option>
      <option value="unlinked">{{t('filterTopicUnlinked')}}</option>
      <option v-for="tp in filterOptions.topics" :key="tp.key" :value="tp.key">{{tp.label}} ({{tp.count}})</option>
     </select>
    </label>
    <label class="filter-select-field">
     <span>{{t('filterSortLabel')}}</span>
     <select v-model="sortBy" :aria-label="t('filterSortLabel')">
      <option value="time_desc">{{t('filterSortTimeDesc')}}</option>
      <option value="time_asc">{{t('filterSortTimeAsc')}}</option>
      <option value="title_asc">{{t('filterSortTitleAsc')}}</option>
      <option v-if="hasConnectedNodes" value="node_asc">{{t('filterSortNodeAsc')}}</option>
      <option value="topic_asc">{{t('filterSortTopicAsc')}}</option>
     </select>
    </label>
   </div>
   <div v-if="ryWorkCount > 0 || showRyWorkSessions" class="filter-group">
    <div class="filter-chips">
     <button type="button" class="filter-chip" :class="{active:showRyWorkSessions}" @click="showRyWorkSessions=!showRyWorkSessions">{{t('filterShowRyWorkSessions',{count:ryWorkCount})}}</button>
    </div>
   </div>
  </div>

  <p v-for="failure in failures" :key="failure.id" class="directory-failure-note" role="status">{{t('directoryPathFailed',{name:failure.name,url:failure.url})}} <span v-if="failure.cached">{{t('directoryCacheRetained')}}</span></p>
  <p v-if="associationError" class="directory-failure-note" role="alert">{{associationError}}</p>

  <template v-for="group in groups" :key="group.key">
   <details
    v-if="group.isTestGroup || group.isUnassignedGroup || group.isUngroupedGroup || group.isRecentGroup || group.name"
    :class="['directory-group', { 'directory-test-group': group.isTestGroup || group.isUnassignedGroup || group.isUngroupedGroup }]"
    :open="group.isTestGroup || group.isUnassignedGroup || group.isUngroupedGroup ? (!!search || (group.isUngroupedGroup && activeFilterCount > 0)) : (!!search || group.isRecentGroup || mode==='recent' || mode==='device' || mode==='smart' || activeFilterCount>0)"
   >
    <summary :title="group.isRecentGroup ? t('modeRecentGroupTitle') : group.fullName">
     <span class="directory-heading" :class="{ 'test-heading': group.isTestGroup || group.isUnassignedGroup || group.isUngroupedGroup }">
      <svg v-if="group.isTestGroup || group.isUnassignedGroup || group.isUngroupedGroup" aria-hidden="true" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="4" rx="1"/><path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/></svg>
      <svg v-else-if="groupIconKind(group, mode)==='project'" aria-hidden="true" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/></svg>
      <svg v-else-if="groupIconKind(group, mode)==='phone'" aria-hidden="true" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="2" width="12" height="20" rx="2.5"/><path d="M10 18h4"/></svg>
      <svg v-else-if="groupIconKind(group, mode)==='cloud'" aria-hidden="true" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 19h11a4.5 4.5 0 0 0 .7-8.95A5.5 5.5 0 0 0 7.4 8.5 4 4 0 0 0 6.5 19Z"/></svg>
      <svg v-else aria-hidden="true" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6"><rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8M12 17v4"/></svg>
      <span class="directory-heading-name">{{ group.isTestGroup ? t('testAndScratchSessions') : group.isUngroupedGroup ? t('ungroupedConversations') : group.isUnassignedGroup ? t('unassignedExplorations') : group.isRecentGroup ? t('modeRecentGroupTitle') : group.name }}</span>
      <small class="directory-heading-count">{{group.items.length}}</small>
      <span v-if="groupLiveCounts(group).error>0" class="group-live-pill is-error" :title="t('sessionErrorShort')"><span class="session-live-dot state-error" aria-hidden="true"></span>{{groupLiveCounts(group).error}}</span>
      <span v-if="groupLiveCounts(group).waiting>0" class="group-live-pill is-waiting" :title="t('sessionWaitingShort')"><span class="session-live-dot state-waiting" aria-hidden="true"></span>{{groupLiveCounts(group).waiting}}</span>
      <span v-if="groupLiveCounts(group).running>0" class="group-live-pill is-running" :title="t('sessionRunningShort')"><span class="session-live-dot state-running" aria-hidden="true"></span>{{groupLiveCounts(group).running}}</span>
      <span v-if="group.projectId" class="directory-group-actions">
       <button type="button" class="dir-ghost-btn" :title="t('newConversation')" :aria-label="t('newConversation')" @click.stop.prevent="emit('create-in-project', group.projectId)">
        <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>
       </button>
       <button type="button" class="dir-ghost-btn" :title="t('projectDetail')" :aria-label="t('projectDetail')" @click.stop.prevent="emit('open-project-detail', group.projectId)">
        <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 16v-4M12 8h.01"/></svg>
       </button>
       <button v-if="canManageProjects()" type="button" class="dir-ghost-btn" data-dir-project-menu-trigger :title="t('projectActionsMore')" :aria-label="t('projectActionsMore')" @click.stop.prevent="openProjectMenu(group, $event)">
        <svg viewBox="0 0 24 24" width="13" height="13" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="19" cy="12" r="1.6"/></svg>
       </button>
      </span>
     </span>
    </summary>
    <div class="directory-children">
     <div
      v-for="s in group.items"
      :key="s.uid"
      class="directory-compact-row"
      :class="{ active: isSessionActive(s), 'is-running': sessionLiveState(s) === 'running', 'is-waiting': sessionLiveState(s) === 'waiting', 'is-error': sessionLiveState(s) === 'error', 'menu-open': menuSession?.uid === s.uid }"
      :title="rowTooltip(s)"
      @click="select(s)"
     >
      <span v-if="s.remote && toolLabel(s)" class="dir-row-ico">
       <HarnessIcon :class="{'tool-disabled':s.execution_enabled===false}" :title="s.execution_enabled===false?t('toolPolicyDisabled'):undefined" :session="s" :label="toolLabel(s)" />
      </span>
      <span class="dir-row-title">{{ s.title }}</span>
      <span v-if="sessionLiveState(s)" class="session-live-dot" :class="`state-${sessionLiveState(s)}`" :title="sessionLiveTooltip(s)" aria-hidden="true"></span>
      <span v-if="isPinned(s.uid)" class="dir-pin-mark" :title="t('unpinSessionLabel')" aria-hidden="true">
       <svg viewBox="0 0 24 24" width="11" height="11" fill="currentColor"><path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z"/></svg>
      </span>
      <span class="dir-row-meta">
       <span v-if="isSessionOrchestrated(s)" class="dir-orch-badge" :title="t('dirOrchestratedTooltip')">{{ t('dirOrchestratedBadge') }}</span>
       <template v-if="s.remote || hasConnectedNodes"><span v-if="mode !== 'device'" class="node-tag-pill">{{ nodeShortLabel(s) }}</span></template>
       <span v-if="shortDate(s)" class="dir-row-date">{{ shortDate(s) }}</span>
      </span>
      <span class="dir-hover-actions" @click.stop>
       <button v-if="canRename(s)" type="button" class="dir-ghost-btn" :title="t('renameSessionAction')" :aria-label="t('renameSessionLabel', { title: s.title })" @click="confirmRename(s)">
        <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4Z"/></svg>
       </button>
       <button type="button" class="dir-ghost-btn" :class="{ pinned: isPinned(s.uid) }" :title="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" :aria-label="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" @click="togglePin(s.uid)">
        <svg viewBox="0 0 24 24" width="12" height="12" aria-hidden="true"><path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" :fill="isPinned(s.uid)?'currentColor':'none'" stroke="currentColor" stroke-width="1.9"/></svg>
       </button>
       <button v-if="(s.remote && linksAvailable) || (!s.remote && s.can_delete)" type="button" class="dir-ghost-btn" data-dir-menu-trigger :title="t('sessionActionsMore')" :aria-label="t('sessionActionsMore')" @click="openSessionMenu(s, $event, 'popover')">
        <svg viewBox="0 0 24 24" width="13" height="13" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="19" cy="12" r="1.6"/></svg>
       </button>
      </span>
      <button type="button" class="dir-touch-more" data-dir-menu-trigger :title="t('sessionActionsMore')" :aria-label="t('sessionActionsMore')" @click.stop="openSessionMenu(s, $event, 'sheet')">
       <svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="19" cy="12" r="1.7"/></svg>
      </button>
     </div>
    </div>
   </details>

   <template v-else>
    <div
     v-for="s in group.items"
     :key="s.uid"
     class="directory-compact-row standalone-row"
     :class="{ active: isSessionActive(s), 'is-running': sessionLiveState(s) === 'running', 'is-waiting': sessionLiveState(s) === 'waiting', 'is-error': sessionLiveState(s) === 'error', 'menu-open': menuSession?.uid === s.uid }"
     :title="rowTooltip(s)"
     @click="select(s)"
    >
     <span v-if="s.remote && toolLabel(s)" class="dir-row-ico">
      <HarnessIcon :class="{'tool-disabled':s.execution_enabled===false}" :title="s.execution_enabled===false?t('toolPolicyDisabled'):undefined" :session="s" :label="toolLabel(s)" />
     </span>
     <span class="dir-row-title">{{ s.title }}</span>
     <span v-if="sessionLiveState(s)" class="session-live-dot" :class="`state-${sessionLiveState(s)}`" :title="sessionLiveTooltip(s)" aria-hidden="true"></span>
     <span v-if="isPinned(s.uid)" class="dir-pin-mark" :title="t('unpinSessionLabel')" aria-hidden="true">
      <svg viewBox="0 0 24 24" width="11" height="11" fill="currentColor"><path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z"/></svg>
     </span>
     <span class="dir-row-meta">
      <span v-if="isSessionOrchestrated(s)" class="dir-orch-badge" :title="t('dirOrchestratedTooltip')">{{ t('dirOrchestratedBadge') }}</span>
      <template v-if="s.remote || hasConnectedNodes"><span v-if="mode !== 'device'" class="node-tag-pill">{{ nodeShortLabel(s) }}</span></template>
      <span v-if="shortDate(s)" class="dir-row-date">{{ shortDate(s) }}</span>
     </span>
     <span class="dir-hover-actions" @click.stop>
      <button v-if="canRename(s)" type="button" class="dir-ghost-btn" :title="t('renameSessionAction')" :aria-label="t('renameSessionLabel', { title: s.title })" @click="confirmRename(s)">
       <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.121 2.121 0 1 1 3 3L7 19l-4 1 1-4Z"/></svg>
      </button>
      <button type="button" class="dir-ghost-btn" :class="{ pinned: isPinned(s.uid) }" :title="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" :aria-label="t(isPinned(s.uid)?'unpinSessionLabel':'pinSessionLabel')" @click="togglePin(s.uid)">
       <svg viewBox="0 0 24 24" width="12" height="12" aria-hidden="true"><path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" :fill="isPinned(s.uid)?'currentColor':'none'" stroke="currentColor" stroke-width="1.9"/></svg>
      </button>
      <button v-if="(s.remote && linksAvailable) || (!s.remote && s.can_delete)" type="button" class="dir-ghost-btn" data-dir-menu-trigger :title="t('sessionActionsMore')" :aria-label="t('sessionActionsMore')" @click="openSessionMenu(s, $event, 'popover')">
       <svg viewBox="0 0 24 24" width="13" height="13" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.6"/><circle cx="12" cy="12" r="1.6"/><circle cx="19" cy="12" r="1.6"/></svg>
      </button>
     </span>
     <button type="button" class="dir-touch-more" data-dir-menu-trigger :title="t('sessionActionsMore')" :aria-label="t('sessionActionsMore')" @click.stop="openSessionMenu(s, $event, 'sheet')">
      <svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="19" cy="12" r="1.7"/></svg>
     </button>
    </div>
   </template>
  </template>

  <details v-if="legacy.length" class="directory-group directory-test-group" :open="!!search">
   <summary><span class="directory-heading test-heading"><span class="directory-heading-name">{{t('sidebarLegacy',{count:legacy.length})}}</span></span></summary>
   <div class="directory-children">
    <div v-for="s in legacy" :key="s.uid" class="directory-compact-row" @click="select(s)">
     <span class="dir-row-title">{{s.title}}</span>
     <span class="dir-row-meta"><span class="dir-row-date">{{shortDate(s)}}</span></span>
    </div>
   </div>
  </details>

  <!-- Desktop Popover Menu -->
  <Teleport to="body">
   <div v-if="menuSession && menuMode === 'popover'" class="dir-popover-menu" :style="menuPos" role="menu">
    <template v-if="menuSession.remote && linksAvailable">
     <div class="dir-pop-label">{{ t('projectLinkLabel') }}</div>
     <select class="dir-pop-select" :aria-label="t('projectLinkLabel')" :disabled="linking" :value="selectableProjectValue(menuSession)" @change="handleMenuProjectChange(menuSession, $event)">
      <option value="">{{ t('projectLinkNone') }}</option>
      <option :value="TEST_ARCHIVE_PROJECT_ID">{{ t('testAndScratchSessions') }}</option>
      <option v-for="p in activeCatalogProjects" :key="p.id" :value="p.id">{{ p.title }}</option>
     </select>
    </template>
    <div v-if="menuSession.remote && linksAvailable && (canRename(menuSession) || (!menuSession.remote && menuSession.can_delete))" class="dir-pop-sep"></div>
    <button v-if="canRename(menuSession)" type="button" class="dir-pop-item" @click="confirmRename(menuSession)">{{ t('renameSessionAction') }}</button>
    <button type="button" class="dir-pop-item" @click="togglePin(menuSession.uid); closeMenu()">{{ t(isPinned(menuSession.uid) ? 'unpinSessionLabel' : 'pinSessionLabel') }}</button>
    <template v-if="!menuSession.remote && menuSession.can_delete">
     <div class="dir-pop-sep"></div>
     <button type="button" class="dir-pop-item danger" :disabled="menuSession.has_running_execution" @click="confirmDelete(menuSession)">{{ t(menuSession.has_running_execution ? 'localConversationDeleteBusy' : 'localConversationDelete') }}</button>
    </template>
   </div>
  </Teleport>

  <!-- Touch Bottom Action Sheet -->
  <Teleport to="body">
   <div v-if="menuSession && menuMode === 'sheet'" class="dir-sheet-backdrop" @click.self="closeMenu">
    <div class="dir-mobile-sheet" role="dialog" :aria-label="t('sessionActionsMore')">
     <div class="dir-sheet-handle" aria-hidden="true"></div>
     <div class="dir-sheet-title">{{ menuSession.title }}</div>
     <template v-if="menuSession.remote && linksAvailable">
      <div class="dir-pop-label">{{ t('projectLinkLabel') }}</div>
      <select class="dir-pop-select" :aria-label="t('projectLinkLabel')" :disabled="linking" :value="selectableProjectValue(menuSession)" @change="handleMenuProjectChange(menuSession, $event)">
       <option value="">{{ t('projectLinkNone') }}</option>
       <option :value="TEST_ARCHIVE_PROJECT_ID">{{ t('testAndScratchSessions') }}</option>
       <option v-for="p in activeCatalogProjects" :key="p.id" :value="p.id">{{ p.title }}</option>
      </select>
     </template>
     <button v-if="canRename(menuSession)" type="button" class="dir-pop-item" @click="confirmRename(menuSession)">{{ t('renameSessionAction') }}</button>
     <button type="button" class="dir-pop-item" @click="togglePin(menuSession.uid); closeMenu()">{{ t(isPinned(menuSession.uid) ? 'unpinSessionLabel' : 'pinSessionLabel') }}</button>
     <template v-if="!menuSession.remote && menuSession.can_delete">
      <div class="dir-pop-sep"></div>
      <button type="button" class="dir-pop-item danger" :disabled="menuSession.has_running_execution" @click="confirmDelete(menuSession)">{{ t(menuSession.has_running_execution ? 'localConversationDeleteBusy' : 'localConversationDelete') }}</button>
     </template>
    </div>
   </div>
  </Teleport>

  <!-- Project Management Popover / Mobile Sheet -->
  <Teleport to="body">
   <div v-if="projectMenuGroup && projectMenuMode === 'popover'" class="dir-popover-menu" :style="projectMenuPos" role="menu">
    <button v-if="typeof props.renameProject === 'function'" type="button" class="dir-pop-item" @click="confirmProjectRename(projectMenuGroup)">{{ t('projectRenameAction') }}</button>
    <button v-if="typeof props.mergeProjects === 'function' && mergeTargetOptions(projectMenuGroup.projectId).length > 0" type="button" class="dir-pop-item" @click="confirmProjectMerge(projectMenuGroup)">{{ t('projectMergeAction') }}</button>
    <button v-if="typeof props.archiveProject === 'function'" type="button" class="dir-pop-item" @click="handleProjectArchive(projectMenuGroup)">{{ t('projectArchiveAction') }}</button>
    <template v-if="typeof props.deleteProject === 'function'">
     <div class="dir-pop-sep"></div>
     <button type="button" class="dir-pop-item danger" @click="confirmProjectDelete(projectMenuGroup)">{{ t('projectDeleteAction') }}</button>
    </template>
   </div>
  </Teleport>

  <Teleport to="body">
   <div v-if="projectMenuGroup && projectMenuMode === 'sheet'" class="dir-sheet-backdrop" @click.self="closeProjectMenu">
    <div class="dir-mobile-sheet" role="dialog" :aria-label="t('projectActionsMore')">
     <div class="dir-sheet-handle" aria-hidden="true"></div>
     <div class="dir-sheet-title">{{ projectMenuGroup.fullName || projectMenuGroup.name }}</div>
     <button v-if="typeof props.renameProject === 'function'" type="button" class="dir-pop-item" @click="confirmProjectRename(projectMenuGroup)">{{ t('projectRenameAction') }}</button>
     <button v-if="typeof props.mergeProjects === 'function' && mergeTargetOptions(projectMenuGroup.projectId).length > 0" type="button" class="dir-pop-item" @click="confirmProjectMerge(projectMenuGroup)">{{ t('projectMergeAction') }}</button>
     <button v-if="typeof props.archiveProject === 'function'" type="button" class="dir-pop-item" @click="handleProjectArchive(projectMenuGroup)">{{ t('projectArchiveAction') }}</button>
     <template v-if="typeof props.deleteProject === 'function'">
      <div class="dir-pop-sep"></div>
      <button type="button" class="dir-pop-item danger" @click="confirmProjectDelete(projectMenuGroup)">{{ t('projectDeleteAction') }}</button>
     </template>
    </div>
   </div>
  </Teleport>

  <dialog ref="projectRenameDialog" class="directory-delete-dialog directory-rename-dialog" :aria-label="t('projectRenameTitle')"
    @cancel="projectRenameBusy && $event.preventDefault()" @close="projectRenaming = null">
   <form @submit.prevent="submitProjectRename">
    <h3>{{ t('projectRenameTitle') }}</h3>
    <input v-model="projectRenameDraft" type="text" maxlength="256" class="directory-rename-input" :placeholder="t('projectRenamePlaceholder')" :disabled="projectRenameBusy" autofocus />
    <p v-if="projectRenameError" role="alert">{{ t('projectRenameFailed') }}</p>
    <div class="directory-delete-actions">
     <button type="button" :disabled="projectRenameBusy" @click="projectRenameDialog.close()">{{ t('cancelAction') }}</button>
     <button type="submit" :disabled="projectRenameBusy || !projectRenameDraft.trim()">{{ t('renameSessionSave') }}</button>
    </div>
   </form>
  </dialog>

  <dialog ref="projectMergeDialog" class="directory-delete-dialog directory-rename-dialog" :aria-label="t('projectMergeTitle')"
    @cancel="projectMergeBusy && $event.preventDefault()" @close="projectMerging = null">
   <form @submit.prevent="submitProjectMerge">
    <h3>{{ t('projectMergeTitle') }}</h3>
    <p class="directory-rename-hint">{{ t('projectMergeDesc', { title: projectMerging?.fullName || projectMerging?.name || '' }) }}</p>
    <label class="dir-pop-label">{{ t('projectMergeTargetLabel') }}</label>
    <select v-model="projectMergeTargetId" class="dir-pop-select" :disabled="projectMergeBusy">
     <option v-for="p in mergeTargetOptions(projectMerging?.projectId)" :key="p.id" :value="p.id">{{ p.title }}</option>
    </select>
    <p v-if="projectMergeError" role="alert">{{ t('projectMergeFailed') }}</p>
    <div class="directory-delete-actions">
     <button type="button" :disabled="projectMergeBusy" @click="projectMergeDialog.close()">{{ t('cancelAction') }}</button>
     <button type="submit" :disabled="projectMergeBusy || !projectMergeTargetId">{{ t('projectMergeConfirm') }}</button>
    </div>
   </form>
  </dialog>

  <dialog ref="projectDeleteDialog" class="directory-delete-dialog" :aria-label="t('projectDeleteTitle')"
    @cancel="projectDeleteBusy && $event.preventDefault()" @close="projectDeleting = null">
   <form @submit.prevent="submitProjectDelete">
    <h3>{{ t('projectDeleteTitle') }}</h3>
    <p>{{ (projectDeleting?.items?.length || 0) > 0 ? t('projectDeleteConfirmWithItems', { title: projectDeleting?.fullName || projectDeleting?.name || '', count: projectDeleting?.items?.length || 0 }) : t('projectDeleteConfirmEmpty', { title: projectDeleting?.fullName || projectDeleting?.name || '' }) }}</p>
    <p v-if="projectDeleteError" role="alert">{{ t('projectDeleteFailed') }}</p>
    <div class="directory-delete-actions">
     <button type="button" autofocus :disabled="projectDeleteBusy" @click="projectDeleteDialog.close()">{{ t('cancelAction') }}</button>
     <button type="submit" class="directory-delete-confirm" :disabled="projectDeleteBusy">{{ t('projectDeleteConfirmBtn') }}</button>
    </div>
   </form>
  </dialog>

  <dialog ref="deleteDialog" class="directory-delete-dialog" :aria-label="t('localConversationDelete')"
    @cancel="deleteBusy && $event.preventDefault()" @close="deleting = null">
   <form @submit.prevent="deleteConversation">
    <h3>{{ t('localConversationDelete') }}</h3>
    <p>{{ t('localConversationDeleteConfirm', { title: deleting?.title || '' }) }}</p>
    <p v-if="deleteError" role="alert">{{ t('localConversationDeleteFailed') }}</p>
    <div class="directory-delete-actions">
     <button type="button" autofocus :disabled="deleteBusy" @click="deleteDialog.close()">{{ t('cancelAction') }}</button>
     <button type="submit" class="directory-delete-confirm" :disabled="deleteBusy">{{ t('localConversationDeleteAction') }}</button>
    </div>
   </form>
  </dialog>

  <dialog ref="renameDialog" class="directory-delete-dialog directory-rename-dialog" :aria-label="t('renameSessionTitle')"
    @cancel="renameBusy && $event.preventDefault()" @close="renaming = null">
   <form @submit.prevent="submitRename">
    <h3>{{ t('renameSessionTitle') }}</h3>
    <p class="directory-rename-hint">{{ t('renameSessionHint') }}<template v-if="renaming?.remote"> {{ t('renameSessionResetHint') }}</template></p>
    <input v-model="renameDraft" type="text" maxlength="256" class="directory-rename-input" :placeholder="renaming?.rawTitle || renaming?.title || t('sessionRenamePlaceholder')" :disabled="renameBusy" autofocus />
    <p v-if="renameError" role="alert">{{ t('renameSessionFailed') }}</p>
    <div class="directory-delete-actions">
     <button type="button" :disabled="renameBusy" @click="renameDialog.close()">{{ t('cancelAction') }}</button>
     <button type="submit" :disabled="renameBusy || (!renaming?.remote && !renameDraft.trim())">{{ t('renameSessionSave') }}</button>
    </div>
   </form>
  </dialog>
 </section>
</template>

<style scoped>
.tool-disabled { filter: grayscale(1); opacity: 0.45; }
.directory { min-width: 0; max-width: 100%; }

.directory-status {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  margin-bottom: 8px;
}
.directory-filter-bar, .directory-refresh-bar {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.directory-mini-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 24px;
  min-height: 0;
  padding: 0 7px;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: transparent;
  color: var(--text-secondary);
  font-size: 11px;
  cursor: pointer;
  transition: background-color 0.12s, color 0.12s, border-color 0.12s;
}
.directory-mini-btn:hover:not(:disabled) {
  background: var(--bg-secondary);
  color: var(--text-primary);
}
.directory-mini-btn.active {
  color: var(--text-primary);
  border-color: var(--accent-primary);
}
.filter-count-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 15px;
  height: 15px;
  padding: 0 4px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  color: var(--bg-primary);
  background: var(--accent-primary);
}
.directory-filter-reset {
  padding: 2px 6px;
  min-height: 0;
  font-size: 11px;
  border: 0;
  color: var(--text-secondary);
  background: transparent;
  cursor: pointer;
}
.directory-filter-panel {
  margin: 6px 0 8px;
  padding: 8px;
  border-radius: 8px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-color);
  display: flex;
  flex-direction: column;
  gap: 7px;
}
.filter-group { display: flex; flex-direction: column; gap: 4px; }
.filter-label { font-size: 11px; font-weight: 600; color: var(--text-secondary); }
.filter-chips { display: flex; flex-wrap: wrap; gap: 4px; }
.filter-chip {
  padding: 2px 8px;
  min-height: 22px;
  border-radius: 999px;
  font-size: 11px;
  border: 1px solid var(--border-color);
  color: var(--text-secondary);
  background: var(--bg-primary);
  cursor: pointer;
}
.filter-chip.active {
  color: var(--text-primary);
  border-color: var(--accent-primary);
  font-weight: 600;
}
.filter-select-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 6px; }
.filter-select-field { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
.filter-select-field span { font-size: 11px; font-weight: 600; color: var(--text-secondary); }
.filter-select-field select {
  width: 100%;
  min-height: 26px;
  padding: 2px 6px;
  font-size: 11px;
  color: var(--text-primary);
  background: var(--bg-primary);
  border: 1px solid var(--border-color);
  border-radius: 6px;
}
.directory-failure-note {
  margin: 4px 0;
  font-size: 11px;
  color: var(--text-secondary);
  line-height: 1.4;
  overflow-wrap: anywhere;
}

/* Unified Visual Hierarchy: Project Groups (outer rhythm) > Session Rows (inner rhythm) */
.directory-group { margin-top: 2px; }
.directory-group + .directory-group { margin-top: 6px; }
.directory-group[open] { margin-bottom: 6px; }
.directory-group > summary {
  cursor: pointer;
  padding: 4px 6px;
  min-height: 34px;
  border-radius: 8px;
  color: var(--text-secondary);
  list-style: none;
  display: flex;
  align-items: center;
  transition: background-color 0.12s, color 0.12s;
}
.directory-group > summary::-webkit-details-marker { display: none; }
.directory-group > summary::marker { content: ''; }
.directory-group > summary:hover {
  background: var(--bg-secondary);
  color: var(--text-primary);
}
.directory-group[open] > summary .directory-heading {
  color: var(--text-primary);
}
.directory-heading {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  min-height: 24px;
  min-width: 0;
  font-size: 13.5px;
  font-weight: 500;
  color: var(--text-secondary);
  transition: color 0.12s;
}
.directory-group > summary:hover .directory-heading {
  color: var(--text-primary);
}
.directory-heading svg { width: 15px; height: 15px; flex-shrink: 0; color: var(--text-secondary); }
.directory-heading-name {
  min-width: 0;
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.directory-heading-count {
  flex-shrink: 0;
  font-size: 11.5px;
  font-weight: 400;
  color: var(--text-tertiary, var(--text-secondary));
  opacity: 0.72;
  font-variant-numeric: tabular-nums;
}
.directory-group-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
}
@media (hover: hover) and (pointer: fine) {
  .directory-group-actions { opacity: 0; transition: opacity 0.12s; }
  .directory-group > summary:hover .directory-group-actions,
  .directory-group > summary:focus-within .directory-group-actions { opacity: 1; }
}
.directory-test-group > summary { opacity: 0.78; }
.directory-test-group > summary:hover { opacity: 1; }

.directory-children {
  margin-inline-start: 0;
  padding-inline-start: 16px;
  padding-bottom: 4px;
  margin-top: 2px;
  border-inline-start: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

/* Session Row: crisp 13.5px desktop / 14px touch, tighter pitch than project groups */
.directory-compact-row {
  display: flex;
  align-items: center;
  gap: 7px;
  height: 32px;
  padding: 0 8px;
  border-radius: 8px;
  cursor: pointer;
  color: var(--text-primary);
  background: transparent;
  min-width: 0;
  transition: background-color 0.12s;
}
.directory-compact-row.standalone-row { margin-top: 2px; }
.directory-compact-row:hover { background: var(--bg-secondary); }
.directory-compact-row.active {
  background: var(--bg-tertiary, var(--accent-soft, var(--bg-secondary)));
}
.directory-compact-row.active .dir-row-title {
  font-weight: 500;
  color: var(--text-primary);
}
.dir-row-ico {
  width: 15px;
  height: 15px;
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--text-secondary);
}
.dir-row-ico :deep(svg),
.dir-row-ico :deep(img) {
  width: 14px;
  height: 14px;
}
.dir-row-title {
  flex: 1;
  min-width: 0;
  font-size: 13.5px;
  line-height: 1.35;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dir-pin-mark {
  display: inline-flex;
  align-items: center;
  color: var(--accent-primary);
  flex-shrink: 0;
}
.dir-row-meta {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex-shrink: 0;
  font-size: 11px;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}
.dir-row-date {
  opacity: 0.65;
}
.node-tag-pill {
  display: inline-flex;
  align-items: center;
  padding: 1px 5px;
  border-radius: 4px;
  font-size: 10.5px;
  font-weight: 500;
  line-height: 1.3;
  background: var(--bg-secondary);
  color: var(--text-secondary);
  opacity: 0.85;
  flex-shrink: 0;
}
.directory-compact-row:hover .node-tag-pill,
.directory-compact-row.active .node-tag-pill {
  background: var(--bg-primary);
  opacity: 1;
}

.dir-ghost-btn {
  width: 24px;
  height: 24px;
  min-width: 0;
  min-height: 0;
  padding: 0;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}
.dir-ghost-btn:hover {
  background: var(--bg-tertiary, var(--bg-primary));
  color: var(--text-primary);
}
.dir-ghost-btn.pinned { color: var(--accent-primary); }

.dir-hover-actions {
  display: none;
  align-items: center;
  gap: 1px;
  flex-shrink: 0;
}
.dir-touch-more {
  display: none;
  width: 28px;
  height: 28px;
  min-width: 0;
  min-height: 0;
  padding: 0;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}

@media (hover: hover) and (pointer: fine) {
  .directory-compact-row:hover .dir-row-meta,
  .directory-compact-row.menu-open .dir-row-meta { display: none; }
  .directory-compact-row:hover .dir-hover-actions,
  .directory-compact-row.menu-open .dir-hover-actions { display: inline-flex; }
}
@media (hover: none), (pointer: coarse), (max-width: 767px) {
  .directory-group + .directory-group { margin-top: 8px; }
  .directory-group[open] { margin-bottom: 8px; }
  .directory-group > summary { min-height: 40px; padding: 5px 6px; }
  .directory-heading { font-size: 14px; }
  .directory-children { gap: 2px; padding-inline-start: 14px; }
  .directory-compact-row { height: 36px; padding: 0 8px; }
  .dir-row-title { font-size: 14px; }
  .dir-row-date { display: none; }
  .dir-touch-more { display: inline-flex; }
  .dir-hover-actions { display: none !important; }
}

/* Dialogs */
.directory-rename-dialog form { display: flex; flex-direction: column; gap: 10px; }
.directory-rename-hint { margin: 0; font-size: 12px; color: var(--text-secondary); line-height: 1.45; }
.directory-rename-input {
  width: 100%;
  box-sizing: border-box;
  min-height: 36px;
  padding: 6px 10px;
  border: 1px solid var(--border-color);
  border-radius: 8px;
  background: var(--bg-secondary);
  color: var(--text-primary);
  font-size: 13px;
}
.directory-delete-dialog {
  width: min(24rem, calc(100vw - 2rem));
  box-sizing: border-box;
  padding: 1rem;
  border: 1px solid var(--border-color);
  border-radius: 10px;
  background: var(--bg-primary);
  color: var(--text-primary);
}
.directory-delete-dialog h3 { margin: 0; }
.directory-delete-actions { display: flex; justify-content: flex-end; gap: 8px; }
.directory-delete-confirm { color: var(--color-error); }
</style>

<style>
.dir-popover-menu {
  position: fixed;
  z-index: 1200;
  width: 216px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-color);
  border-radius: 10px;
  box-shadow: 0 12px 30px color-mix(in srgb, var(--bg-root, var(--bg-primary)) 60%, transparent);
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.dir-pop-label {
  font-size: 11px;
  color: var(--text-secondary);
  padding: 4px 8px 2px;
}
.dir-pop-select {
  width: calc(100% - 12px);
  margin: 2px 6px 4px;
  height: 28px;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: 12px;
  padding: 0 6px;
}
.dir-pop-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 7px 9px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--text-primary);
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}
.dir-pop-item:hover:not(:disabled) { background: var(--bg-tertiary, var(--bg-primary)); }
.dir-pop-item:disabled { opacity: 0.45; cursor: not-allowed; }
.dir-pop-item.danger { color: var(--color-error); }
.dir-pop-sep { height: 1px; background: var(--border-color); margin: 4px 2px; }

.dir-sheet-backdrop {
  position: fixed;
  inset: 0;
  z-index: 1200;
  background: color-mix(in srgb, var(--bg-root, var(--bg-primary)) 55%, transparent);
  display: flex;
  align-items: flex-end;
  justify-content: center;
}
.dir-mobile-sheet {
  width: min(420px, 100%);
  background: var(--bg-secondary);
  border-top-left-radius: 16px;
  border-top-right-radius: 16px;
  border: 1px solid var(--border-color);
  padding: 12px 14px calc(env(safe-area-inset-bottom, 0px) + 18px);
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.dir-sheet-handle {
  width: 36px;
  height: 4px;
  border-radius: 999px;
  background: var(--text-secondary);
  opacity: 0.45;
  margin: 0 auto 8px;
}
.dir-sheet-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text-primary);
  padding: 2px 6px 8px;
  border-bottom: 1px solid var(--border-color);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
