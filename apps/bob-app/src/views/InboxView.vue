<script setup>
import { inject, ref, computed, nextTick, onMounted } from 'vue';
import FileIntakePanel from '../components/FileIntakePanel.vue';
import {
  getSparkText,
  getSparkTitle,
  getSparkBody,
  isInboxConvertedToTodo,
  isInboxImplemented,
  getInboxProjectBucket,
  extractInboxProjectFilters,
  buildInboxSections,
} from '../inbox-view-model.mjs';

const shell = inject('bobAppShell', {});
const t = shell.t || (k => k);
const inbox = shell.inbox;
const intakeMode = ref('sparks');

const inboxItems = computed(() => inbox?.inboxItems?.value || []);
const unsortedCount = computed(() => inbox?.unsortedCount?.value ?? 0);
const sortedCount = computed(() => inbox?.sortedCount?.value ?? 0);
const laterCount = computed(() => inbox?.laterCount?.value ?? 0);
const checkingImplemented = computed(() => inbox?.checkingImplemented?.value || false);
const triageDraft = computed(() => inbox?.triageDraft?.value || null);
const triageDraftBusy = computed(() => inbox?.triageDraftBusy?.value || false);
const triageStatusNotice = computed(() => inbox?.triageStatusNotice?.value || '');

const activeProjects = computed(() => {
  const projects = shell.catalog?.value?.projects || shell.projectList?.value || [];
  const imported = new Set(shell.catalog?.value?.imported_project_ids || []);
  return projects.filter(
    p =>
      p?.id &&
      p.status !== 'archived' &&
      p.id !== 'proj-default' &&
      !p.id.startsWith('__bob_') &&
      !p.id.startsWith('assistant:') &&
      !p.id.startsWith('local-project:') &&
      !p.id.startsWith('direct-project:') &&
      p.source_kind !== 'legacy_import' &&
      !imported.has(p.id),
  );
});

const pendingSuggestions = computed(() => {
  if (!triageDraft.value?.batch?.suggestions) return [];
  return triageDraft.value.batch.suggestions.filter(s => !s._applied);
});

const captureInput = computed({
  get: () => inbox?.captureInput?.value || '',
  set: v => {
    if (inbox?.captureInput) inbox.captureInput.value = v;
  },
});
const captureBusy = computed(() => inbox?.captureBusy?.value || false);
const captureRows = computed(() => {
  const lines = captureInput.value.split('\n').length;
  return Math.min(Math.max(1, lines), 4);
});

const inboxFilter = computed({
  get: () => inbox?.inboxFilter?.value || 'all',
  set: v => {
    if (inbox?.inboxFilter) inbox.inboxFilter.value = v;
  },
});

const selectedProjectFilter = ref('__all__');
const projectFilterSummary = computed(() =>
  extractInboxProjectFilters(inboxItems.value, activeProjects.value),
);
const showProjectFilterBar = computed(
  () =>
    projectFilterSummary.value.projects.length +
      (projectFilterSummary.value.unassignedCount > 0 ? 1 : 0) >
    1,
);

const sections = computed(() =>
  buildInboxSections(inboxItems.value, {
    filter: inboxFilter.value,
    projectKey: selectedProjectFilter.value,
    activeProjects: activeProjects.value,
  }),
);

const collapsedGroups = ref({});
const actionToast = ref('');
let toastTimer = null;

function showToast(msg) {
  actionToast.value = msg;
  if (toastTimer) clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    actionToast.value = '';
  }, 2400);
}

function toggleGroupCollapse(key) {
  collapsedGroups.value = {
    ...collapsedGroups.value,
    [key]: !collapsedGroups.value[key],
  };
}

function getSectionHeading(section) {
  if (section.kind === 'unsorted') return t('inboxSectionUnsorted');
  if (section.kind === 'later') return t('destKeep');
  if (section.kind === 'converted') return t('inboxSectionConverted');
  if (section.kind === 'implemented') return t('inboxSectionImplemented');
  if (section.isUnassigned) return t('inboxFilterUnassigned');
  return section.title || t('inboxOtherDest');
}

function getItemBucketLabel(item) {
  const bucket = getInboxProjectBucket(item, activeProjects.value);
  if (bucket.key !== '__unassigned__' && bucket.label) return bucket.label;
  if (item.destination_kind === 'note') return t('destNote');
  if (item.destination_kind === 'keep') return t('destKeep');
  if (item.destination_kind === 'merged') return t('destMerged');
  return '';
}

function formatTimestamp(ts) {
  if (!ts) return '';
  const d = new Date(ts);
  const now = new Date();
  const isToday = d.toDateString() === now.toDateString();
  const timeStr = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  if (isToday) return timeStr;
  return `${d.getMonth() + 1}/${d.getDate()} ${timeStr}`;
}

function getSuggestionForItem(itemId) {
  if (!triageDraft.value?.batch?.suggestions) return null;
  const idx = triageDraft.value.batch.suggestions.findIndex(
    s => Array.isArray(s.spark_ids) && s.spark_ids.includes(itemId),
  );
  if (idx === -1) return null;
  return {
    suggestion: triageDraft.value.batch.suggestions[idx],
    index: idx,
  };
}

function getDestBadgeLabel(target) {
  if (!target) return '';
  if (target.destination === 'project_todo' || target.destination_kind === 'project_todo') {
    return target.project_title || target.project_id || target.destination_label || t('destProjectTodo');
  }
  if (target.destination === 'calendar' || target.destination_kind === 'calendar' || target.destination_kind === 'todo') {
    const time = target.start_time || target.destination_label;
    return time ? `${t('destTodo')} · ${time}` : t('destTodo');
  }
  if (target.destination === 'note' || target.destination_kind === 'note') return t('destNote');
  if (target.destination === 'keep' || target.destination_kind === 'keep') return t('destKeep');
  if (target.destination === 'merged' || target.destination_kind === 'merged') return t('destMerged');
  return target.destination_label || target.destination || target.destination_kind || '';
}

function getSuggestionSelectValue(sugg) {
  if (!sugg) return '';
  if (sugg.destination === 'project_todo') {
    return `project:${sugg.project_id || (activeProjects.value[0]?.id || '')}`;
  }
  return sugg.destination;
}

function handleSuggestionSelectChange(item, suggEntry, event) {
  const val = event.target.value;
  const sugg = suggEntry?.suggestion;
  if (!sugg) return;
  if (val === '__new_project__') {
    event.target.value = getSuggestionSelectValue(sugg);
    openDetailModal(item, { focusNewProject: true, suggIndex: suggEntry.index });
    return;
  }
  if (val.startsWith('project:')) {
    const projId = val.slice(8);
    const proj = activeProjects.value.find(p => p.id === projId);
    sugg.destination = 'project_todo';
    sugg.project_id = projId;
    sugg.project_title = proj ? proj.title : projId;
  } else {
    sugg.destination = val;
  }
}

function handleCaptureKeydown(e) {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    submitCapture();
  }
}

function submitCapture() {
  if (inbox?.submitZeroDecisionCapture) {
    inbox.submitZeroDecisionCapture();
  }
}

function triggerTriageNow() {
  if (inbox?.loadTriageDraft) {
    inbox.loadTriageDraft(true);
  }
}

function dismissDraft() {
  if (inbox?.dismissTriageDraft) {
    inbox.dismissTriageDraft();
  }
}

function applySuggestion(idx) {
  if (inbox?.applyTriageSuggestion) {
    inbox.applyTriageSuggestion(idx);
  }
}

function applyAll() {
  if (inbox?.applyAllTriageSuggestions) {
    inbox.applyAllTriageSuggestions();
  }
}

function toggleItemResolution(item) {
  if (!inbox?.setItemResolution) return;
  const next = item.resolution_status === 'implemented' ? 'pending' : 'implemented';
  inbox.setItemResolution(item.id, next, item.resolution_note || null);
}

function checkGroupImplemented(section) {
  if (!inbox?.checkImplemented || checkingImplemented.value) return;
  if (section.projectId) {
    inbox.checkImplemented({ projectId: section.projectId });
  } else {
    inbox.checkImplemented({ captureIds: section.items.map(i => i.id) });
  }
}

function openTodosView() {
  if (shell.switchPrimaryDrawer) {
    shell.switchPrimaryDrawer('schedule');
  }
}

async function quickConvertToTodo(item) {
  if (!inbox?.convertToTodo || !item?.id) return;
  const bucket = getInboxProjectBucket(item, activeProjects.value);
  const matchedProject =
    bucket.key !== '__unassigned__'
      ? activeProjects.value.find(
          p => p.id === bucket.key || p.title?.toLowerCase() === bucket.label?.toLowerCase(),
        )
      : null;
  await inbox.convertToTodo(item, {
    projectId: matchedProject?.id || (bucket.key !== '__unassigned__' ? bucket.key : null),
    projectTitle: matchedProject?.title || bucket.label || null,
  });
  showToast(t('inboxConvertedToast'));
}

/* ============ Detail & Action Modal State ============ */
const detailDialogRef = ref(null);
const selectedItemId = ref(null);
const modalContentDraft = ref('');
const modalBusy = ref(false);
const modalConvertProjectId = ref('');
const modalConvertDueDate = ref('');
const modalCreatingProject = ref(false);
const modalNewProjectTitle = ref('');
const modalSuggIndex = ref(-1);

const selectedItem = computed(() =>
  inboxItems.value.find(it => it.id === selectedItemId.value) || null,
);

function dueDateStrToMs(dateStr) {
  if (!dateStr) return null;
  const [y, m, d] = dateStr.split('-').map(Number);
  if (!y || !m || !d) return null;
  return new Date(y, m - 1, d, 23, 59, 0, 0).getTime();
}

async function openDetailModal(item, opts = {}) {
  selectedItemId.value = item.id;
  modalContentDraft.value = getSparkText(item);
  modalConvertDueDate.value = '';
  modalCreatingProject.value = Boolean(opts.focusNewProject);
  modalNewProjectTitle.value = '';
  modalSuggIndex.value = opts.suggIndex ?? -1;

  const bucket = getInboxProjectBucket(item, activeProjects.value);
  const matchedProj =
    bucket.key !== '__unassigned__'
      ? activeProjects.value.find(
          p => p.id === bucket.key || p.title?.toLowerCase() === bucket.label?.toLowerCase(),
        )
      : null;
  modalConvertProjectId.value = matchedProj?.id || '';

  await nextTick();
  if (
    detailDialogRef.value &&
    typeof detailDialogRef.value.showModal === 'function' &&
    !detailDialogRef.value.open
  ) {
    detailDialogRef.value.showModal();
  }
}

function closeDetailModal() {
  if (detailDialogRef.value?.open) {
    detailDialogRef.value.close();
  }
  selectedItemId.value = null;
  modalCreatingProject.value = false;
  modalNewProjectTitle.value = '';
  modalSuggIndex.value = -1;
}

async function saveModalContent() {
  const item = selectedItem.value;
  const text = modalContentDraft.value.trim();
  if (!item || !text || modalBusy.value || !inbox?.updateItemContent) return;
  modalBusy.value = true;
  try {
    await inbox.updateItemContent(item.id, text);
  } finally {
    modalBusy.value = false;
  }
}

async function convertModalItemToTodo() {
  const item = selectedItem.value;
  if (!item || modalBusy.value || !inbox?.convertToTodo) return;
  modalBusy.value = true;
  try {
    if (modalContentDraft.value.trim() && modalContentDraft.value.trim() !== getSparkText(item).trim() && inbox?.updateItemContent) {
      await inbox.updateItemContent(item.id, modalContentDraft.value.trim());
    }
    const proj = activeProjects.value.find(p => p.id === modalConvertProjectId.value);
    await inbox.convertToTodo(item, {
      projectId: proj?.id || null,
      projectTitle: proj?.title || null,
      dueAtMs: dueDateStrToMs(modalConvertDueDate.value),
    });
    showToast(t('inboxConvertedToast'));
    closeDetailModal();
  } finally {
    modalBusy.value = false;
  }
}

function handleModalAssign(event) {
  const item = selectedItem.value;
  const rawVal = event.target.value;
  if (!item || !rawVal) return;
  if (rawVal === '__new_project__') {
    event.target.value = '';
    modalCreatingProject.value = true;
    modalNewProjectTitle.value = '';
    return;
  }
  try {
    const dest = JSON.parse(rawVal);
    if (inbox?.manuallySetItemDestination) {
      void inbox.manuallySetItemDestination(item.id, dest);
    }
  } catch (err) {
    console.error('Failed to parse destination:', err);
  }
  event.target.value = '';
}

async function confirmModalNewProject() {
  const item = selectedItem.value;
  const title = modalNewProjectTitle.value.trim();
  if (!item || !title || modalBusy.value || !inbox?.createAndAssignProject) return;
  modalBusy.value = true;
  try {
    await inbox.createAndAssignProject(item.id, title, modalSuggIndex.value);
    modalCreatingProject.value = false;
    modalNewProjectTitle.value = '';
  } finally {
    modalBusy.value = false;
  }
}

function checkModalSingleImplemented() {
  const item = selectedItem.value;
  if (!item || !inbox?.checkImplemented || checkingImplemented.value) return;
  void inbox.checkImplemented({ captureIds: [item.id] });
}

function reopenModalItem() {
  const item = selectedItem.value;
  if (!item || !inbox?.manuallySetItemDestination) return;
  void inbox.manuallySetItemDestination(item.id, null);
}

onMounted(() => {
  if (inbox?.loadInbox) {
    inbox.loadInbox();
  }
  if (inbox?.loadTriageDraft) {
    inbox.loadTriageDraft(false);
  }
});
</script>

<template>
  <div class="inbox-view" role="region" :aria-label="t('inboxTitle')">
    <!-- Top Header Bar -->
    <header class="inbox-header-bar">
      <div class="inbox-title-group">
        <h2>{{ t('inboxTitle') }}</h2>
        <small v-if="intakeMode === 'sparks'">{{ t('inboxUnsortedCount', { count: unsortedCount }) }}</small>
        <small v-else>{{ t('fileIntakeSubtitle') }}</small>
      </div>

      <div class="inbox-filter-pills" role="tablist">
        <button
          type="button"
          class="filter-pill"
          :class="{ active: intakeMode === 'sparks' }"
          @click="intakeMode = 'sparks'"
        >
          {{ t('inboxModeSparks') }}
        </button>
        <button
          type="button"
          class="filter-pill"
          :class="{ active: intakeMode === 'files' }"
          @click="intakeMode = 'files'"
        >
          {{ t('inboxModeFiles') }}
        </button>
      </div>

      <div v-if="intakeMode === 'sparks'" class="inbox-filter-pills" role="tablist">
        <button
          type="button"
          class="filter-pill"
          :class="{ active: inboxFilter === 'all' }"
          @click="inboxFilter = 'all'"
        >
          {{ t('filterAll') }} ({{ inboxItems.length }})
        </button>
        <button
          type="button"
          class="filter-pill"
          :class="{ active: inboxFilter === 'unsorted' }"
          @click="inboxFilter = 'unsorted'"
        >
          {{ t('filterUnsorted') }} ({{ unsortedCount }})
        </button>
        <button
          type="button"
          class="filter-pill"
          :class="{ active: inboxFilter === 'later' }"
          @click="inboxFilter = 'later'"
        >
          {{ t('filterLater') }} ({{ laterCount }})
        </button>
        <button
          type="button"
          class="filter-pill"
          :class="{ active: inboxFilter === 'sorted' }"
          @click="inboxFilter = 'sorted'"
        >
          {{ t('filterSorted') }} ({{ sortedCount }})
        </button>
      </div>

      <button
        v-if="intakeMode === 'sparks'"
        type="button"
        class="btn ghost tiny"
        :disabled="triageDraftBusy || !unsortedCount"
        @click="triggerTriageNow"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <path d="m12 3 1.912 5.886a2 2 0 0 0 1.272 1.272L21 12l-5.886 1.912a2 2 0 0 0-1.272 1.272L12 21l-1.912-5.886a2 2 0 0 0-1.272-1.272L3 12l5.886-1.912a2 2 0 0 0 1.272-1.272L12 3z"/>
        </svg>
        <span>{{ t('inboxTriageNowBtn') }}</span>
      </button>
    </header>

    <FileIntakePanel
      v-if="intakeMode === 'files'"
      class="inbox-scroll-body"
      :active-projects="activeProjects"
    />

    <div v-else class="inbox-scroll-body">
      <!-- Slim Single-Row Capture Bar -->
      <section class="inbox-quick-capture" aria-label="Zero-decision Capture">
        <textarea
          v-model="captureInput"
          class="inbox-quick-input"
          :placeholder="t('inboxCapturePlaceholder')"
          :disabled="captureBusy"
          :rows="captureRows"
          @keydown="handleCaptureKeydown"
        ></textarea>
        <button
          type="button"
          class="btn primary tiny"
          :disabled="captureBusy || !captureInput.trim()"
          @click="submitCapture"
        >
          {{ t('inboxCaptureSaveBtn') }}
        </button>
      </section>

      <!-- Project Filter Bar (Aligned with Todo View) -->
      <div v-if="showProjectFilterBar" class="todo-project-filter-bar">
        <button
          type="button"
          class="node-status-chip"
          :class="{ active: selectedProjectFilter === '__all__' }"
          @click="selectedProjectFilter = '__all__'"
        >
          {{ t('todoFilterAll') }} ({{ projectFilterSummary.total }})
        </button>
        <button
          v-for="proj in projectFilterSummary.projects"
          :key="proj.key"
          type="button"
          class="node-status-chip"
          :class="{ active: selectedProjectFilter === proj.key }"
          @click="selectedProjectFilter = proj.key"
        >
          {{ proj.label }} ({{ proj.count }})
        </button>
        <button
          v-if="projectFilterSummary.unassignedCount > 0"
          type="button"
          class="node-status-chip"
          :class="{ active: selectedProjectFilter === '__unassigned__' }"
          @click="selectedProjectFilter = '__unassigned__'"
        >
          {{ t('inboxFilterUnassigned') }} ({{ projectFilterSummary.unassignedCount }})
        </button>
      </div>

      <!-- Brief Action Notice -->
      <div v-if="actionToast || triageStatusNotice" class="inbox-inline-notice" role="status">
        {{ actionToast || triageStatusNotice }}
      </div>

      <!-- Compact Daily Review Banner -->
      <section
        v-if="pendingSuggestions.length > 0"
        class="daily-review-banner"
        aria-label="Daily Review Summary"
      >
        <div class="daily-review-banner-main">
          <div class="daily-review-badge">
            <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
              <path d="m12 3 1.912 5.886a2 2 0 0 0 1.272 1.272L21 12l-5.886 1.912a2 2 0 0 0-1.272 1.272L12 21l-1.912-5.886a2 2 0 0 0-1.272-1.272L3 12l5.886-1.912a2 2 0 0 0 1.272-1.272L12 3z"/>
            </svg>
            <span>{{ t('inboxDailyReviewBadge') }}</span>
            <span class="daily-review-count-pill">{{ pendingSuggestions.length }}</span>
          </div>
          <div class="daily-review-headline">
            {{ t('inboxDailyReviewHeadline', { count: pendingSuggestions.length }) }}
          </div>
        </div>
        <div class="daily-review-banner-actions">
          <button
            type="button"
            class="btn ghost tiny"
            :disabled="triageDraftBusy"
            @click="dismissDraft"
          >
            {{ t('inboxDismissTodayBtn') }}
          </button>
          <button
            type="button"
            class="btn primary tiny"
            :disabled="triageDraftBusy"
            @click="applyAll"
          >
            {{ t('inboxConfirmAllBtn') }}
          </button>
        </div>
      </section>

      <!-- Empty State -->
      <div v-if="!sections.length" class="card empty inbox-empty-state">
        <div class="inbox-empty-icon" aria-hidden="true">
          <svg viewBox="0 0 24 24"><polyline points="22 12 16 12 14 15 10 15 8 12 2 12" /><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" /></svg>
        </div>
        <h4>{{ t('inboxTitle') }}</h4>
        <p class="inbox-empty-desc">
          {{ inboxItems.length ? t('inboxEmptyFiltered') : (t('inboxZeroDecisionDesc') || t('inboxEmptyFiltered')) }}
        </p>
      </div>

      <!-- Sections (Priority Unsorted + Project Groups + Collapsed Archives) -->
      <template v-for="section in sections" :key="section.key">
        <!-- Expanded Section (Unsorted or Active Project Bucket) -->
        <section v-if="!section.collapsed" class="todo-bucket-section">
          <header v-if="section.showHeader" class="todo-bucket-header inbox-section-header">
            <button
              type="button"
              class="inbox-section-toggle"
              @click="toggleGroupCollapse(section.key)"
            >
              <span class="inbox-group-chevron" :class="{ collapsed: collapsedGroups[section.key] }">▾</span>
              <h4 class="todo-bucket-title">{{ getSectionHeading(section) }}</h4>
              <span class="subtab-count">{{ section.items.length }}</span>
            </button>
            <button
              v-if="section.kind === 'project' && section.projectId"
              type="button"
              class="todo-link-btn"
              :disabled="checkingImplemented"
              @click="checkGroupImplemented(section)"
            >
              {{ checkingImplemented ? t('inboxCheckingImplemented') : t('inboxCheckImplementedBtn') }}
            </button>
          </header>

          <div
            v-show="!section.showHeader || !collapsedGroups[section.key]"
            class="todo-group-list"
          >
            <article
              v-for="item in section.items"
              :key="item.id"
              class="todo-compact-row inbox-compact-row"
              :class="{
                done: isInboxImplemented(item),
                'has-suggestion': getSuggestionForItem(item.id) && !getSuggestionForItem(item.id).suggestion._applied && item.triage_status !== 'sorted',
              }"
            >
              <button
                type="button"
                class="schedule-check-btn"
                :class="{ checked: isInboxImplemented(item) }"
                :aria-label="isInboxImplemented(item) ? t('inboxMarkPending') : t('inboxMarkImplemented')"
                @click="toggleItemResolution(item)"
              >
                <svg v-if="isInboxImplemented(item)" class="check-svg" viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M20 6 9 17l-5-5" />
                </svg>
              </button>

              <div class="todo-row-body">
                <div class="todo-row-head">
                  <button
                    type="button"
                    class="todo-row-title inbox-row-title-ellipsis"
                    :aria-label="t('inboxOpenDetailLabel')"
                    @click="openDetailModal(item)"
                  >
                    {{ getSparkTitle(item) }}
                  </button>
                  <span
                    v-if="item.triage_status !== 'sorted'"
                    class="todo-progress-pill"
                  >
                    {{ t('inboxStatusUnsorted') }}
                  </span>
                  <span
                    v-if="isInboxConvertedToTodo(item)"
                    class="inbox-converted-pill"
                  >
                    {{ t('inboxConvertedTodoBadge') }}
                  </span>
                </div>

                <div
                  v-if="getItemBucketLabel(item) || formatTimestamp(item.created_at) || getSparkBody(item) || item.resolution_note"
                  class="todo-row-meta"
                >
                  <span v-if="getItemBucketLabel(item)" class="todo-meta-chip">
                    {{ getItemBucketLabel(item) }}
                  </span>
                  <span v-if="formatTimestamp(item.created_at)" class="todo-meta-context">
                    {{ formatTimestamp(item.created_at) }}
                  </span>
                  <span v-if="item.resolution_note || getSparkBody(item)" class="todo-meta-note">
                    {{ item.resolution_note || getSparkBody(item) }}
                  </span>
                </div>

                <!-- Sleek 1-line inline AI suggestion confirmation strip -->
                <div
                  v-if="getSuggestionForItem(item.id) && !getSuggestionForItem(item.id).suggestion._applied && item.triage_status !== 'sorted'"
                  class="inbox-inline-suggestion"
                >
                  <span class="inbox-sugg-label">
                    {{ t('inboxSuggestionsStrip', { dest: getDestBadgeLabel(getSuggestionForItem(item.id).suggestion) }) }}
                  </span>
                  <select
                    class="inbox-sugg-select"
                    :value="getSuggestionSelectValue(getSuggestionForItem(item.id).suggestion)"
                    @change="handleSuggestionSelectChange(item, getSuggestionForItem(item.id), $event)"
                  >
                    <optgroup :label="t('modeProjectShort')">
                      <option v-for="p in activeProjects" :key="p.id" :value="`project:${p.id}`">
                        {{ p.title }}
                      </option>
                      <option value="__new_project__">{{ t('inboxNewProjectOption') }}</option>
                    </optgroup>
                    <optgroup :label="t('inboxOtherDest')">
                      <option value="todo">{{ t('destTodo') }}</option>
                      <option value="note">{{ t('destNote') }}</option>
                      <option value="keep">{{ t('destKeep') }}</option>
                    </optgroup>
                  </select>
                  <button
                    type="button"
                    class="todo-pin-btn"
                    :disabled="triageDraftBusy"
                    @click="applySuggestion(getSuggestionForItem(item.id).index)"
                  >
                    {{ t('confirm') }}
                  </button>
                </div>
              </div>

              <!-- Single Lightweight Trailing Action -->
              <div class="todo-row-trailing">
                <button
                  v-if="isInboxConvertedToTodo(item)"
                  type="button"
                  class="todo-link-btn"
                  @click="openTodosView"
                >
                  {{ t('inboxOpenInTodoBtn') }}
                </button>
                <button
                  v-else
                  type="button"
                  class="todo-pin-btn"
                  @click="quickConvertToTodo(item)"
                >
                  {{ t('inboxConvertToTodoBtn') }}
                </button>
              </div>
            </article>
          </div>
        </section>

        <!-- Collapsed Archives (Moved to Todos / Implemented) -->
        <details
          v-else
          class="todo-section todo-collapsible-bucket todo-completed-archive"
        >
          <summary>
            {{ getSectionHeading(section) }}
            <span class="subtab-count">{{ section.items.length }}</span>
          </summary>
          <div class="todo-group-list">
            <article
              v-for="item in section.items"
              :key="item.id"
              class="todo-compact-row inbox-compact-row"
              :class="{ done: isInboxImplemented(item) }"
            >
              <button
                type="button"
                class="schedule-check-btn"
                :class="{ checked: isInboxImplemented(item) }"
                :aria-label="isInboxImplemented(item) ? t('inboxMarkPending') : t('inboxMarkImplemented')"
                @click="toggleItemResolution(item)"
              >
                <svg v-if="isInboxImplemented(item)" class="check-svg" viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M20 6 9 17l-5-5" />
                </svg>
              </button>
              <div class="todo-row-body">
                <div class="todo-row-head">
                  <button
                    type="button"
                    class="todo-row-title inbox-row-title-ellipsis"
                    @click="openDetailModal(item)"
                  >
                    {{ getSparkTitle(item) }}
                  </button>
                </div>
                <div
                  v-if="getItemBucketLabel(item) || formatTimestamp(item.created_at) || item.resolution_note || getSparkBody(item)"
                  class="todo-row-meta"
                >
                  <span v-if="getItemBucketLabel(item)" class="todo-meta-chip">
                    {{ getItemBucketLabel(item) }}
                  </span>
                  <span v-if="formatTimestamp(item.created_at)" class="todo-meta-context">
                    {{ formatTimestamp(item.created_at) }}
                  </span>
                  <span v-if="item.resolution_note || getSparkBody(item)" class="todo-meta-note">
                    {{ item.resolution_note || getSparkBody(item) }}
                  </span>
                </div>
              </div>
              <div class="todo-row-trailing">
                <button
                  v-if="isInboxConvertedToTodo(item)"
                  type="button"
                  class="todo-link-btn"
                  @click="openTodosView"
                >
                  {{ t('inboxOpenInTodoBtn') }}
                </button>
              </div>
            </article>
          </div>
        </details>
      </template>
    </div>

    <!-- Detail & Action Modal (Matches ScheduleView editor dialog) -->
    <dialog
      ref="detailDialogRef"
      class="schedule-editor inbox-detail-dialog"
      aria-labelledby="inbox-detail-modal-title"
      @cancel.prevent="closeDetailModal"
      @click="event => { if (event.target === detailDialogRef) closeDetailModal(); }"
    >
      <div v-if="selectedItem" class="quick-schedule-form hub-card">
        <header class="schedule-editor-header">
          <h3 id="inbox-detail-modal-title">{{ t('inboxDetailTitle') }}</h3>
          <div class="schedule-editor-header-actions">
            <button type="button" class="mini-ghost-btn" :disabled="modalBusy" @click="closeDetailModal">
              {{ t('scheduleClose') }}
            </button>
          </div>
        </header>

        <div class="schedule-editor-body">
          <textarea
            v-model="modalContentDraft"
            rows="4"
            class="inbox-modal-textarea"
            :placeholder="t('inboxEditContentPlaceholder')"
            :disabled="modalBusy"
          ></textarea>
          <div class="inbox-modal-inline-actions">
            <button
              type="button"
              class="btn primary tiny"
              :disabled="!modalContentDraft.trim() || modalBusy"
              @click="saveModalContent"
            >
              {{ t('save') }}
            </button>
          </div>

          <!-- Convert to Todo Panel -->
          <div class="inbox-modal-panel">
            <div class="inbox-modal-panel-head">
              <strong>{{ t('inboxConvertToTodoBtn') }}</strong>
              <small>{{ t('inboxConvertModalHint') }}</small>
            </div>
            <div v-if="isInboxConvertedToTodo(selectedItem)" class="inbox-modal-inline-actions">
              <span class="inbox-converted-pill">{{ t('inboxConvertedTodoBadge') }}</span>
              <button type="button" class="mini-ghost-btn" @click="() => { closeDetailModal(); openTodosView(); }">
                {{ t('inboxOpenInTodoBtn') }}
              </button>
            </div>
            <div v-else class="inbox-modal-convert-grid">
              <select v-model="modalConvertProjectId" class="inbox-modal-select" :disabled="modalBusy">
                <option value="">{{ t('todoFilterPersonal') }}</option>
                <option v-for="p in activeProjects" :key="p.id" :value="p.id">{{ p.title }}</option>
              </select>
              <input
                v-model="modalConvertDueDate"
                type="date"
                class="inbox-modal-date"
                :aria-label="t('inboxDueOptionalLabel')"
                :disabled="modalBusy"
              />
              <button
                type="button"
                class="btn primary tiny"
                :disabled="modalBusy"
                @click="convertModalItemToTodo"
              >
                {{ t('inboxConvertToTodoBtn') }}
              </button>
            </div>
          </div>

          <!-- Destination & Resolution Actions -->
          <div class="inbox-modal-panel">
            <div class="inbox-modal-panel-head">
              <strong>{{ t('inboxActionDestination') }}</strong>
              <span v-if="selectedItem.triage_status === 'sorted'" class="todo-meta-chip">
                {{ getDestBadgeLabel(selectedItem) }}
              </span>
            </div>

            <div class="inbox-modal-inline-actions">
              <select
                class="inbox-modal-select"
                :disabled="modalBusy"
                @change="handleModalAssign"
              >
                <option value="" disabled selected>{{ t('inboxAssignToProject') }}</option>
                <optgroup :label="t('modeProjectShort')">
                  <option
                    v-for="p in activeProjects"
                    :key="p.id"
                    :value="JSON.stringify({ kind: 'project_todo', refId: p.id, label: p.title })"
                  >
                    {{ p.title }}
                  </option>
                  <option value="__new_project__">{{ t('inboxNewProjectOption') }}</option>
                </optgroup>
                <optgroup :label="t('inboxOtherDest')">
                  <option :value="JSON.stringify({ kind: 'note', label: getSparkTitle(selectedItem) })">
                    {{ t('destNote') }}
                  </option>
                  <option :value="JSON.stringify({ kind: 'keep', label: 'Keep' })">
                    {{ t('destKeep') }}
                  </option>
                </optgroup>
              </select>
              <button
                v-if="selectedItem.triage_status === 'sorted'"
                type="button"
                class="mini-ghost-btn"
                :disabled="modalBusy"
                @click="reopenModalItem"
              >
                {{ t('inboxReopenBtn') }}
              </button>
            </div>

            <div v-if="modalCreatingProject" class="inbox-modal-inline-actions">
              <input
                v-model="modalNewProjectTitle"
                type="text"
                :placeholder="t('inboxNewProjectPlaceholder')"
                :disabled="modalBusy"
                @keydown.enter.prevent="confirmModalNewProject"
              />
              <button
                type="button"
                class="btn primary tiny"
                :disabled="!modalNewProjectTitle.trim() || modalBusy"
                @click="confirmModalNewProject"
              >
                {{ t('inboxNewProjectCreateBtn') }}
              </button>
              <button type="button" class="mini-ghost-btn" @click="modalCreatingProject = false">
                {{ t('cancel') }}
              </button>
            </div>

            <div v-if="selectedItem.triage_status === 'sorted'" class="inbox-modal-inline-actions">
              <button
                type="button"
                class="mini-ghost-btn"
                :disabled="modalBusy"
                @click="toggleItemResolution(selectedItem)"
              >
                {{ isInboxImplemented(selectedItem) ? t('inboxMarkPending') : t('inboxMarkImplemented') }}
              </button>
              <button
                v-if="selectedItem.destination_kind === 'project_todo'"
                type="button"
                class="mini-ghost-btn"
                :disabled="checkingImplemented"
                @click="checkModalSingleImplemented"
              >
                {{ checkingImplemented ? t('inboxCheckingImplemented') : t('inboxCheckImplementedBtn') }}
              </button>
            </div>

            <p v-if="selectedItem.resolution_note" class="schedule-time-context">
              {{ selectedItem.resolution_note }}
            </p>
          </div>
        </div>
      </div>
    </dialog>
  </div>
</template>

<style scoped>
.inbox-quick-capture {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  background: var(--bg-primary);
  border: 1px solid var(--line);
  border-radius: var(--radius-card);
  padding: 0.45rem 0.65rem;
}

.inbox-quick-input {
  flex: 1;
  min-width: 0;
  border: 0;
  outline: none;
  background: transparent;
  color: var(--text-primary);
  font: inherit;
  font-size: var(--text-sm);
  line-height: 1.4;
  resize: none;
  padding: 0.15rem 0;
}

.inbox-inline-notice {
  font-size: var(--text-xs);
  color: var(--accent-primary);
  background: var(--accent-soft);
  padding: 0.35rem 0.65rem;
  border-radius: var(--radius-sm);
}

.todo-bucket-section {
  display: grid;
  gap: 0.35rem;
  margin-bottom: 0.65rem;
}

.todo-bucket-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
  padding: 0 0.15rem;
}

.inbox-section-toggle {
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
  background: transparent;
  border: 0;
  padding: 0;
  color: inherit;
  cursor: pointer;
}

.todo-bucket-title {
  margin: 0;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-secondary);
  letter-spacing: 0.02em;
}

.inbox-group-chevron {
  display: inline-block;
  font-size: 0.8rem;
  color: var(--text-secondary);
  transition: transform 0.15s ease;
}

.inbox-group-chevron.collapsed {
  transform: rotate(-90deg);
}

.todo-group-list {
  background: var(--bg-primary);
  border: 1px solid var(--line);
  border-radius: var(--radius-card);
  overflow: hidden;
}

.todo-compact-row {
  display: flex;
  align-items: flex-start;
  gap: 0.6rem;
  padding: 0.58rem 0.75rem;
  border-bottom: 1px solid var(--line);
  transition: background 0.14s ease;
}

.todo-compact-row:last-child {
  border-bottom: 0;
}

.todo-compact-row:hover {
  background: var(--bg-secondary);
}

.todo-compact-row.done {
  opacity: 0.65;
}

.todo-compact-row.done .todo-row-title {
  text-decoration: line-through;
}

.todo-compact-row.has-suggestion {
  background: var(--bg-secondary);
}

.todo-row-body {
  flex: 1;
  min-width: 0;
  display: grid;
  gap: 0.2rem;
}

.todo-row-head {
  display: flex;
  align-items: baseline;
  gap: 0.4rem;
  min-width: 0;
}

.todo-row-title {
  background: transparent;
  border: 0;
  padding: 0;
  margin: 0;
  text-align: left;
  font: inherit;
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--text-primary);
  cursor: pointer;
}

.inbox-row-title-ellipsis {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
}

.todo-row-title:hover {
  color: var(--accent-primary);
}

.todo-progress-pill,
.inbox-converted-pill {
  flex-shrink: 0;
  font-size: var(--text-2xs);
  font-weight: 600;
  padding: 0.04rem 0.36rem;
  border-radius: var(--radius-pill);
  background: var(--accent-soft);
  color: var(--accent-primary);
}

.todo-row-meta {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  flex-wrap: wrap;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  min-width: 0;
}

.todo-meta-chip {
  font-size: var(--text-2xs);
  padding: 0.04rem 0.38rem;
  border-radius: var(--radius-pill);
  border: 1px solid var(--line);
  color: var(--text-secondary);
  background: var(--bg-secondary);
}

.todo-meta-context {
  color: var(--text-secondary);
  flex-shrink: 0;
}

.todo-meta-note {
  color: var(--text-tertiary);
  overflow: hidden;
  display: -webkit-box;
  -webkit-line-clamp: 1;
  -webkit-box-orient: vertical;
  min-width: 0;
  flex: 1 1 8rem;
}

.todo-row-trailing {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  flex-shrink: 0;
}

.todo-pin-btn,
.todo-link-btn {
  display: inline-flex;
  align-items: center;
  text-decoration: none;
  background: transparent;
  border: 1px solid var(--line);
  border-radius: var(--radius-btn);
  padding: 0.16rem 0.48rem;
  font-size: var(--text-2xs);
  color: var(--text-secondary);
  cursor: pointer;
  white-space: nowrap;
}

.todo-pin-btn:hover,
.todo-link-btn:hover {
  color: var(--accent-primary);
  border-color: var(--accent-primary);
  background: var(--accent-soft);
}

.inbox-inline-suggestion {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  flex-wrap: wrap;
  margin-top: 0.2rem;
}

.inbox-sugg-label {
  font-size: var(--text-2xs);
  color: var(--accent-primary);
  font-weight: 600;
}

.inbox-sugg-select {
  padding: 0.12rem 0.4rem;
  font-size: var(--text-2xs);
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--bg-primary);
  color: var(--text-primary);
  max-width: 11rem;
}

.todo-collapsible-bucket {
  margin-top: 0.5rem;
}

.todo-collapsible-bucket > summary {
  cursor: pointer;
  padding: 0.45rem 0.15rem;
  color: var(--text-secondary);
  font-size: var(--text-xs);
  font-weight: 600;
}

.todo-collapsible-bucket > .todo-group-list {
  margin-top: 0.25rem;
}

.inbox-modal-panel {
  display: flex;
  flex-direction: column;
  gap: 0.45rem;
  padding: 0.65rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-secondary);
}

.inbox-modal-panel-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 0.5rem;
  flex-wrap: wrap;
}

.inbox-modal-panel-head strong {
  font-size: var(--text-xs);
  color: var(--text-primary);
}

.inbox-modal-panel-head small {
  font-size: var(--text-2xs);
  color: var(--text-secondary);
}

.inbox-modal-convert-grid {
  display: flex;
  align-items: center;
  gap: 0.45rem;
  flex-wrap: wrap;
}

.inbox-modal-select,
.inbox-modal-date {
  flex: 1 1 8rem;
  min-width: 0;
  padding: 0.35rem 0.5rem;
  border-radius: var(--radius-sm);
  border: 1px solid var(--line);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-xs);
}

.inbox-modal-inline-actions {
  display: flex;
  align-items: center;
  gap: 0.45rem;
  flex-wrap: wrap;
}

.inbox-empty-state {
  text-align: center;
  padding: 2.5rem 1.25rem;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 0.45rem;
  border: 1px dashed var(--line);
  background: var(--bg-primary);
  border-radius: var(--radius-card);
}

.inbox-empty-icon {
  width: 40px;
  height: 40px;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 50%;
  background: var(--bg-secondary);
  color: var(--text-tertiary);
}

.inbox-empty-icon svg {
  width: 22px;
  height: 22px;
  stroke: currentColor;
  stroke-width: 1.8;
  fill: none;
}

.inbox-empty-state h4 {
  font-size: var(--text-md);
  color: var(--text-primary);
  margin: 0;
}

.inbox-empty-desc {
  font-size: var(--text-sm);
  color: var(--text-secondary);
  max-width: 420px;
  line-height: 1.5;
  margin: 0;
}
</style>
