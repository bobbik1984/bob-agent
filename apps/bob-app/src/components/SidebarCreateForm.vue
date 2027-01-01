<script setup>
import { computed, inject, nextTick, onUnmounted, ref, watch } from 'vue';
import { nodeCreationKey, nodeLabel } from '../conversation-directory.mjs';
import { CREATION_PERMISSION_OPTIONS, isAbsoluteWorkspacePath } from '../harness-models.mjs';

const {
  t,
  remoteCreationEnabled,
  catalog,
  creatingKind,
  creatingForProjectId,
  newItemTitle,
  remoteHarnesses,
  firstSessionMessage,
  nativeSetupReply,
  creationMode,
  creationDeviceId,
  creationConnectionId,
  creationWorkspace,
  creationWorkspaceManual,
  creationNodes,
  creationWorkspaces,
  creationAvailableTools,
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
  selectCreationDevice,
  selectCreationTool,
  unlockRemoteCreation,
  cancelCreateItem,
  submitCreateItem,
} = inject('bobAppShell');

const readyTools = computed(() =>
  creationAvailableTools.value.filter(
    tool => !tool.loaded || tool.available || tool.id === creationMode.value || tool.kind !== 'remote',
  ),
);
const unavailableTools = computed(() =>
  creationAvailableTools.value.filter(
    tool => tool.loaded && !tool.available && tool.id !== creationMode.value && tool.kind === 'remote',
  ),
);
const recentWorkspaceChips = computed(() => (creationWorkspaces.value || []).slice(0, 6));
const workspacePickMode = ref('auto'); // 'auto' (new folder by project name) | 'existing'
const manualAutoSlugEdited = ref(false);

function buildAutoSlug(title) {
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

function setWorkspacePickMode(mode) {
  workspacePickMode.value = mode;
  if (mode === 'auto') {
    manualAutoSlugEdited.value = false;
    creationWorkspaceManual.value = false;
    creationWorkspace.value = buildAutoSlug(newItemTitle.value);
  } else {
    creationWorkspaceManual.value = true;
    if (!isAbsoluteWorkspacePath(creationWorkspace.value)) {
      creationWorkspace.value = '';
    }
  }
}

watch(creatingKind, (kind) => {
  manualAutoSlugEdited.value = false;
  workspacePickMode.value = kind === 'project' ? 'auto' : 'existing';
}, { immediate: true });

watch(newItemTitle, (title) => {
  if (creatingKind.value === 'project' && workspacePickMode.value === 'auto' && !manualAutoSlugEdited.value && isRemoteMode.value) {
    creationWorkspace.value = buildAutoSlug(title);
  }
});

const showsShortNameHint = computed(() => {
  const ws = String(creationWorkspace.value || '').trim();
  return ws.length > 0 && !isAbsoluteWorkspacePath(ws);
});

const titleInputRef = ref(null);
const projectSelectRef = ref(null);

const isRemoteMode = computed(() => Boolean(remoteHarnesses[creationMode.value]));
const isForkMode = computed(() => creatingKind.value === 'conversation' && creationModeKind.value === 'fork');
const isProgressActive = computed(() => Boolean(creationProgressStatus.value));
const canSwitchKind = computed(
  () => !isForkMode.value && !creationBusy.value && !isProgressActive.value && !remoteCreation.value && typeof switchCreateKind === 'function',
);
const duplicateProject = computed(() => {
  if (creatingKind.value !== 'project' || remoteCreation.value) return null;
  const clean = String(newItemTitle.value || '').trim().toLowerCase();
  if (!clean) return null;
  const projects = catalog?.value?.projects || catalog?.projects || [];
  return projects.find(p => p && String(p.title || '').trim().toLowerCase() === clean) || null;
});
const needsInitialSession = computed(
  () => creatingKind.value !== 'project' || Boolean(creationStartFirstSession?.value ?? true),
);
const CREATE_NEW_PROJECT_OPTION = '__create_new_project__';
function handleProjectSelectChange(event) {
  const val = event?.target?.value;
  if (val === CREATE_NEW_PROJECT_OPTION) {
    creatingForProjectId.value = null;
    switchCreateKind?.('project');
    return;
  }
  creatingForProjectId.value = val || null;
}
function switchToDuplicateProjectConversation() {
  const dup = duplicateProject.value;
  if (!dup) return;
  switchCreateKind?.('conversation');
  creatingForProjectId.value = dup.id;
  newItemTitle.value = '';
}
const forkProjectLabel = computed(() => {
  if (!creatingForProjectId.value) return '';
  const projects = catalog?.value?.projects || catalog?.projects || [];
  return projects.find(p => p.id === creatingForProjectId.value)?.title || creatingForProjectId.value;
});
const forkDeviceLabel = computed(() => {
  const nodes = creationNodes.value || [];
  const matched = nodes.find(n => n.id === creationConnectionId.value || nodeCreationKey(n.id) === creationDeviceId.value);
  return matched ? nodeLabel(matched) : creationConnectionId.value || t('createHostNodeTag');
});
const forkPermissionLabel = computed(() => {
  const opt = CREATION_PERMISSION_OPTIONS.find(o => o.value === creationApprovalMode.value);
  return opt ? t(opt.labelKey) : creationApprovalMode.value;
});

function formatNodeMeta(node) {
  if (!node) return '';
  const remark = String(node.remark || '').trim();
  if (remark && remark !== 'web_host') return remark;
  if (node.isLocal || node.id === 'local') return t('createHostNodeTag');
  const rawUrl = String(node.baseUrl || node.url || '').trim();
  if (rawUrl) {
    try {
      const host = new URL(rawUrl).host;
      if (host && !host.startsWith('127.0.0.1') && !host.startsWith('localhost')) {
        return remark === 'web_host' ? `${host} · ${t('createHostNodeTag')}` : host;
      }
    } catch {}
  }
  if (remark === 'web_host') return t('createHostNodeTag');
  return t('createRemoteNodeTag');
}

const canSubmit = computed(() => {
  if (creationBusy.value || isProgressActive.value || creationLoading.value || creationNodeLoading.value) return false;
  if (creatingKind.value === 'project') {
    if (!newItemTitle.value.trim() || duplicateProject.value) return false;
  }
  const mode = creationMode.value;
  if (!['none', 'local'].includes(mode) && !Object.hasOwn(remoteHarnesses, mode)) return false;
  if (Object.hasOwn(remoteHarnesses, mode)) {
    if (!creationConnectionId.value || !creationWorkspace.value) return false;
    if (needsInitialSession.value && mode !== 'dsh' && !firstSessionMessage.value.trim()) return false;
  }
  return true;
});

function handleKeydown(event) {
  if (event.key === 'Escape' && creatingKind.value && !creationBusy.value) {
    event.preventDefault();
    cancelCreateItem();
  }
}

watch(
  creatingKind,
  async (kind) => {
    if (typeof window !== 'undefined') {
      window.removeEventListener('keydown', handleKeydown);
      if (kind) window.addEventListener('keydown', handleKeydown);
    }
    if (!kind) return;
    await nextTick();
    if (kind === 'conversation' && projectSelectRef.value) {
      projectSelectRef.value.focus();
    } else {
      titleInputRef.value?.focus();
    }
  },
  { immediate: true },
);

onUnmounted(() => {
  if (typeof window !== 'undefined') {
    window.removeEventListener('keydown', handleKeydown);
  }
});

function onBackdropClick() {
  if (!creationBusy.value) cancelCreateItem();
}

function submitLabelKey() {
  if (creationBusy.value || isProgressActive.value) return 'createItemPending';
  if (remoteCreation.value) return 'createRetry';
  if (isForkMode.value) return 'forkSubmitBtn';
  if (isRemoteMode.value && needsInitialSession.value && creationMode.value !== 'dsh') return 'createAndSend';
  return 'create';
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="creatingKind"
      class="create-modal-backdrop"
      role="dialog"
      aria-modal="true"
      :aria-label="t(creatingKind === 'project' ? 'createModalProjectTitle' : 'createModalConversationTitle')"
      @click.self="onBackdropClick"
    >
      <form class="create-modal-card" @submit.prevent="submitCreateItem()">
        <div class="create-sheet-handle" aria-hidden="true"></div>
        <header class="create-modal-header">
          <div class="create-modal-heading">
            <h2>{{ t(isForkMode ? 'forkModalTitle' : creatingKind === 'project' ? 'createModalProjectTitle' : 'createModalConversationTitle') }}</h2>
            <p class="create-modal-subtitle">
              {{ t(isForkMode ? 'forkModalSubtitle' : creatingKind === 'project' ? 'createModalProjectSubtitle' : 'createModalConversationSubtitle') }}
            </p>
          </div>
          <button
            type="button"
            class="create-modal-close"
            :disabled="creationBusy"
            :aria-label="t('cancelAction')"
            @click="cancelCreateItem"
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        </header>

        <div class="create-modal-body">
          <div v-if="canSwitchKind" class="create-kind-tabs" role="tablist">
            <button
              type="button"
              role="tab"
              class="create-kind-tab"
              :class="{ active: creatingKind === 'conversation' }"
              :aria-selected="creatingKind === 'conversation'"
              @click="switchCreateKind('conversation')"
            >
              {{ t('createKindTabConversation') }}
            </button>
            <button
              type="button"
              role="tab"
              class="create-kind-tab"
              :class="{ active: creatingKind === 'project' }"
              :aria-selected="creatingKind === 'project'"
              @click="switchCreateKind('project')"
            >
              {{ t('createKindTabProject') }}
            </button>
          </div>
          <fieldset v-if="isForkMode" class="create-modal-fieldset fork-compact-body" :disabled="creationBusy || isProgressActive || !!remoteCreation">
            <div class="fork-meta-pills">
              <span v-if="forkProjectLabel" class="fork-pill">{{ forkProjectLabel }}</span>
              <span class="fork-pill">{{ forkDeviceLabel }} · {{ creationMode }}</span>
              <span v-if="creationModel" class="fork-pill">{{ creationModel }}<template v-if="creationEffort"> · {{ creationEffort }}</template></span>
              <span class="fork-pill">{{ forkPermissionLabel }}</span>
            </div>
            <label class="field-label">
              <span>{{ t('forkWorkspaceLabel') }}</span>
              <input v-model="creationWorkspace" type="text" class="modal-control" required />
            </label>
            <label class="field-label">
              <span>{{ t('createFirstMessage') }}</span>
              <textarea
                v-model="firstSessionMessage"
                rows="4"
                class="modal-control modal-textarea"
                :placeholder="t('createFirstMessageHint')"
                required
              />
            </label>
            <button v-if="!isProgressActive && !remoteCreation" type="button" class="fork-expand-link" @click="expandForkToFullForm">
              {{ t('forkExpandFullForm') }}
            </button>
          </fieldset>
          <fieldset v-else class="create-modal-fieldset" :disabled="creationBusy || !!remoteCreation">
            <!-- Step 1: Project association & Name -->
            <section class="create-step-block">
              <div class="create-step-title">
                <span class="step-index">1</span>
                <span>{{ t('createStepProjectTitle') }}</span>
              </div>
              <div class="step-fields" :class="{ 'step-fields-two-col': creatingKind === 'conversation' }">
                <label v-if="creatingKind === 'conversation'" class="field-label">
                  <span>{{ t('projectLinkLabel') }}</span>
                  <select
                    ref="projectSelectRef"
                    class="modal-control"
                    :value="creatingForProjectId || ''"
                    @change="handleProjectSelectChange"
                  >
                    <option value="">{{ t('projectLinkNone') }}</option>
                    <option v-for="project in catalog?.projects || []" :key="project.id" :value="project.id">
                      {{ project.title }}
                    </option>
                    <option v-if="canSwitchKind" :value="CREATE_NEW_PROJECT_OPTION">{{ t('createProjectOptionNew') }}</option>
                  </select>
                </label>
                <label class="field-label">
                  <span>{{ t(creatingKind === 'project' ? 'projectTitlePlaceholder' : 'conversationTitlePlaceholder') }}</span>
                  <input
                    ref="titleInputRef"
                    v-model="newItemTitle"
                    type="text"
                    maxlength="256"
                    class="modal-control"
                    :placeholder="t(creatingKind === 'project' ? 'createProjectTitleHint' : 'createTitleAutoPlaceholder')"
                    :required="creatingKind === 'project'"
                  />
                </label>
              </div>
              <div v-if="duplicateProject" class="create-dup-banner" role="alert">
                <span>{{ t('createProjectDuplicateTitle', { title: duplicateProject.title }) }}</span>
                <button type="button" class="create-dup-action" @click="switchToDuplicateProjectConversation">
                  {{ t('createProjectDuplicateAction') }}
                </button>
              </div>
            </section>

            <!-- Step 2: Execution Device -->
            <section class="create-step-block">
              <div class="create-step-title">
                <span class="step-index">2</span>
                <span>{{ t('createStepDevice') }}</span>
              </div>
              <div class="device-grid" role="radiogroup" :aria-label="t('createStepDevice')">
                <button
                  v-if="creatingKind === 'project'"
                  type="button"
                  class="choice-card"
                  :class="{ active: creationDeviceId === 'none' }"
                  :aria-pressed="creationDeviceId === 'none'"
                  @click="selectCreationDevice('none')"
                >
                  <span class="choice-title-row">
                    <span class="choice-dot muted" />
                    <span class="choice-name">{{ t('createProjectOnlyDevice') }}</span>
                    <span class="choice-radio" aria-hidden="true" />
                  </span>
                  <span class="choice-meta">{{ t('createProjectOnlyTag') }}</span>
                </button>

                <button
                  type="button"
                  class="choice-card"
                  :class="{ active: creationDeviceId === 'local' }"
                  :aria-pressed="creationDeviceId === 'local'"
                  @click="selectCreationDevice('local')"
                >
                  <span class="choice-title-row">
                    <span class="choice-dot online" />
                    <span class="choice-name">{{ t('createLocalDeviceTitle') }}</span>
                    <span class="choice-radio" aria-hidden="true" />
                  </span>
                  <span class="choice-meta">{{ t('createLocalDeviceTag') }}</span>
                </button>

                <template v-if="remoteCreationEnabled">
                  <button
                    v-for="node in creationNodes"
                    :key="nodeCreationKey(node)"
                    type="button"
                    class="choice-card"
                    :class="{ active: creationDeviceId === nodeCreationKey(node) }"
                    :aria-pressed="creationDeviceId === nodeCreationKey(node)"
                    @click="selectCreationDevice(nodeCreationKey(node))"
                  >
                    <span class="choice-title-row">
                      <span class="choice-dot" :class="node.online === false ? 'offline' : 'online'" />
                      <span class="choice-name">{{ nodeLabel(node) }}</span>
                      <span class="choice-radio" aria-hidden="true" />
                    </span>
                    <span class="choice-meta">{{ formatNodeMeta(node) }}</span>
                  </button>
                </template>
              </div>
            </section>

            <!-- Step 3: Available Tools on Selected Device -->
            <section class="create-step-block">
              <div class="create-step-title">
                <span class="step-index">3</span>
                <span>{{ t('createStepTool') }}</span>
              </div>

              <p v-if="creationDeviceId === 'none'" class="step-note">
                {{ t('createProjectOnlyNote') }}
              </p>
              <p v-else-if="creationDeviceId === 'local'" class="step-note">
                {{ t('createLocalToolNote') }}
              </p>
              <p v-else-if="creationNodeLoading" class="step-note">
                {{ t('createLoadingDeviceTools') }}
              </p>
              <div v-else class="tool-selector-group">
                <div class="tool-grid" role="radiogroup" :aria-label="t('createStepTool')">
                  <button
                    v-for="tool in readyTools"
                    :key="tool.id"
                    type="button"
                    class="tool-chip"
                    :class="{ active: creationMode === tool.id, unavailable: tool.loaded && !tool.available }"
                    :disabled="tool.loaded && !tool.available"
                    :aria-pressed="creationMode === tool.id"
                    @click="selectCreationTool(tool.id)"
                  >
                    <span class="tool-chip-name">{{ tool.label || t(tool.labelKey) }}</span>
                    <span class="tool-chip-count">
                      <template v-if="!tool.loaded">{{ t('dshLoading') }}</template>
                      <template v-else-if="tool.available">{{ t(tool.stale?'createToolStale':tool.state==='authenticated'?'createToolReady':'createToolAuthUnknown') }}</template>
                      <template v-else>{{ t(tool.state==='login_required'?'createToolLoginRequired':'createToolUnavailable') }}</template>
                    </span>
                  </button>
                </div>
              </div>
            </section>

            <!-- Step 4: Workspace & Initial Instruction -->
            <section v-if="isRemoteMode" class="create-step-block">
              <div class="create-step-title">
                <span class="step-index">4</span>
                <span>{{ t('createStepWorkspace') }}</span>
              </div>

              <div v-if="creatingKind === 'project'" class="ws-mode-switch" role="tablist">
                <button
                  type="button"
                  role="tab"
                  class="ws-mode-btn"
                  :class="{ active: workspacePickMode === 'auto' }"
                  :aria-selected="workspacePickMode === 'auto'"
                  @click="setWorkspacePickMode('auto')"
                >
                  {{ t('createWsModeAuto') }}
                </button>
                <button
                  type="button"
                  role="tab"
                  class="ws-mode-btn"
                  :class="{ active: workspacePickMode === 'existing' }"
                  :aria-selected="workspacePickMode === 'existing'"
                  @click="setWorkspacePickMode('existing')"
                >
                  {{ t('createWsModeExisting') }}
                </button>
              </div>

              <label v-if="creatingKind === 'project' && workspacePickMode === 'auto'" class="field-label">
                <span>{{ t('createWsAutoFolderLabel') }}</span>
                <input
                  v-model="creationWorkspace"
                  type="text"
                  class="modal-control"
                  :disabled="creationBusy || Boolean(remoteCreation)"
                  :placeholder="buildAutoSlug(newItemTitle)"
                  @input="manualAutoSlugEdited = true; creationWorkspaceManual = true"
                />
                <small class="field-hint field-hint-accent">
                  {{ t('createWsAutoFolderHint', { name: creationWorkspace.trim() || buildAutoSlug(newItemTitle) }) }}
                </small>
              </label>

              <label v-else class="field-label">
                <span>{{ t('createSessionWorkspace') }}</span>
                <div v-if="recentWorkspaceChips.length" class="workspace-chip-row" :aria-label="t('createWorkspaceQuickPick')">
                  <button
                    v-for="ws in recentWorkspaceChips"
                    :key="ws"
                    type="button"
                    class="workspace-chip"
                    :class="{ active: creationWorkspace.trim() === ws }"
                    :title="ws"
                    @click="creationWorkspace = ws; creationWorkspaceManual = true"
                  >
                    {{ ws.split(/[\\/]/).filter(Boolean).pop() || ws }}
                  </button>
                </div>
                <input
                  v-model="creationWorkspace"
                  list="bob-create-workspaces"
                  class="modal-control"
                  :disabled="creationBusy || Boolean(remoteCreation)"
                  :placeholder="t('createWorkspacePath')"
                  @input="creationWorkspaceManual = true"
                />
                <datalist id="bob-create-workspaces"><option v-for="workspace in creationWorkspaces" :key="workspace" :value="workspace" /></datalist>
                <small v-if="showsShortNameHint" class="field-hint field-hint-accent">
                  {{ t('createWorkspaceAutoCreateHint', { name: creationWorkspace.trim() }) }}
                </small>
                <small v-else class="field-hint">{{ t('createWorkspaceAuthorization') }}</small>
              </label>

              <label v-if="creatingKind === 'project' && !remoteCreation" class="create-start-session-toggle">
                <input v-model="creationStartFirstSession" type="checkbox" />
                <span>{{ t('createProjectStartSessionToggle') }}</span>
              </label>
              <p v-if="creatingKind === 'project' && !needsInitialSession" class="step-note">
                {{ t('createProjectWorkspaceOnlyHint') }}
              </p>

              <template v-if="needsInitialSession">
              <div v-if="creationMode !== 'dsh' && (creationSupportsModel || creationSupportsEffort)" class="turn-options-grid">
                <label v-if="creationSupportsModel" class="field-label">
                  <span>{{ t('createSessionModel') }}</span>
                  <select v-model="creationModel" class="modal-control">
                    <option v-for="opt in creationModelOptions" :key="opt.value" :value="opt.value">
                      {{ opt.label }}
                    </option>
                  </select>
                </label>
                <label v-if="creationSupportsEffort" class="field-label">
                  <span>{{ t('createSessionEffort') }}</span>
                  <select v-model="creationEffort" class="modal-control">
                    <option v-for="opt in creationEffortOptions" :key="opt.value" :value="opt.value">
                      {{ opt.label }}
                    </option>
                  </select>
                </label>
              </div>

              <label v-if="creationMode !== 'dsh'" class="field-label">
                <span>{{ t('createFirstMessage') }}</span>
                <textarea
                  v-model="firstSessionMessage"
                  rows="3"
                  class="modal-control modal-textarea"
                  :placeholder="t('createFirstMessageHint')"
                  required
                />
              </label>
              </template>

              <details class="create-advanced-details">
                <summary class="create-advanced-summary">{{ t('createAdvancedSummary') }}</summary>
                <div class="create-advanced-body">
                  <label v-if="creationMode !== 'dsh'" class="field-label">
                    <span>{{ t('createSessionPermission') }}</span>
                    <select v-model="creationApprovalMode" class="modal-control">
                      <option v-for="opt in CREATION_PERMISSION_OPTIONS" :key="opt.value" :value="opt.value">
                        {{ t(opt.labelKey) }}
                      </option>
                    </select>
                  </label>
                  <div class="create-advanced-actions">
                    <button
                      v-if="creationConnectionId"
                      type="button"
                      class="tool-toggle-btn"
                      :disabled="creationNodeLoading || creationBusy || Boolean(remoteCreation)"
                      @click="selectCreationDevice(creationDeviceId, true)"
                    >
                      {{ t('createReloadTools') }}
                    </button>
                    <button
                      v-if="unavailableTools.length"
                      type="button"
                      class="tool-toggle-btn"
                      @click="showUnavailableTools = !showUnavailableTools"
                    >
                      {{ showUnavailableTools ? t('createHideUnavailableTools') : t('createShowUnavailableTools', { count: unavailableTools.length }) }}
                    </button>
                  </div>
                  <div v-if="showUnavailableTools && unavailableTools.length" class="tool-grid tool-grid-muted">
                    <button
                      v-for="tool in unavailableTools"
                      :key="tool.id"
                      type="button"
                      class="tool-chip unavailable"
                      disabled
                    >
                      <span class="tool-chip-name">{{ tool.label || t(tool.labelKey) }}</span>
                      <span class="tool-chip-count">{{ t(tool.state==='login_required'?'createToolLoginRequired':'createToolUnavailable') }}</span>
                    </button>
                  </div>
                  <div class="daemon-hint">
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                      <circle cx="12" cy="12" r="10" />
                      <path d="M12 16v-4M12 8h.01" />
                    </svg>
                    <span>{{ t('createDetachedDaemonHint') }}</span>
                  </div>
                </div>
              </details>
            </section>
          </fieldset>

          <div v-if="isProgressActive" class="create-progress" role="status" aria-live="polite">
            <span class="create-progress-dot" aria-hidden="true" />
            <span>{{ t(creationProgressStatus === 'persisting' ? 'createNativePersisting' : creationProgressStatus === 'accepted' ? 'createNativeStarting' : 'createNativeRunning') }}</span>
          </div>
          <pre v-if="nativeSetupReply" class="setup-reply">{{ nativeSetupReply }}</pre>
          <div v-if="!isProgressActive && creationError" class="create-error" role="status">
            <div>{{ t(creationError) }}</div>
            <div v-if="creationErrorDetail && creationErrorDetail !== creationError" class="create-error-detail">
              {{ creationErrorDetail }}
            </div>
          </div>
        </div>

        <footer class="create-modal-footer">
          <button
            v-if="remoteCreation && !isProgressActive"
            type="button"
            class="btn-secondary"
            :disabled="creationBusy"
            @click="unlockRemoteCreation"
          >
            {{ t('createUnlockEdit') }}
          </button>
          <button
            v-if="isProgressActive"
            type="button"
            class="btn-secondary"
            @click="minimizeCreationToBackground"
          >
            {{ t('createMinimizeBackground') }}
          </button>
          <button v-else type="button" class="btn-secondary" :disabled="creationBusy" @click="cancelCreateItem">
            {{ t('cancelAction') }}
          </button>
          <button type="submit" class="btn-primary" :disabled="!canSubmit">
            {{ t(submitLabelKey()) }}
          </button>
        </footer>
      </form>
    </div>
    <button
      v-if="!creatingKind && creationBackground && remoteCreation"
      type="button"
      class="create-bg-pill"
      :class="{ error: !isProgressActive && Boolean(creationError) }"
      role="status"
      @click="reopenBackgroundCreation"
    >
      <span class="create-progress-dot" :class="{ error: !isProgressActive && Boolean(creationError) }" aria-hidden="true" />
      <span>
        {{
          isProgressActive
            ? t(creationProgressStatus === 'persisting' ? 'createBackgroundPersisting' : 'createBackgroundRunning')
            : t('createBackgroundError')
        }}
      </span>
    </button>
  </Teleport>
</template>

<style scoped>
.create-modal-backdrop {
  position: fixed;
  inset: 0;
  z-index: 90;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 1rem;
  background: color-mix(in srgb, var(--bg-root) 62%, transparent);
  backdrop-filter: blur(14px);
  -webkit-backdrop-filter: blur(14px);
}

.create-modal-card {
  width: min(560px, 100%);
  max-height: min(88vh, 760px);
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
  color: var(--text-primary);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-modal, 18px);
  box-shadow: var(--shadow-lg);
  overflow: hidden;
}

.create-modal-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 0.75rem;
  padding: 1.05rem 1.25rem 0.9rem;
  border-bottom: 1px solid var(--line);
}

.create-modal-heading h2 {
  margin: 0;
  font-size: var(--text-lg, 1.05rem);
  font-weight: 600;
  color: var(--text-primary);
}

.create-modal-subtitle {
  margin: 0.25rem 0 0;
  font-size: var(--text-xs, 0.78rem);
  color: var(--text-secondary);
}

.create-modal-close {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 2rem;
  height: 2rem;
  border-radius: var(--radius-btn, 10px);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}

.create-modal-close:hover:not(:disabled) {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.create-modal-body {
  padding: 1rem 1.25rem;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 0.9rem;
}

.create-modal-fieldset {
  display: flex;
  flex-direction: column;
  gap: 1rem;
  min-width: 0;
  padding: 0;
  margin: 0;
  border: 0;
}

.create-step-block {
  display: flex;
  flex-direction: column;
  gap: 0.55rem;
  padding: 0.8rem 0.9rem;
  border-radius: var(--radius-card, 14px);
  background: var(--bg-secondary);
  border: 1px solid var(--line);
}

.create-step-title {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  font-size: var(--text-xs, 0.8rem);
  font-weight: 600;
  color: var(--text-primary);
}

.step-index {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 1.25rem;
  height: 1.25rem;
  border-radius: 999px;
  font-size: 0.72rem;
  background: var(--accent-soft);
  color: var(--accent-primary);
}

.step-fields {
  display: grid;
  gap: 0.65rem;
}

.step-fields-two-col {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}

@media (max-width: 560px) {
  .step-fields-two-col {
    grid-template-columns: 1fr;
  }
}

.field-label {
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
  min-width: 0;
  font-size: var(--text-xs, 0.78rem);
  color: var(--text-secondary);
}

.modal-control {
  width: 100%;
  min-width: 0;
  padding: 0.5rem 0.65rem;
  border-radius: var(--radius-btn, 10px);
  border: 1px solid var(--border-color);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-sm, 0.88rem);
}

.modal-control:focus {
  outline: none;
  border-color: var(--accent-primary);
  box-shadow: 0 0 0 2px var(--accent-soft);
}

.modal-textarea {
  resize: vertical;
  min-height: 4.5rem;
}

.field-hint {
  color: var(--text-tertiary);
  font-size: 0.74rem;
}

.device-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
  gap: 0.5rem;
}

.choice-card {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 0.2rem;
  padding: 0.55rem 0.7rem;
  border-radius: var(--radius-btn, 10px);
  border: 1px solid color-mix(in srgb, var(--text-primary) 24%, var(--bg-primary));
  background: var(--bg-secondary);
  color: var(--text-primary);
  text-align: left;
  cursor: pointer;
  transition: border-color 0.15s ease, background-color 0.15s ease, box-shadow 0.15s ease;
}

.choice-card:hover:not(:disabled) {
  border-color: color-mix(in srgb, var(--text-primary) 38%, var(--bg-primary));
  background: var(--bg-tertiary);
}

.choice-card.active {
  border-color: var(--accent-primary);
  background: var(--accent-soft);
  box-shadow: 0 0 0 1px var(--accent-primary);
}

.choice-title-row {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  width: 100%;
  min-width: 0;
}

.choice-dot {
  width: 0.48rem;
  height: 0.48rem;
  border-radius: 999px;
  flex: 0 0 auto;
  background: var(--text-tertiary);
}

.choice-dot.online {
  background: var(--color-success);
}

.choice-dot.offline {
  background: var(--text-tertiary);
}

.choice-dot.muted {
  background: var(--text-secondary);
}

.choice-name {
  flex: 1 1 auto;
  min-width: 0;
  font-size: var(--text-sm, 0.86rem);
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.choice-radio {
  width: 0.78rem;
  height: 0.78rem;
  border-radius: 999px;
  flex: 0 0 auto;
  border: 1.5px solid color-mix(in srgb, var(--text-primary) 34%, var(--bg-primary));
  background: transparent;
}

.choice-card.active .choice-radio {
  border-color: var(--accent-primary);
  background: radial-gradient(circle, var(--accent-primary) 44%, transparent 48%);
}

.choice-meta {
  font-size: 0.72rem;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
}

.tool-grid {
  display: flex;
  flex-wrap: wrap;
  gap: 0.45rem;
}

.tool-chip {
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
  padding: 0.42rem 0.72rem;
  border-radius: 999px;
  border: 1px solid var(--border-color);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-xs, 0.82rem);
  cursor: pointer;
}

.tool-chip:hover:not(:disabled) {
  background: var(--bg-tertiary);
}

.tool-chip.active {
  border-color: var(--accent-primary);
  background: var(--accent-soft);
  color: var(--accent-primary);
  font-weight: 600;
}

.tool-chip.unavailable,
.tool-chip:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.tool-chip-count {
  font-size: 0.7rem;
  padding: 0.08rem 0.38rem;
  border-radius: 999px;
  background: var(--bg-secondary);
  color: var(--text-secondary);
}

.step-note {
  margin: 0;
  font-size: var(--text-xs, 0.8rem);
  color: var(--text-secondary);
}

.daemon-hint {
  display: flex;
  align-items: flex-start;
  gap: 0.45rem;
  padding: 0.5rem 0.65rem;
  border-radius: var(--radius-btn, 10px);
  background: var(--bg-primary);
  border: 1px dashed var(--border-color);
  font-size: 0.74rem;
  color: var(--text-secondary);
  line-height: 1.45;
}

.daemon-hint svg {
  flex: 0 0 auto;
  margin-top: 0.1rem;
  color: var(--accent-primary);
}

.setup-reply {
  margin: 0;
  max-height: 8.5rem;
  overflow: auto;
  padding: 0.65rem 0.75rem;
  border-radius: var(--radius-btn, 10px);
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  white-space: pre-wrap;
  font-size: 0.76rem;
  color: var(--text-secondary);
}

.create-error {
  margin: 0;
  padding: 0.5rem 0.75rem;
  border-radius: var(--radius-btn, 10px);
  background: color-mix(in srgb, var(--color-error) 12%, transparent);
  color: var(--color-error);
  font-size: var(--text-xs, 0.8rem);
  overflow-wrap: anywhere;
}

.create-modal-footer {
  display: flex;
  justify-content: flex-end;
  gap: 0.6rem;
  padding: 0.85rem 1.25rem;
  border-top: 1px solid var(--line);
  background: var(--bg-secondary);
}

.btn-secondary,
.btn-primary {
  padding: 0.48rem 1rem;
  border-radius: var(--radius-btn, 10px);
  font-size: var(--text-sm, 0.86rem);
  font-weight: 500;
  cursor: pointer;
}

.btn-secondary {
  border: 1px solid var(--border-color);
  background: var(--bg-primary);
  color: var(--text-primary);
}

.btn-secondary:hover:not(:disabled) {
  background: var(--bg-tertiary);
}

.btn-primary {
  border: 1px solid var(--accent-primary);
  background: var(--accent-primary);
  color: var(--text-on-accent);
}

.btn-primary:disabled,
.btn-secondary:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.tool-selector-group {
  display: flex;
  flex-direction: column;
  gap: 0.45rem;
}

.unavailable-tools-wrap {
  display: flex;
  flex-direction: column;
  gap: 0.45rem;
}

.tool-toggle-btn {
  align-self: flex-start;
  padding: 0.2rem 0.55rem;
  border-radius: var(--radius-sm, 8px);
  border: 1px solid var(--border-color);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: 0.74rem;
  cursor: pointer;
}

.tool-toggle-btn:hover {
  color: var(--text-primary);
  background: var(--bg-tertiary);
}

.workspace-chip-row {
  display: flex;
  flex-wrap: wrap;
  gap: 0.35rem;
}

.workspace-chip {
  padding: 0.24rem 0.58rem;
  border-radius: 999px;
  border: 1px solid var(--border-color);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: 0.75rem;
  cursor: pointer;
  max-width: 12rem;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.workspace-chip:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.workspace-chip.active {
  border-color: var(--accent-primary);
  background: var(--accent-soft);
  color: var(--accent-primary);
  font-weight: 600;
}

.field-hint-accent {
  color: var(--accent-primary);
}

.turn-options-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(135px, 1fr));
  gap: 0.55rem;
}

.create-error-detail {
  margin-top: 0.22rem;
  font-size: 0.72rem;
  opacity: 0.86;
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
}

.fork-compact-body {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}

.fork-meta-pills {
  display: flex;
  flex-wrap: wrap;
  gap: 0.4rem;
}

.fork-pill {
  display: inline-flex;
  align-items: center;
  padding: 0.22rem 0.6rem;
  border-radius: 999px;
  border: 1px solid var(--border-color);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: 0.75rem;
  line-height: 1.25;
}

.fork-expand-link {
  align-self: flex-start;
  padding: 0.15rem 0;
  border: 0;
  background: transparent;
  color: var(--accent-primary);
  font-size: 0.78rem;
  cursor: pointer;
}

.fork-expand-link:hover {
  text-decoration: underline;
}

.create-progress {
  display: flex;
  align-items: center;
  gap: 0.55rem;
  padding: 0.65rem 0.85rem;
  border-radius: var(--radius-sm, 10px);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 35%, var(--border-color));
  background: color-mix(in srgb, var(--accent-primary) 10%, var(--bg-secondary));
  color: var(--text-primary);
  font-size: 0.82rem;
}

.create-progress-dot {
  width: 0.5rem;
  height: 0.5rem;
  border-radius: 999px;
  background: var(--accent-primary);
  flex-shrink: 0;
  animation: forkPulse 1.4s ease-in-out infinite;
}

.create-progress-dot.error {
  background: var(--color-error);
  animation: none;
}

@keyframes forkPulse {
  0%, 100% { opacity: 1; transform: scale(1); }
  50% { opacity: 0.4; transform: scale(0.8); }
}

.create-bg-pill {
  position: fixed;
  right: 1rem;
  bottom: calc(1rem + env(safe-area-inset-bottom));
  z-index: 85;
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
  padding: 0.52rem 0.9rem;
  border-radius: 999px;
  border: 1px solid color-mix(in srgb, var(--accent-primary) 40%, var(--border-color));
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: 0.8rem;
  font-weight: 500;
  box-shadow: var(--shadow-lg);
  cursor: pointer;
}

.create-bg-pill.error {
  border-color: color-mix(in srgb, var(--color-error) 50%, var(--border-color));
  color: var(--error-text, var(--color-error));
}

.ws-mode-switch {
  display: inline-flex;
  align-self: flex-start;
  padding: 2px;
  gap: 2px;
  border-radius: var(--radius-md, 8px);
  border: 1px solid var(--line);
  background: var(--bg-primary);
}

.ws-mode-btn {
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: var(--text-xs, 0.78rem);
  font-weight: 500;
  padding: 0.32rem 0.7rem;
  border-radius: var(--radius-sm, 6px);
  cursor: pointer;
  transition: background 0.14s ease, color 0.14s ease;
}

.ws-mode-btn:hover {
  color: var(--text-primary);
}

.ws-mode-btn.active {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.create-advanced-details {
  margin-top: 0.2rem;
  border-top: 1px solid color-mix(in srgb, var(--line) 70%, transparent);
  padding-top: 0.45rem;
}

.create-advanced-summary {
  cursor: pointer;
  font-size: var(--text-xs, 0.76rem);
  color: var(--text-secondary);
  user-select: none;
  list-style: none;
}

.create-advanced-summary:hover {
  color: var(--text-primary);
}

.create-advanced-summary::-webkit-details-marker {
  display: none;
}

.create-advanced-body {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
  margin-top: 0.6rem;
}

.create-advanced-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 0.45rem;
}

.create-sheet-handle {
  display: none;
}

.create-kind-tabs {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 0.25rem;
  padding: 0.22rem;
  border-radius: var(--radius-btn, 10px);
  border: 1px solid var(--border-color);
  background: var(--bg-secondary);
}

.create-kind-tab {
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: var(--text-sm, 0.84rem);
  font-weight: 500;
  padding: 0.42rem 0.75rem;
  border-radius: var(--radius-sm, 8px);
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease;
}

.create-kind-tab:hover {
  color: var(--text-primary);
}

.create-kind-tab.active {
  background: var(--bg-primary);
  color: var(--text-primary);
  font-weight: 600;
  box-shadow: var(--shadow-sm, 0 1px 2px color-mix(in srgb, var(--text-primary) 8%, transparent));
}

.create-dup-banner {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
  padding: 0.55rem 0.75rem;
  border-radius: var(--radius-btn, 10px);
  border: 1px solid color-mix(in srgb, var(--color-warning) 48%, var(--border-color));
  background: color-mix(in srgb, var(--color-warning) 12%, var(--bg-primary));
  color: var(--text-primary);
  font-size: var(--text-xs, 0.78rem);
}

.create-dup-action {
  border: 1px solid var(--accent-primary);
  background: var(--accent-soft);
  color: var(--accent-primary);
  font-family: inherit;
  font-size: var(--text-xs, 0.76rem);
  font-weight: 600;
  padding: 0.28rem 0.62rem;
  border-radius: 999px;
  cursor: pointer;
}

.create-dup-action:hover {
  background: var(--accent-primary);
  color: var(--text-on-accent);
}

.create-start-session-toggle {
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
  font-size: var(--text-xs, 0.8rem);
  color: var(--text-primary);
  cursor: pointer;
  user-select: none;
}

@media (max-width: 760px) {
  .create-modal-backdrop {
    align-items: flex-end;
    padding: 0;
  }

  .create-modal-card {
    width: 100%;
    max-width: 100%;
    max-height: 88dvh;
    border-radius: 1.25rem 1.25rem 0 0;
    border-left: 0;
    border-right: 0;
    border-bottom: 0;
    padding-bottom: env(safe-area-inset-bottom, 0px);
  }

  .create-sheet-handle {
    display: block;
    width: 2.5rem;
    height: 0.25rem;
    border-radius: 999px;
    background: color-mix(in srgb, var(--text-secondary) 32%, transparent);
    margin: 0.55rem auto 0.15rem;
    flex-shrink: 0;
  }
}
</style>
