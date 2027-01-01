<script setup>
import { computed, onUnmounted, reactive, ref } from 'vue';

import MessageContent from '../components/MessageContent.vue';
import ArtifactRevisionReview from '../components/ArtifactRevisionReview.vue';
import HtmlDeliveryReviewPanel from '../components/HtmlDeliveryReviewPanel.vue';
import { buildTaskReviewVersions } from '../artifact-review-contract.mjs';
import { useI18n } from 'vue-i18n';

const props = defineProps({
  settingsOnly: {type:Boolean, default:false},
  projectFilterId: { type: String, default: '' },
  readiness: {
    type: Object,
    default: null,
  },
  catalog: {
    type: Object,
    default: null,
  },
  schedules: {
    type: Array,
    default: () => [],
  },
  activeSessionId: {
    type: String,
    default: null,
  },
  activeMainRole: {
    type: Object,
    default: () => ({}),
  },
  onlineState: {
    type: Object,
    default: () => ({}),
  },
  remoteNodes: {
    type: Array,
    default: () => [],
  },
  pairedOnline: {
    type: Boolean,
    default: false,
  },
  moveConversation: {
    type: Function,
    default: null,
  },
  renameProject: {
    type: Function,
    default: null,
  },
  archiveProject: {
    type: Function,
    default: null,
  },
  deleteProject: {
    type: Function,
    default: null,
  },
  mergeProjects: {
    type: Function,
    default: null,
  },
  listArchivedProjects: {
    type: Function,
    default: null,
  },
});

const emit = defineEmits([
  'open-conversation',
  'move-conversation',
  'create-project',
  'create-conversation',
  'open-settings-tab',
  'create-project-todo',
  'toggle-todo-status',
  'start-todo-session',
  'online-begin-pairing',
  'online-exchange-pairing',
  'online-refresh',
  'online-revoke',
  'online-select-project',
  'online-update-origin',
  'online-save-node',
  'online-load-more-messages',
  'online-submit-operation',
]);

const { t } = useI18n();
const newProjectTitle = ref('');
const showNewProjectForm = ref(false);
const showCloudConfig = ref(false);
const directNodeToken = ref('');
const projectTodoInputs = reactive({});
const onlineTaskPrompts = reactive({});

function submitOnlineOperation(projectId, task, operationKind = 'continue_task') {
  const key = task?.id || projectId;
  const prompt = (onlineTaskPrompts[key] || '').trim();
  if (!prompt && operationKind === 'continue_task') return;
  emit('online-submit-operation', {
    operationKind,
    projectId,
    taskId: task?.id || null,
    prompt: prompt || null,
    parentVersionId: task?.latest_artifact_version_id || null,
  });
  onlineTaskPrompts[key] = '';
}

const showRevisionReview = ref(false);
const showHtmlDeliveryReview = ref(false);
const activeReviewProjectId = ref(null);
const revisionReviewTask = ref(null);
const revisionReviewVersions = ref([]);

function openTaskRevisionReview(projectId, task) {
  const snapshot = props.onlineState?.taskSnapshots?.[task?.id] || {};
  const vers = buildTaskReviewVersions(task, snapshot);
  activeReviewProjectId.value = projectId;
  revisionReviewTask.value = task;
  revisionReviewVersions.value = vers;
  showRevisionReview.value = true;
}

function handleDispatchRevision(payload) {
  emit('online-submit-operation', {
    kind: 'revise',
    operationKind: 'revise',
    projectId: activeReviewProjectId.value,
    taskId: revisionReviewTask.value?.id || null,
    artifactPath: payload.artifactPath,
    parentVersionId:
      payload.parentVersionId || revisionReviewTask.value?.latest_artifact_version_id || null,
    prompt: payload.instruction,
    claudePrompt: payload.instruction,
    annotations: payload.annotations,
  });
  showRevisionReview.value = false;
}

function handleApproveVersion(payload) {
  emit('online-submit-operation', {
    kind: 'review',
    operationKind: 'review',
    verdict: 'approved',
    projectId: activeReviewProjectId.value,
    taskId: revisionReviewTask.value?.id || null,
    versionId: payload.versionId,
    note: payload.note || null,
  });
  showRevisionReview.value = false;
}

function submitSaveNode() {
  emit('online-save-node', {
    origin: props.onlineState?.origin || '',
    token: directNodeToken.value.trim() || null,
  });
  directNodeToken.value = '';
}

function selectSyncedNode(node) {
  if (!node?.baseUrl) return;
  emit('online-save-node', {
    origin: node.baseUrl,
    token: node.token || null,
  });
}

const importedIds = computed(() => new Set(props.catalog?.imported_project_ids || []));
const projects = computed(() => (props.catalog?.projects || []).filter(p => !importedIds.value.has(p.id)));
const importedProjects = computed(() => (props.catalog?.projects || []).filter(p => importedIds.value.has(p.id)));
const conversations = computed(() => props.catalog?.conversations || []);
const deviceGroups = computed(() => (props.catalog?.device_groups || []).map(g => ({ ...g, conversations: g.conversations.filter(c => !importedIds.value.has(c.project_id)) })).filter(g => g.conversations.length));

const searchQuery = ref('');
const expandedProjects = reactive(props.projectFilterId ? { [props.projectFilterId]: true } : {});
const unassignedExpanded = ref(true);
const draggingConvId = ref(null);
const dragOverTargetId = ref(null);
const UNASSIGNED_DROP_KEY = '__unassigned__';

const directProviderReady = computed(
  () =>
    props.readiness?.mode === 'direct_provider' &&
    props.readiness?.execution_available === true,
);
const homePaired = computed(
  () => props.pairedOnline || props.readiness?.mode === 'home_configured',
);
const onlineConnected = computed(() => Boolean(props.onlineState?.connected));
const onlineProjects = computed(() => props.onlineState?.projects || []);
const onlineTasks = computed(() => props.onlineState?.tasks || []);
const onlineMessages = computed(() => props.onlineState?.messages || []);

function projectConversations(projectId) {
  return conversations.value.filter(c => c.project_id === projectId && !c.archived_at);
}

const unassignedConversations = computed(() => {
  const q = searchQuery.value.trim().toLocaleLowerCase();
  return conversations.value.filter(c => {
    if (!c || c.archived_at || c.project_id || String(c.id).startsWith('assistant:')) {
      return false;
    }
    if (!q) return true;
    return String(c.title || c.id).toLocaleLowerCase().includes(q);
  });
});

function projectTodos(projectId) {
  return (props.schedules || []).filter(
    s => s.project_id === projectId && s.kind !== 'event' && s.status !== 'cancelled',
  );
}

function pendingTodoCount(projectId) {
  return projectTodos(projectId).filter(s => s.status !== 'completed' && s.status !== 'done').length;
}

const sortedFilteredProjects = computed(() => {
  const q = searchQuery.value.trim().toLocaleLowerCase();
  const list = projects.value.filter(p => {
    if (!q) return true;
    const matchProj =
      String(p.title || '').toLocaleLowerCase().includes(q) ||
      String(p.directory_ref || '').toLocaleLowerCase().includes(q);
    const matchConv = projectConversations(p.id).some(c =>
      String(c.title || c.id).toLocaleLowerCase().includes(q),
    );
    return matchProj || matchConv;
  });
  return [...list].sort((a, b) => {
    if (props.projectFilterId && a.id !== b.id) {
      if (a.id === props.projectFilterId) return -1;
      if (b.id === props.projectFilterId) return 1;
    }
    const aActive = projectConversations(a.id).length + pendingTodoCount(a.id);
    const bActive = projectConversations(b.id).length + pendingTodoCount(b.id);
    if ((aActive > 0) !== (bActive > 0)) return bActive > 0 ? 1 : -1;
    if (aActive !== bActive) return bActive - aActive;
    const updDiff = (Number(b.updated_at) || 0) - (Number(a.updated_at) || 0);
    if (updDiff !== 0) return updDiff;
    return String(a.title || '').localeCompare(String(b.title || ''));
  });
});

function toggleProjectRow(projectId) {
  expandedProjects[projectId] = !expandedProjects[projectId];
}

const movingConvId = ref(null);
const moveError = ref('');
const dragGhost = ref(null);
let dragCandidate = null;

function stopPointerDrag() {
  if (typeof window !== 'undefined') {
    window.removeEventListener('pointermove', onPointerMove);
    window.removeEventListener('pointerup', onPointerUp);
    window.removeEventListener('pointercancel', onPointerUp);
  }
  dragCandidate = null;
  draggingConvId.value = null;
  dragOverTargetId.value = null;
  dragGhost.value = null;
}

function hitTestDropTarget(clientX, clientY) {
  if (typeof document === 'undefined' || typeof document.elementFromPoint !== 'function') {
    return null;
  }
  const el = document.elementFromPoint(clientX, clientY)?.closest?.('[data-drop-target]');
  return el?.dataset?.dropTarget || null;
}

function onPointerMove(event) {
  if (!dragCandidate) return;
  const dist = Math.hypot(event.clientX - dragCandidate.startX, event.clientY - dragCandidate.startY);
  if (!dragCandidate.active && dist < 6) return;
  dragCandidate.active = true;
  draggingConvId.value = dragCandidate.conv.id;
  dragGhost.value = {
    title: dragCandidate.conv.title || dragCandidate.conv.id,
    x: event.clientX,
    y: event.clientY,
  };
  dragOverTargetId.value = hitTestDropTarget(event.clientX, event.clientY);
}

function onPointerUp(event) {
  const candidate = dragCandidate;
  const dropKey = candidate?.active ? hitTestDropTarget(event.clientX, event.clientY) : null;
  stopPointerDrag();
  if (!candidate?.active || !dropKey) return;
  const targetProjectId = dropKey === UNASSIGNED_DROP_KEY ? null : dropKey;
  void performConversationMove(candidate.conv, targetProjectId);
}

function startPointerDrag(conv, event) {
  if (!conv?.id || movingConvId.value || (event.button !== undefined && event.button !== 0)) {
    return;
  }
  dragCandidate = {
    conv,
    startX: event.clientX,
    startY: event.clientY,
    active: false,
  };
  if (typeof window !== 'undefined') {
    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp);
    window.addEventListener('pointercancel', onPointerUp);
  }
}

async function performConversationMove(conv, targetProjectId, selectEl = null) {
  if (!conv?.id || movingConvId.value) {
    if (selectEl) selectEl.value = conv?.project_id || '';
    return;
  }
  const normalizedTarget = targetProjectId || null;
  if ((conv.project_id || null) === normalizedTarget) return;
  movingConvId.value = conv.id;
  moveError.value = '';
  try {
    let ok = true;
    if (typeof props.moveConversation === 'function') {
      const res = await props.moveConversation(conv.id, normalizedTarget);
      ok = Boolean(res?.ok);
    } else {
      emit('move-conversation', { conversationId: conv.id, projectId: normalizedTarget });
    }
    if (!ok) {
      moveError.value = t('ux2WorkMoveFailed');
      if (selectEl) selectEl.value = conv.project_id || '';
      return;
    }
    if (normalizedTarget) {
      expandedProjects[normalizedTarget] = true;
    } else {
      unassignedExpanded.value = true;
    }
  } catch {
    moveError.value = t('ux2WorkMoveFailed');
    if (selectEl) selectEl.value = conv.project_id || '';
  } finally {
    movingConvId.value = null;
  }
}

function handleMoveSelect(conv, event) {
  const selectEl = event?.target || null;
  const nextProjectId = selectEl?.value || '';
  void performConversationMove(conv, nextProjectId, selectEl);
}

onUnmounted(() => {
  stopPointerDrag();
});

function submitProjectTodo(projectId) {
  const text = (projectTodoInputs[projectId] || '').trim();
  if (!text) return;
  emit('create-project-todo', {
    projectId,
    title: text,
  });
  projectTodoInputs[projectId] = '';
}

function toggleProjectTodo(todo) {
  const nextStatus = todo.status === 'completed' ? 'scheduled' : 'completed';
  emit('toggle-todo-status', { id: todo.id, status: nextStatus });
}

function submitProject() {
  const title = newProjectTitle.value.trim();
  if (!title) return;
  const dup = projects.value.find(p => String(p.title || '').trim().toLowerCase() === title.toLowerCase());
  if (dup) {
    expandedProjects[dup.id] = true;
    showNewProjectForm.value = false;
    newProjectTitle.value = '';
    return;
  }
  emit('create-project', title);
  newProjectTitle.value = '';
  showNewProjectForm.value = false;
}

const projectActionBusyId = ref('');
const projectActionError = ref('');
const renamingProjId = ref('');
const renameProjDraft = ref('');
const mergingProjId = ref('');
const mergeTargetProjId = ref('');
const deletingProjId = ref('');
const archivedProjectsList = ref([]);
const archivedSectionOpen = ref(false);

async function loadArchivedProjects() {
  if (typeof props.listArchivedProjects !== 'function') return;
  archivedProjectsList.value = await props.listArchivedProjects();
}

function toggleArchivedSection() {
  archivedSectionOpen.value = !archivedSectionOpen.value;
  if (archivedSectionOpen.value) void loadArchivedProjects();
}

function startInlineRenameProject(proj) {
  renamingProjId.value = proj.id;
  renameProjDraft.value = proj.title || '';
  mergingProjId.value = '';
  deletingProjId.value = '';
  projectActionError.value = '';
}

async function confirmInlineRenameProject(projId) {
  const clean = renameProjDraft.value.trim();
  if (!clean || typeof props.renameProject !== 'function') return;
  projectActionBusyId.value = projId;
  projectActionError.value = '';
  try {
    await props.renameProject(projId, clean);
    renamingProjId.value = '';
  } catch {
    projectActionError.value = t('projectRenameFailed');
  } finally {
    projectActionBusyId.value = '';
  }
}

function startInlineMergeProject(proj) {
  const targets = projects.value.filter(p => p.id !== proj.id);
  if (!targets.length) return;
  mergingProjId.value = proj.id;
  mergeTargetProjId.value = targets[0].id;
  renamingProjId.value = '';
  deletingProjId.value = '';
  projectActionError.value = '';
}

async function confirmInlineMergeProject(projId) {
  if (!mergeTargetProjId.value || typeof props.mergeProjects !== 'function') return;
  projectActionBusyId.value = projId;
  projectActionError.value = '';
  try {
    await props.mergeProjects(projId, mergeTargetProjId.value);
    mergingProjId.value = '';
  } catch {
    projectActionError.value = t('projectMergeFailed');
  } finally {
    projectActionBusyId.value = '';
  }
}

async function handleInlineArchiveProject(projId, archived = true) {
  if (typeof props.archiveProject !== 'function') return;
  projectActionBusyId.value = projId;
  projectActionError.value = '';
  try {
    await props.archiveProject(projId, archived);
    if (archivedSectionOpen.value) void loadArchivedProjects();
  } catch {
    projectActionError.value = t('projectDeleteFailed');
  } finally {
    projectActionBusyId.value = '';
  }
}

async function confirmInlineDeleteProject(projId) {
  if (typeof props.deleteProject !== 'function') return;
  projectActionBusyId.value = projId;
  projectActionError.value = '';
  try {
    await props.deleteProject(projId);
    deletingProjId.value = '';
    if (archivedSectionOpen.value) void loadArchivedProjects();
  } catch {
    projectActionError.value = t('projectDeleteFailed');
  } finally {
    projectActionBusyId.value = '';
  }
}
</script>

<template>
  <section class="primary-view work-view" :aria-label="t('workViewTitle')">
    <!-- Clean Single-Row Toolbar -->
    <header v-if="!settingsOnly" class="ux2-work-toolbar">
      <input
        v-model="searchQuery"
        type="search"
        class="ux2-work-search"
        :placeholder="t('ux2WorkSearchPlaceholder', { count: projects.length })"
      />
      <div class="ux2-work-toolbar-actions">
        <button
          type="button"
          class="node-status-chip"
          :class="{ online: onlineConnected, active: showCloudConfig }"
          @click="showCloudConfig = !showCloudConfig"
        >
          <span class="status-dot" :class="{ online: onlineConnected }"></span>
          <span>{{ t('ux2CloudNodesBtn') }}</span>
        </button>
        <button
          type="button"
          class="compact-add-btn"
          :class="{ active: showHtmlDeliveryReview }"
          @click="showHtmlDeliveryReview = true"
        >
          {{ t('htmlGuardOpenBtn') }}
        </button>
        <button
          type="button"
          class="compact-add-btn"
          :class="{ active: showNewProjectForm }"
          @click="showNewProjectForm = !showNewProjectForm"
        >
          {{ t('workNewProjectBtn') }}
        </button>
      </div>
    </header>

    <div class="view-content-body">

      <!-- Collapsible New Project Drawer -->
      <form
        v-if="!settingsOnly && showNewProjectForm"
        class="quick-project-form hub-card"
        @submit.prevent="submitProject"
      >
        <input
          v-model="newProjectTitle"
          type="text"
          :placeholder="t('projectTitlePlaceholder')"
          required
        />
        <button type="submit" class="primary-action-btn" :disabled="!newProjectTitle.trim()">
          {{ t('create') }}
        </button>
      </form>

      <button v-if="settingsOnly" type="button" :aria-expanded="showCloudConfig" @click="showCloudConfig=!showCloudConfig">{{t('onlineSectionTitle')}}</button>
      <!-- Collapsible Cloud Node Pairing Drawer (Opened on demand from status strip) -->
      <section v-if="showCloudConfig || onlineState?.pairing" class="hub-card">
        <div class="hub-card-header">
          <div class="hub-card-title-group">
            <svg class="inline-svg" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z" />
            </svg>
            <h3>{{ t('onlineSectionTitle') }}</h3>
          </div>
          <button
            v-if="onlineConnected"
            type="button"
            class="mini-ghost-btn"
            :disabled="onlineState?.busy"
            @click="emit('online-revoke')"
          >
            {{ t('onlineDisconnectBtn') }}
          </button>
        </div>

        <div class="quick-project-form">
          <input
            :value="onlineState?.origin || ''"
            type="url"
            :placeholder="t('onlineOriginPlaceholder')"
            @input="emit('online-update-origin', $event.target.value)"
          />
          <button
            v-if="!onlineConnected"
            type="button"
            class="primary-action-btn"
            :disabled="onlineState?.busy"
            @click="emit('online-begin-pairing')"
          >
            {{ t('onlineConnectBtn') }}
          </button>
          <button
            v-else
            type="button"
            class="primary-action-btn"
            :disabled="onlineState?.busy"
            @click="emit('online-refresh')"
          >
            {{ t('onlineRefreshBtn') }}
          </button>
        </div>

        <div class="quick-project-form">
          <input
            v-model="directNodeToken"
            type="password"
            autocomplete="off"
            :placeholder="t('onlineSaveTokenPlaceholder')"
          />
          <button
            type="button"
            class="mini-ghost-btn"
            :disabled="onlineState?.busy"
            @click="submitSaveNode"
          >
            {{ t('onlineSaveNodeBtn') }}
          </button>
        </div>

        <div v-if="remoteNodes?.length" class="work-session-list">
          <div
            v-for="node in remoteNodes"
            :key="node.id || node.baseUrl"
            class="work-session-row"
          >
            <span class="work-session-title">{{ node.label || node.baseUrl }} ({{ node.baseUrl }})</span>
            <button
              type="button"
              class="mini-ghost-btn"
              @click="selectSyncedNode(node)"
            >
              {{ t('onlineRefreshBtn') }}
            </button>
          </div>
        </div>

        <div v-if="onlineState?.pairing && !onlineConnected" class="routine-tag-box">
          <code>{{ onlineState.pairing.user_code }}</code>
          <span>{{ onlineState.pairing.verification_uri }}</span>
          <button
            type="button"
            class="mini-ghost-btn"
            :disabled="onlineState?.busy"
            @click="emit('online-exchange-pairing')"
          >
            {{ t('onlineCompletePairingBtn') }}
          </button>
        </div>

        <p v-if="onlineState?.error" class="view-card-desc" role="alert">
          {{ onlineState.error }}
        </p>
        <p v-if="onlineState?.statusNotice" class="view-card-desc" role="status">
          {{ onlineState.statusNotice }}
        </p>
      </section>

      <template v-if="!settingsOnly">
      <!-- Single-Column Accordion Projects + Unassigned Sessions (Pointer Drag/Select Reassignment) -->
      <div v-if="moveError" class="notice ux2-move-error" role="alert">
        <span>{{ moveError }}</span>
        <button type="button" @click="moveError = ''">×</button>
      </div>
      <section class="ux2-proj-list">
        <!-- Unassigned / Stray Sessions Group (Drop target = null) -->
        <article
          v-if="unassignedConversations.length || draggingConvId"
          class="ux2-accordion-row ux2-unassigned-row"
          :class="{ 'drop-active': dragOverTargetId === UNASSIGNED_DROP_KEY }"
          :data-drop-target="UNASSIGNED_DROP_KEY"
        >
          <div class="ux2-accordion-head">
            <button
              type="button"
              class="ux2-accordion-toggle"
              :aria-expanded="unassignedExpanded"
              @click="unassignedExpanded = !unassignedExpanded"
            >
              <svg
                class="ux2-row-chevron"
                :class="{ open: unassignedExpanded }"
                viewBox="0 0 24 24"
                aria-hidden="true"
              >
                <path d="m9 6 6 6-6 6" />
              </svg>
              <strong class="ux2-row-title">{{ t('ux2WorkUnassignedTitle') }}</strong>
              <span class="ux2-row-meta">{{ unassignedConversations.length }}</span>
            </button>
            <span v-if="dragOverTargetId === UNASSIGNED_DROP_KEY" class="ux2-drop-pill">
              {{ t('ux2WorkDropHereHint') }}
            </span>
          </div>

          <div v-if="unassignedExpanded && unassignedConversations.length" class="ux2-accordion-body">
            <div
              v-for="conv in unassignedConversations"
              :key="conv.id"
              class="ux2-session-item"
              :class="{ dragging: draggingConvId === conv.id }"
            >
              <span
                class="ux2-drag-grip"
                aria-hidden="true"
                @pointerdown.prevent="startPointerDrag(conv, $event)"
              >::</span>
              <button
                type="button"
                class="ux2-session-link"
                @click="emit('open-conversation', conv.id)"
              >
                {{ conv.title || conv.id }}
              </button>
              <select
                class="ux2-move-select"
                :disabled="movingConvId === conv.id"
                :aria-label="t('ux2WorkMoveToLabel')"
                :value="conv.project_id || ''"
                @change="handleMoveSelect(conv, $event)"
              >
                <option value="">{{ t('ux2WorkUnassignedOption') }}</option>
                <option v-for="optProj in projects" :key="optProj.id" :value="optProj.id">
                  {{ optProj.title }}
                </option>
              </select>
            </div>
          </div>
        </article>

        <p v-if="!projects.length" class="view-card-desc">{{ t('noProjectsHint') }}</p>
        <p v-else-if="!sortedFilteredProjects.length" class="view-card-desc">{{ t('ux2WorkNoMatch') }}</p>

        <!-- Single-Column Expandable Project Rows -->
        <article
          v-for="proj in sortedFilteredProjects"
          :key="proj.id"
          class="ux2-accordion-row"
          :class="{
            expanded: Boolean(expandedProjects[proj.id]),
            'drop-active': dragOverTargetId === proj.id,
          }"
          :data-drop-target="proj.id"
        >
          <div class="ux2-accordion-head">
            <button
              type="button"
              class="ux2-accordion-toggle"
              :aria-expanded="Boolean(expandedProjects[proj.id])"
              @click="toggleProjectRow(proj.id)"
            >
              <svg
                class="ux2-row-chevron"
                :class="{ open: Boolean(expandedProjects[proj.id]) }"
                viewBox="0 0 24 24"
                aria-hidden="true"
              >
                <path d="m9 6 6 6-6 6" />
              </svg>
              <svg class="inline-svg ux2-proj-icon" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
              </svg>
              <strong class="ux2-row-title">{{ proj.title }}</strong>
              <span class="ux2-row-meta">
                <template v-if="projectConversations(proj.id).length || pendingTodoCount(proj.id)">
                  <span class="ux2-proj-active-dot" aria-hidden="true"></span>
                  <span>{{ t('ux2WorkCardSummary', { sessions: projectConversations(proj.id).length, todos: pendingTodoCount(proj.id) }) }}</span>
                </template>
                <template v-else>
                  <span>{{ t('ux2WorkCardEmpty') }}</span>
                </template>
              </span>
            </button>

            <span v-if="dragOverTargetId === proj.id" class="ux2-drop-pill">
              {{ t('ux2WorkDropHereHint') }}
            </span>
            <button
              v-else
              type="button"
              class="mini-ghost-btn"
              @click.stop="emit('create-conversation', proj.id)"
            >
              {{ t('workNewSessionBtn') }}
            </button>
          </div>

          <div v-if="expandedProjects[proj.id]" class="ux2-accordion-body">
            <div v-if="projectConversations(proj.id).length" class="ux2-row-sessions">
              <div
                v-for="conv in projectConversations(proj.id)"
                :key="conv.id"
                class="ux2-session-item"
                :class="{ dragging: draggingConvId === conv.id }"
              >
                <span
                  class="ux2-drag-grip"
                  aria-hidden="true"
                  @pointerdown.prevent="startPointerDrag(conv, $event)"
                >::</span>
                <button
                  type="button"
                  class="ux2-session-link"
                  @click="emit('open-conversation', conv.id)"
                >
                  {{ conv.title || conv.id }}
                </button>
                <select
                  class="ux2-move-select"
                  :disabled="movingConvId === conv.id"
                  :aria-label="t('ux2WorkMoveToLabel')"
                  :value="conv.project_id || ''"
                  @change="handleMoveSelect(conv, $event)"
                >
                  <option value="">{{ t('ux2WorkUnassignedOption') }}</option>
                  <option v-for="optProj in projects" :key="optProj.id" :value="optProj.id">
                    {{ optProj.title }}
                  </option>
                </select>
              </div>
            </div>
            <p v-else class="ux2-row-empty">{{ t('ux2WorkNoSessionsHint') }}</p>

            <details class="ux2-row-todos" :open="pendingTodoCount(proj.id) > 0">
              <summary class="ux2-row-todos-summary">
                <span>{{ t('workProjectTodosTitle') }}</span>
                <span class="subtab-count">{{ projectTodos(proj.id).length }}</span>
              </summary>
              <div class="ux2-row-todos-body">
                <div v-if="projectTodos(proj.id).length" class="work-session-list">
                  <div
                    v-for="todo in projectTodos(proj.id)"
                    :key="todo.id"
                    class="work-session-row work-todo-row"
                    :class="{ done: todo.status === 'completed' }"
                  >
                    <button
                      type="button"
                      class="schedule-check-btn"
                      :class="{ checked: todo.status === 'completed' }"
                      @click="toggleProjectTodo(todo)"
                    >
                      <svg
                        v-if="todo.status === 'completed'"
                        class="check-svg"
                        viewBox="0 0 24 24"
                        aria-hidden="true"
                      >
                        <path d="M20 6 9 17l-5-5" />
                      </svg>
                    </button>
                    <span class="work-todo-title">{{ todo.title }}</span>
                    <button
                      type="button"
                      class="mini-ghost-btn"
                      @click="emit('start-todo-session', { projectId: proj.id, todo })"
                    >
                      {{ t('workProjectStartWithTodoBtn') }}
                    </button>
                  </div>
                </div>
                <form class="work-inline-todo-form" @submit.prevent="submitProjectTodo(proj.id)">
                  <input
                    v-model="projectTodoInputs[proj.id]"
                    type="text"
                    class="work-inline-todo-input"
                    :placeholder="t('workProjectAddTodoPlaceholder')"
                  />
                  <button
                    type="submit"
                    class="mini-ghost-btn"
                    :disabled="!(projectTodoInputs[proj.id] || '').trim()"
                  >
                    + {{ t('workProjectAddTodoBtn') }}
                  </button>
                </form>
              </div>
            </details>

            <!-- Project Governance Actions: Rename / Merge / Archive / Delete -->
            <div v-if="typeof props.renameProject === 'function' || typeof props.deleteProject === 'function'" class="ux2-proj-manage-bar">
              <div class="ux2-proj-manage-btns">
                <button v-if="typeof props.renameProject === 'function'" type="button" class="mini-ghost-btn" :disabled="projectActionBusyId === proj.id" @click="startInlineRenameProject(proj)">{{ t('projectRenameAction') }}</button>
                <button v-if="typeof props.mergeProjects === 'function' && projects.length > 1" type="button" class="mini-ghost-btn" :disabled="projectActionBusyId === proj.id" @click="startInlineMergeProject(proj)">{{ t('projectMergeAction') }}</button>
                <button v-if="typeof props.archiveProject === 'function'" type="button" class="mini-ghost-btn" :disabled="projectActionBusyId === proj.id" @click="handleInlineArchiveProject(proj.id, true)">{{ t('projectArchiveAction') }}</button>
                <button v-if="typeof props.deleteProject === 'function'" type="button" class="mini-ghost-btn ux2-danger-btn" :disabled="projectActionBusyId === proj.id" @click="deletingProjId = deletingProjId === proj.id ? '' : proj.id; renamingProjId = ''; mergingProjId = ''">{{ t('projectDeleteAction') }}</button>
              </div>

              <form v-if="renamingProjId === proj.id" class="ux2-proj-inline-panel" @submit.prevent="confirmInlineRenameProject(proj.id)">
                <input v-model="renameProjDraft" type="text" maxlength="256" class="work-inline-todo-input" :placeholder="t('projectRenamePlaceholder')" />
                <button type="submit" class="primary-action-btn" :disabled="!renameProjDraft.trim() || projectActionBusyId === proj.id">{{ t('renameSessionSave') }}</button>
                <button type="button" class="mini-ghost-btn" @click="renamingProjId = ''">{{ t('cancelAction') }}</button>
              </form>

              <form v-if="mergingProjId === proj.id" class="ux2-proj-inline-panel" @submit.prevent="confirmInlineMergeProject(proj.id)">
                <p class="ux2-proj-inline-hint">{{ t('projectMergeDesc', { title: proj.title }) }}</p>
                <div class="ux2-proj-inline-row">
                  <select v-model="mergeTargetProjId" class="ux2-move-select">
                    <option v-for="opt in projects.filter(p => p.id !== proj.id)" :key="opt.id" :value="opt.id">{{ opt.title }}</option>
                  </select>
                  <button type="submit" class="primary-action-btn" :disabled="!mergeTargetProjId || projectActionBusyId === proj.id">{{ t('projectMergeConfirm') }}</button>
                  <button type="button" class="mini-ghost-btn" @click="mergingProjId = ''">{{ t('cancelAction') }}</button>
                </div>
              </form>

              <div v-if="deletingProjId === proj.id" class="ux2-proj-inline-panel ux2-proj-inline-danger">
                <p class="ux2-proj-inline-hint">{{ projectConversations(proj.id).length > 0 ? t('projectDeleteConfirmWithItems', { title: proj.title, count: projectConversations(proj.id).length }) : t('projectDeleteConfirmEmpty', { title: proj.title }) }}</p>
                <div class="ux2-proj-inline-row">
                  <button type="button" class="mini-ghost-btn ux2-danger-btn" :disabled="projectActionBusyId === proj.id" @click="confirmInlineDeleteProject(proj.id)">{{ t('projectDeleteConfirmBtn') }}</button>
                  <button type="button" class="mini-ghost-btn" @click="deletingProjId = ''">{{ t('cancelAction') }}</button>
                </div>
              </div>

              <p v-if="projectActionError && (renamingProjId === proj.id || mergingProjId === proj.id || deletingProjId === proj.id)" class="ux2-proj-inline-hint" role="alert">{{ projectActionError }}</p>
            </div>
          </div>
        </article>

        <!-- Archived Projects Recovery Toggle -->
        <div v-if="typeof props.listArchivedProjects === 'function'" class="ux2-archived-wrap">
          <button type="button" class="mini-ghost-btn" @click="toggleArchivedSection">
            {{ t('projectArchivedSection') }}
          </button>
          <div v-if="archivedSectionOpen && archivedProjectsList.length" class="ux2-archived-list">
            <div v-for="ap in archivedProjectsList" :key="ap.id" class="ux2-session-item">
              <span class="ux2-session-link">{{ ap.title }}</span>
              <button type="button" class="mini-ghost-btn" :disabled="projectActionBusyId === ap.id" @click="handleInlineArchiveProject(ap.id, false)">{{ t('projectRestoreAction') }}</button>
            </div>
          </div>
        </div>
      </section>

      <!-- First-Screen Priority 2: Connected Cloud Online Projects (if connected) -->
      <section v-if="onlineConnected && onlineProjects.length" class="hub-card">
        <div class="hub-card-header">
          <div class="hub-card-title-group">
            <svg class="inline-svg" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z" />
            </svg>
            <h3>{{ t('workOnlineNodeTitle') }}</h3>
            <span class="hub-count-pill">{{ onlineProjects.length }}</span>
          </div>
          <button
            type="button"
            class="mini-ghost-btn"
            :disabled="onlineState?.busy"
            @click="emit('online-refresh')"
          >
            {{ t('onlineRefreshBtn') }}
          </button>
        </div>

        <div class="work-projects-grid">
          <article
            v-for="op in onlineProjects"
            :key="op.id"
            class="work-project-item"
            :class="{ 'is-inspected': onlineState?.selectedProjectId === op.id }"
          >
            <div class="work-project-head">
              <strong>{{ op.title || op.name || op.id }}</strong>
              <button
                type="button"
                class="mini-ghost-btn"
                @click="emit('online-select-project', op.id)"
              >
                {{ t('onlineInspectProjectBtn') }}
              </button>
            </div>

            <!-- Bound Todos for Online Project -->
            <div v-if="projectTodos(op.id).length" class="work-session-list">
              <div
                v-for="todo in projectTodos(op.id)"
                :key="todo.id"
                class="work-session-row work-todo-row"
                :class="{ done: todo.status === 'completed' }"
              >
                <button
                  type="button"
                  class="schedule-check-btn"
                  :class="{ checked: todo.status === 'completed' }"
                  @click="toggleProjectTodo(todo)"
                >
                  <svg
                    v-if="todo.status === 'completed'"
                    class="check-svg"
                    viewBox="0 0 24 24"
                    aria-hidden="true"
                  >
                    <path d="M20 6 9 17l-5-5" />
                  </svg>
                </button>
                <span class="work-todo-title">{{ todo.title }}</span>
              </div>
            </div>

            <div v-if="onlineState?.selectedProjectId === op.id" class="online-inspector-workbench">
              <div v-if="onlineState?.offlineCached" class="routine-tag-box">
                <span>{{ t('onlineCachedBadge') }}</span>
              </div>
              <div class="online-workbench-split">
                <div class="online-workbench-pane">
                  <div class="work-session-list">
                    <div v-for="task in onlineTasks" :key="task.id" class="work-session-row">
                      <div class="memory-item-main">
                        <span class="work-session-title">{{ task.title || task.id }}</span>
                        <small v-if="onlineState?.taskSnapshots?.[task.id]" class="work-node-meta">
                          {{
                            onlineState.taskSnapshots[task.id].verification_status ||
                            onlineState.taskSnapshots[task.id].status ||
                            'verified'
                          }}
                        </small>
                      </div>
                      <span class="schedule-kind-badge">{{ task.status || 'observed' }}</span>
                      <button
                        type="button"
                        class="mini-ghost-btn"
                        @click="openTaskRevisionReview(op.id, task)"
                      >
                        {{ t('artifactOpenRevisionReview') }}
                      </button>
                      <button
                        v-if="onlineState?.capabilities?.capabilities?.submit"
                        type="button"
                        class="mini-ghost-btn"
                        @click="submitOnlineOperation(op.id, task, 'create_task_iteration')"
                      >
                        {{ t('onlineIterateV2Btn') }}
                      </button>
                    </div>
                  </div>
                </div>

                <div class="online-workbench-pane">
                  <form
                    v-if="onlineState?.capabilities?.capabilities?.submit"
                    class="work-inline-todo-form"
                    @submit.prevent="submitOnlineOperation(op.id, onlineTasks[0] || null, 'continue_task')"
                  >
                    <input
                      v-model="onlineTaskPrompts[onlineTasks[0]?.id || op.id]"
                      type="text"
                      class="work-inline-todo-input"
                      :placeholder="t('onlineTaskPromptPlaceholder')"
                    />
                    <button type="submit" class="mini-ghost-btn" :disabled="onlineState?.busy">
                      {{ t('onlineContinueTaskBtn') }}
                    </button>
                  </form>
                  <div class="work-session-list">
                    <div v-for="msg in onlineMessages" :key="msg.sequence" class="work-session-row work-message-row">
                      <small class="message-state">#{{ msg.sequence }} · {{ msg.role }}</small>
                      <MessageContent :content="msg.text || msg.content || ''" :plain="msg.role === 'user'" />
                    </div>
                  </div>
                  <button
                    v-if="onlineState?.messagesHasMore"
                    type="button"
                    class="mini-ghost-btn"
                    @click="
                      emit('online-load-more-messages', {
                        projectId: op.id,
                        after: onlineState.messagesNextAfter,
                      })
                    "
                  >
                    {{ t('onlineLoadMoreMessagesBtn') }}
                  </button>
                </div>
              </div>
            </div>
          </article>
        </div>
      </section>

      <details v-if="importedProjects.length" class="hub-card">
        <summary>{{ t('workImportedProjects') }} · {{ importedProjects.length }}</summary>
        <p class="view-card-desc">{{ t('workImportedProjectsHint') }}</p>
        <article v-for="project in importedProjects" :key="project.id" class="work-project-item">
          <strong>{{ project.title }}</strong>
          <div v-for="conv in projectConversations(project.id)" :key="conv.id" class="work-session-row">
            <span>{{ conv.title }}</span>
            <button class="mini-ghost-btn" @click="emit('open-conversation', conv.id)">{{ t('workOpenSessionBtn') }}</button>
          </div>
        </article>
      </details>

      <!-- First-Screen Priority 3: Active Device Task Groups -->
      <section v-if="deviceGroups.length" class="hub-card">
        <div class="hub-card-header">
          <div class="hub-card-title-group">
            <svg class="inline-svg" viewBox="0 0 24 24" aria-hidden="true">
              <rect x="2" y="3" width="20" height="14" rx="2" />
              <path d="M8 21h8M12 17v4" />
            </svg>
            <h3>{{ t('workDeviceGroupsTitle') }}</h3>
          </div>
        </div>

        <div class="work-projects-grid">
          <article v-for="group in deviceGroups" :key="group.device_id" class="work-project-item">
            <div class="work-project-head">
              <div class="work-item-title-group">
                <span
                  class="status-dot"
                  :class="{ online: group.immediate_execution_available }"
                ></span>
                <strong>{{ group.label }}</strong>
              </div>
              <span
                class="device-status-pill"
                :class="{ online: group.immediate_execution_available }"
              >
                {{
                  t(
                    group.availability_state === 'online'
                      ? 'deviceOnline'
                      : group.availability_state === 'sleeping'
                        ? 'deviceSleeping'
                        : 'deviceOffline',
                  )
                }}
              </span>
            </div>
            <p class="view-card-desc">{{ group.status_reason }}</p>
            <div class="work-session-list">
              <div
                v-for="conv in group.conversations"
                :key="conv.id"
                class="work-session-row"
              >
                <span class="work-session-title">{{ conv.title }}</span>
                <button
                  type="button"
                  class="mini-ghost-btn"
                  @click="emit('open-conversation', conv.id)"
                >
                  {{ t('workOpenSessionBtn') }}
                </button>
              </div>
            </div>
          </article>
        </div>
      </section>
      </template>
    </div>

    <ArtifactRevisionReview
      v-if="showRevisionReview"
      :versions="revisionReviewVersions"
      :busy="onlineState?.busy"
      @dispatch-revision="handleDispatchRevision"
      @approve-version="handleApproveVersion"
      @close="showRevisionReview = false"
    />
    <div
      v-if="dragGhost"
      class="ux2-drag-ghost"
      :style="{ left: `${dragGhost.x + 12}px`, top: `${dragGhost.y + 12}px` }"
    >
      {{ dragGhost.title }}
    </div>
    <HtmlDeliveryReviewPanel
      v-if="showHtmlDeliveryReview"
      :project-id="projectFilterId || onlineState?.selectedProjectId || 'demo-qian-studio'"
      @close="showHtmlDeliveryReview = false"
    />
  </section>
</template>

<style scoped>
.ux2-work-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.65rem;
  padding: 0.15rem 0 0.75rem;
}

.ux2-work-search {
  flex: 1 1 14rem;
  max-width: 24rem;
  padding: 0.45rem 0.75rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-pill);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-sm);
}

.ux2-work-toolbar-actions {
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
}

.ux2-proj-list {
  display: flex;
  flex-direction: column;
  gap: 0.4rem;
}

.ux2-accordion-row {
  border: 1px solid var(--line);
  border-radius: var(--radius-card);
  background: var(--bg-primary);
  transition: border-color 0.15s ease, background-color 0.15s ease;
}

.ux2-accordion-row.expanded {
  border-color: color-mix(in srgb, var(--accent-primary) 45%, var(--line));
}

.ux2-accordion-row.drop-active {
  border-color: var(--accent-primary);
  background: var(--accent-soft);
}

.ux2-unassigned-row {
  background: var(--bg-secondary);
}

.ux2-accordion-head {
  display: flex;
  align-items: center;
  gap: 0.6rem;
  padding: 0.55rem 0.85rem;
}

.ux2-accordion-toggle {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 0.55rem;
  padding: 0.15rem 0;
  border: none;
  background: transparent;
  color: var(--text-primary);
  text-align: left;
  cursor: pointer;
}

.ux2-row-chevron {
  width: 0.9rem;
  height: 0.9rem;
  flex-shrink: 0;
  fill: none;
  stroke: var(--text-secondary);
  stroke-width: 1.9;
  stroke-linecap: round;
  stroke-linejoin: round;
  transition: transform 0.15s ease;
}

.ux2-row-chevron.open {
  transform: rotate(90deg);
}

.ux2-proj-icon {
  color: var(--accent-primary);
  flex-shrink: 0;
}

.ux2-row-title {
  font-size: var(--text-base);
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ux2-row-meta {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  margin-left: auto;
  padding-left: 0.5rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  white-space: nowrap;
}

.ux2-proj-active-dot {
  width: 0.42rem;
  height: 0.42rem;
  border-radius: var(--radius-pill);
  background: var(--color-success);
  flex-shrink: 0;
}

.ux2-drop-pill {
  padding: 0.2rem 0.55rem;
  border-radius: var(--radius-pill);
  background: var(--accent-primary);
  color: var(--text-on-accent);
  font-size: var(--text-xs);
  font-weight: 600;
  flex-shrink: 0;
}

.ux2-accordion-body {
  border-top: 1px solid var(--line);
  padding: 0.6rem 0.85rem 0.75rem 2.25rem;
  display: flex;
  flex-direction: column;
  gap: 0.55rem;
}

.ux2-row-sessions {
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
}

.ux2-session-item {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  padding: 0.35rem 0.55rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-secondary);
}

.ux2-session-item.dragging {
  opacity: 0.45;
}

.ux2-drag-grip {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  letter-spacing: -0.08em;
  cursor: grab;
  user-select: none;
  flex-shrink: 0;
}

.ux2-session-link {
  flex: 1;
  min-width: 0;
  border: none;
  background: transparent;
  color: var(--text-primary);
  font-size: var(--text-sm);
  font-weight: 500;
  text-align: left;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  cursor: pointer;
}

.ux2-session-link:hover {
  color: var(--accent-primary);
}

.ux2-move-select {
  max-width: 11rem;
  padding: 0.22rem 0.45rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  background: var(--bg-primary);
  color: var(--text-secondary);
  font-size: var(--text-xs);
  cursor: pointer;
}

.ux2-row-empty {
  margin: 0;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.ux2-row-todos {
  border-top: 1px dashed var(--line);
  padding-top: 0.45rem;
}

.ux2-row-todos-summary {
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  cursor: pointer;
  user-select: none;
}

.ux2-row-todos-body {
  margin-top: 0.45rem;
  display: flex;
  flex-direction: column;
  gap: 0.4rem;
}

.ux2-move-error {
  margin-bottom: 0.5rem;
  color: var(--error-text);
  background: var(--error-soft);
}

.ux2-drag-ghost {
  position: fixed;
  z-index: 90;
  pointer-events: none;
  padding: 0.35rem 0.7rem;
  border: 1px solid var(--accent-primary);
  border-radius: var(--radius-pill);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-xs);
  font-weight: 600;
  box-shadow: var(--shadow-lg);
  max-width: 16rem;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ux2-proj-manage-bar {
  margin-top: 0.65rem;
  padding-top: 0.55rem;
  border-top: 1px solid var(--border-color);
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
}

.ux2-proj-manage-btns {
  display: flex;
  flex-wrap: wrap;
  gap: 0.35rem;
}

.ux2-danger-btn {
  color: var(--color-error);
  border-color: color-mix(in srgb, var(--color-error) 42%, var(--border-color));
}

.ux2-danger-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--color-error) 12%, var(--bg-secondary));
}

.ux2-proj-inline-panel {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.45rem;
  padding: 0.55rem 0.65rem;
  border-radius: var(--radius-sm, 8px);
  background: var(--bg-secondary);
  border: 1px solid var(--border-color);
}

.ux2-proj-inline-danger {
  border-color: color-mix(in srgb, var(--color-error) 42%, var(--border-color));
  background: color-mix(in srgb, var(--color-error) 7%, var(--bg-secondary));
}

.ux2-proj-inline-hint {
  margin: 0;
  width: 100%;
  font-size: var(--text-xs, 0.78rem);
  color: var(--text-secondary);
  line-height: 1.45;
}

.ux2-proj-inline-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.45rem;
  width: 100%;
}

.ux2-archived-wrap {
  margin-top: 0.75rem;
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 0.45rem;
}

.ux2-archived-list {
  width: 100%;
  display: flex;
  flex-direction: column;
  gap: 0.35rem;
}
</style>
