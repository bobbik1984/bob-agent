<script setup>
import { computed, inject, onMounted, onUnmounted, reactive, ref } from 'vue';
import { isTauri } from '@tauri-apps/api/core';
import { kernelBridge } from '../native-bridge.mjs';
import {
  applyCandidateOverrides,
  createFileIntakeController,
  createProgressTracker,
  formatByteSize,
  isClientPointInRect,
  isLowRiskCandidate,
  markCommittedDuplicatesOnRemaining,
  shouldAcceptProgressEvent,
  splitLowRiskBatch,
  summarizeDiskUsage,
} from '../file-intake-controller.mjs';

const props = defineProps({
  activeProjects: {
    type: Array,
    default: () => [],
  },
});

const shell = inject('bobAppShell', {});
const t = shell.t || ((key, params) => {
  if (!params) return key;
  return `${key} ${JSON.stringify(params)}`;
});

const controller = createFileIntakeController(kernelBridge);

const dropzoneRef = ref(null);
const status = ref(null);
const loadingStatus = ref(false);
const busyStaging = ref(false);
const busyCommit = ref(false);
const busySearch = ref(false);
const busyReconcile = ref(false);
const errorBanner = ref('');
const usageWarningBanner = ref('');
const noticeBanner = ref('');

const archiveRootInput = ref('');
const managedUnsortedInput = ref('');
const manualPathsInput = ref('');
const isDraggingOver = ref(false);

const batchId = ref('');
const activeCommitBatchId = ref('');
const activeCommitActionId = ref('');
const stagedItems = ref([]);
const overrides = reactive({});
const ruleKeywords = reactive({});
const outcomes = ref([]);
const undoStates = reactive({});

const progressState = ref(null);
const usageRaw = ref({
  estimated_additional_bytes: 0,
  staging_occupied_bytes: 0,
  verified_archive_bytes: 0,
});

const searchQuery = ref('');
const searchHits = ref([]);
const searchExecuted = ref(false);

let disposed = false;
let unlistenDragDrop = null;
let unlistenProgress = null;
let progressTracker = createProgressTracker('');

const projectPresets = computed(() =>
  (props.activeProjects || [])
    .filter(p => p?.id)
    .map(p => [String(p.title || p.name || p.id), String(p.id)]),
);

const authorizedProjectIds = computed(() =>
  (props.activeProjects || []).map(p => p.id).filter(Boolean),
);

const effectiveCandidates = computed(() =>
  applyCandidateOverrides(stagedItems.value, overrides),
);

const effectiveMap = computed(() => {
  const m = Object.create(null);
  for (const item of effectiveCandidates.value) {
    if (item?.intake_item_id) m[item.intake_item_id] = item;
  }
  return m;
});

const usageSummary = computed(() => summarizeDiskUsage(usageRaw.value));
const batchSplit = computed(() => splitLowRiskBatch(effectiveCandidates.value));
const validStagedCount = computed(
  () => effectiveCandidates.value.filter(item => item.ok && item.intake_item_id).length,
);

const progressPercent = computed(() => {
  if (!progressState.value || !progressState.value.total_bytes) return 0;
  return Math.min(
    100,
    Math.round((progressState.value.bytes_copied / progressState.value.total_bytes) * 100),
  );
});

function formatErrorCode(err) {
  const code = typeof err === 'string' ? err : err?.message || String(err || '');
  const keyMap = {
    FILE_INTAKE_SYNCED_DIR_BLOCKED: 'fileIntakeErrSyncedDir',
    FILE_INTAKE_REPARSE_OR_LINK_BLOCKED: 'fileIntakeErrReparseBlocked',
    FILE_INTAKE_TARGET_EXISTS: 'fileIntakeErrTargetExists',
    FILE_INTAKE_INSUFFICIENT_SPACE: 'fileIntakeErrInsufficientSpace',
    FILE_INTAKE_SOURCE_CHANGED: 'fileIntakeErrSourceChanged',
    FILE_INTAKE_CANCELLED: 'fileIntakeErrCancelled',
    FILE_INTAKE_CHECKSUM_MISMATCH: 'fileIntakeErrChecksumMismatch',
    FILE_INTAKE_NOT_CONFIGURED: 'fileIntakeErrNotConfigured',
    FILE_INTAKE_UNAUTHORIZED: 'fileIntakeErrUnauthorized',
    FILE_INTAKE_CONFIG_CORRUPT: 'fileIntakeErrConfigCorrupt',
    FILE_INTAKE_CONFLICT: 'fileIntakeErrConflict',
    FILE_INTAKE_UNDO_FAILED: 'fileIntakeUndoFailed',
  };
  const k = keyMap[code];
  return k ? t(k) : `${t('fileIntakeErrGeneric')} (${code || 'UNKNOWN'})`;
}

function formatIneligibleReason(reason) {
  const map = {
    NOT_CONFIGURED: 'fileIntakeReasonNotConfigured',
    OUTSIDE_MANAGED_UNSORTED: 'fileIntakeReasonOutsideUnsorted',
    CROSS_VOLUME: 'fileIntakeReasonCrossVolume',
    HARD_LINK_OR_REPARSE: 'fileIntakeReasonHardLink',
    SYNCED_OR_CLOUD_DIR: 'fileIntakeReasonSyncedDir',
    SOURCE_CHANGED: 'fileIntakeReasonSourceChanged',
    TARGET_EXISTS: 'fileIntakeReasonTargetExists',
    UNSUPPORTED_PLATFORM: 'fileIntakeReasonUnsupported',
  };
  const k = map[reason];
  return k ? t(k) : reason || '';
}

function syncOverridesForItems(items) {
  for (const key of Object.keys(overrides)) {
    delete overrides[key];
  }
  for (const key of Object.keys(ruleKeywords)) {
    delete ruleKeywords[key];
  }
  for (const item of items) {
    if (!item.intake_item_id) continue;
    overrides[item.intake_item_id] = {
      project_id: item.project_id ?? '',
      category: item.category || 'other',
      sensitivity: item.sensitivity || 'local_standard',
      version_label: item.version_label || '',
      target_subpath: '',
      target_file_name: item.file_name || '',
      use_fast_move: false,
    };
    const stem = (item.file_name || '').replace(/\.[^.]+$/, '');
    ruleKeywords[item.intake_item_id] = item.matched_keywords?.[0] || stem;
  }
}

function isPositionInsideDropzone(position) {
  const el = dropzoneRef.value;
  if (!el || typeof el.getBoundingClientRect !== 'function') return false;
  const dpr = Number(typeof window !== 'undefined' ? window.devicePixelRatio : 1) || 1;
  return isClientPointInRect(position, el.getBoundingClientRect(), dpr);
}

async function refreshStatus() {
  if (disposed) return;
  loadingStatus.value = true;
  errorBanner.value = '';
  try {
    const res = await controller.loadStatus();
    if (disposed) return;
    status.value = res;
    if (res?.archive_root_dir && !archiveRootInput.value) {
      archiveRootInput.value = res.archive_root_dir;
    }
    if (res?.managed_unsorted_dir && !managedUnsortedInput.value) {
      managedUnsortedInput.value = res.managed_unsorted_dir;
    }
    usageRaw.value = {
      ...usageRaw.value,
      staging_occupied_bytes: res?.staging_occupied_bytes ?? 0,
      verified_archive_bytes: res?.verified_archive_bytes ?? 0,
    };
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  } finally {
    if (!disposed) loadingStatus.value = false;
  }
}

async function saveConfig() {
  if (disposed || busyCommit.value) return;
  errorBanner.value = '';
  noticeBanner.value = '';
  try {
    const res = await controller.configure({
      archiveRootDir: archiveRootInput.value.trim(),
      managedUnsortedDir: managedUnsortedInput.value.trim() || null,
    });
    if (disposed) return;
    status.value = res;
    noticeBanner.value = t('fileIntakeConfigSavedNotice');
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  }
}

async function handleReconcile() {
  if (disposed || busyCommit.value || busyStaging.value || busyReconcile.value) return;
  busyReconcile.value = true;
  errorBanner.value = '';
  noticeBanner.value = '';
  try {
    const report = await controller.reconcile();
    if (disposed) return;
    noticeBanner.value = t('fileIntakeReconcileDone', {
      failed: report?.failed_uncommitted ?? 0,
      backfilled: report?.backfilled_committed ?? 0,
      conflict: report?.conflict_paused ?? 0,
    });
    await refreshStatus();
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  } finally {
    if (!disposed) busyReconcile.value = false;
  }
}

async function stagePathsList(paths) {
  if (disposed || busyStaging.value || busyCommit.value || busyReconcile.value) return;
  const cleaned = (paths || []).map(p => String(p || '').trim()).filter(Boolean);
  if (cleaned.length === 0) return;

  busyStaging.value = true;
  errorBanner.value = '';
  noticeBanner.value = '';
  outcomes.value = [];
  try {
    const res = await controller.stagePaths({
      paths: cleaned,
      presets: projectPresets.value,
    });
    if (disposed) return;
    batchId.value = res?.batch_id || '';
    stagedItems.value = Array.isArray(res?.items) ? res.items : [];
    syncOverridesForItems(stagedItems.value);
    usageRaw.value = {
      estimated_additional_bytes: res?.estimated_additional_bytes ?? 0,
      staging_occupied_bytes: res?.staging_occupied_bytes ?? 0,
      verified_archive_bytes: res?.verified_archive_bytes ?? 0,
    };
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  } finally {
    if (!disposed) busyStaging.value = false;
  }
}

async function stageFromManualInput() {
  const lines = manualPathsInput.value
    .split(/\r?\n/)
    .map(s => s.trim().replace(/^"(.*)"$/, '$1'))
    .filter(Boolean);
  if (lines.length === 0) return;
  await stagePathsList(lines);
}

function clearStaged() {
  if (busyCommit.value || busyStaging.value) return;
  batchId.value = '';
  stagedItems.value = [];
  outcomes.value = [];
  progressState.value = null;
  usageRaw.value = {
    ...usageRaw.value,
    estimated_additional_bytes: 0,
  };
}

function normalizedOverridesForCommit() {
  const normalized = {};
  for (const [itemId, ov] of Object.entries(overrides)) {
    normalized[itemId] = {
      ...ov,
      project_id: ov.project_id ? String(ov.project_id).trim() : null,
      version_label: ov.version_label ? String(ov.version_label).trim() : null,
      target_subpath: ov.target_subpath ? String(ov.target_subpath).trim() : null,
      target_file_name: ov.target_file_name ? String(ov.target_file_name).trim() : null,
    };
  }
  return normalized;
}

async function commitSelected(onlyLowRisk) {
  if (disposed || busyCommit.value || busyStaging.value || busyReconcile.value) return;
  if (!batchId.value || validStagedCount.value === 0) return;

  const commitBatchId = batchId.value;
  const normalized = normalizedOverridesForCommit();
  const effectiveNow = applyCandidateOverrides(stagedItems.value, normalized);
  const splitNow = splitLowRiskBatch(effectiveNow);
  const targets = onlyLowRisk
    ? splitNow.lowRisk
    : effectiveNow.filter(item => item.ok && item.intake_item_id);
  if (targets.length === 0) return;

  busyCommit.value = true;
  activeCommitBatchId.value = commitBatchId;
  activeCommitActionId.value = '';
  progressTracker = createProgressTracker(commitBatchId);
  errorBanner.value = '';
  usageWarningBanner.value = '';
  noticeBanner.value = '';
  progressState.value = { bytes_copied: 0, total_bytes: 0 };

  try {
    const res = await controller.commitBatch({
      batchId: commitBatchId,
      candidates: targets,
      overrides: normalized,
    });
    if (disposed || activeCommitBatchId.value !== commitBatchId) return;

    outcomes.value = Array.isArray(res?.outcomes) ? res.outcomes : [];
    usageRaw.value = {
      estimated_additional_bytes: 0,
      staging_occupied_bytes: res?.staging_occupied_bytes ?? 0,
      verified_archive_bytes: res?.verified_archive_bytes ?? 0,
    };
    const committedIds = new Set(outcomes.value.filter(o => o.ok).map(o => o.intake_item_id));
    if (batchId.value === commitBatchId) {
      const remaining = stagedItems.value.filter(item => !committedIds.has(item.intake_item_id));
      stagedItems.value = markCommittedDuplicatesOnRemaining(
        remaining,
        targets,
        outcomes.value,
      );
    }
    const postUsageWarning = res?.usage_error ? formatErrorCode(res.usage_error) : '';
    await refreshStatus();
    if (!disposed && postUsageWarning) {
      usageWarningBanner.value = postUsageWarning;
    }
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  } finally {
    if (!disposed) {
      busyCommit.value = false;
      activeCommitBatchId.value = '';
      activeCommitActionId.value = '';
      progressTracker = createProgressTracker('');
      progressState.value = null;
    }
  }
}

async function cancelActiveBatch() {
  const targetBatch = activeCommitBatchId.value || batchId.value;
  if (!targetBatch) return;
  try {
    const cancelled = await controller.cancelBatch(targetBatch);
    if (disposed) return;
    noticeBanner.value = cancelled
      ? t('fileIntakeCancellingNotice')
      : t('fileIntakeCancelNotActiveNotice');
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  }
}

async function handleRememberRule(item) {
  const ov = overrides[item.intake_item_id];
  const kw = (ruleKeywords[item.intake_item_id] || '').trim();
  if (!ov?.project_id || !kw) return;
  errorBanner.value = '';
  try {
    await controller.rememberRule({
      scope: 'user',
      keyword: kw,
      projectId: ov.project_id,
      category: ov.category || 'other',
      suggestedSubpath: ov.target_subpath?.trim() || null,
    });
    if (!disposed) noticeBanner.value = t('fileIntakeRuleSavedNotice');
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  }
}

function formatUndoFailureMessage(failureCode) {
  if (failureCode === 'RESTORE_PATH_OCCUPIED' || failureCode === 'TARGET_EXISTS') {
    return t('fileIntakeUndoConflictHint');
  }
  if (failureCode === 'ARCHIVED_FILE_MISSING') {
    return t('fileIntakeUndoMissingErr');
  }
  if (
    failureCode === 'TARGET_MODIFIED_CANNOT_RESTORE_OLD_BYTES' ||
    failureCode === 'ARCHIVED_IDENTITY_OR_LINK_INVALID' ||
    failureCode === 'RESTORED_IDENTITY_MISMATCH'
  ) {
    return t('fileIntakeUndoModifiedErr');
  }
  if (failureCode === 'RESTORE_DIR_INVALID') {
    return t('fileIntakeUndoDirInvalidErr');
  }
  return formatErrorCode(failureCode || 'FILE_INTAKE_UNDO_FAILED');
}

async function handleUndo(actionId, useAltPath = false) {
  if (!actionId) return;
  errorBanner.value = '';
  noticeBanner.value = '';
  if (!undoStates[actionId]) {
    undoStates[actionId] = {
      busy: false,
      conflict: false,
      recoverableAltPath: false,
      conflictMessage: '',
      altPath: '',
      result: null,
    };
  }
  const state = undoStates[actionId];
  state.busy = true;
  try {
    const alt = useAltPath && state.altPath.trim() ? state.altPath.trim() : null;
    const res = await controller.undoArchive({
      targetActionId: actionId,
      restoreToAlternatePath: alt,
    });
    if (disposed) return;
    state.result = res;
    if (res?.stage === 'committed') {
      state.conflict = false;
      state.recoverableAltPath = false;
      state.conflictMessage = '';
      noticeBanner.value = t('fileIntakeUndoSuccess');
      await refreshStatus();
      if (!disposed && searchExecuted.value && searchQuery.value.trim()) {
        await runSearch();
      }
    } else if (res?.stage === 'conflict_paused') {
      const fc = res?.failure_code || '';
      const recoverable = fc === 'RESTORE_PATH_OCCUPIED' || fc === 'TARGET_EXISTS';
      state.conflict = true;
      state.recoverableAltPath = recoverable;
      state.conflictMessage = formatUndoFailureMessage(fc);
    } else {
      state.conflict = false;
      state.recoverableAltPath = false;
      state.conflictMessage = '';
      errorBanner.value = formatUndoFailureMessage(res?.failure_code || 'FILE_INTAKE_UNDO_FAILED');
    }
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  } finally {
    if (!disposed) state.busy = false;
  }
}

async function runSearch() {
  if (disposed) return;
  searchExecuted.value = true;
  busySearch.value = true;
  errorBanner.value = '';
  try {
    const res = await controller.search({
      query: searchQuery.value,
      authorizedProjects: authorizedProjectIds.value,
      limit: 50,
    });
    if (disposed) return;
    searchHits.value = Array.isArray(res?.hits) ? res.hits : [];
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  } finally {
    if (!disposed) busySearch.value = false;
  }
}

async function handleOpenHit(hit) {
  if (!hit?.replica_id || disposed) return;
  errorBanner.value = '';
  try {
    await controller.openReplica(hit.replica_id, authorizedProjectIds.value);
  } catch (err) {
    if (!disposed) errorBanner.value = formatErrorCode(err);
  }
}

onMounted(async () => {
  await refreshStatus();
  if (disposed) return;
  if (isTauri()) {
    try {
      const [{ getCurrentWebview }, { listen }] = await Promise.all([
        import('@tauri-apps/api/webview'),
        import('@tauri-apps/api/event'),
      ]);
      if (disposed) return;

      const dropUnlisten = await getCurrentWebview().onDragDropEvent(async event => {
        if (disposed) return;
        const type = event?.payload?.type;
        const inZone = isPositionInsideDropzone(event?.payload?.position);
        if (type === 'enter' || type === 'over') {
          isDraggingOver.value = inZone;
        } else if (type === 'leave') {
          isDraggingOver.value = false;
        } else if (type === 'drop') {
          isDraggingOver.value = false;
          if (!inZone) return;
          const droppedPaths = event?.payload?.paths || [];
          if (droppedPaths.length > 0) {
            await stagePathsList(droppedPaths);
          }
        }
      });
      if (disposed) {
        if (typeof dropUnlisten === 'function') dropUnlisten();
        return;
      }
      unlistenDragDrop = dropUnlisten;

      const progUnlisten = await listen('file-intake-progress', event => {
        if (disposed) return;
        const payload = event?.payload;
        if (!shouldAcceptProgressEvent(payload, progressTracker)) {
          return;
        }
        if (payload.action_id) {
          activeCommitActionId.value = payload.action_id;
        }
        progressState.value = payload;
      });
      if (disposed) {
        if (typeof progUnlisten === 'function') progUnlisten();
        return;
      }
      unlistenProgress = progUnlisten;
    } catch {
      // Non-fatal in non-webview environments
    }
  }
});

onUnmounted(() => {
  disposed = true;
  if (typeof unlistenDragDrop === 'function') {
    unlistenDragDrop();
    unlistenDragDrop = null;
  }
  if (typeof unlistenProgress === 'function') {
    unlistenProgress();
    unlistenProgress = null;
  }
});
</script>

<template>
  <div class="fi-root">
    <section v-if="status && !status.desktop_supported" class="fi-card fi-banner-warning">
      {{ t('fileIntakeDesktopOnly') }}
    </section>

    <section v-if="errorBanner" class="fi-card fi-banner-error" role="alert">
      {{ errorBanner }}
    </section>
    <section v-if="usageWarningBanner" class="fi-card fi-banner-warning" role="status">
      {{ usageWarningBanner }}
    </section>
    <section v-if="noticeBanner" class="fi-card fi-banner-success" role="status">
      {{ noticeBanner }}
    </section>

    <section
      v-if="status && status.incomplete_count > 0"
      class="fi-card fi-banner-warning fi-row-between"
    >
      <span>{{ t('fileIntakeReconcileBanner', { count: status.incomplete_count }) }}</span>
      <button
        type="button"
        class="btn primary tiny"
        :disabled="busyReconcile || busyCommit"
        @click="handleReconcile"
      >
        {{ t('fileIntakeReconcileBtn') }}
      </button>
    </section>

    <!-- Local Private Directory Configuration -->
    <section class="fi-card">
      <div class="fi-row-between">
        <h3>{{ t('fileIntakeConfigHeading') }}</h3>
        <button
          type="button"
          class="btn ghost tiny"
          :disabled="loadingStatus"
          @click="refreshStatus"
        >
          {{ t('fileIntakeReloadStatusBtn') }}
        </button>
      </div>
      <div class="fi-config-grid">
        <label class="fi-field">
          <span>{{ t('fileIntakeArchiveRootLabel') }}</span>
          <input
            v-model="archiveRootInput"
            type="text"
            class="fi-input"
            :placeholder="t('fileIntakeArchiveRootPlaceholder')"
          />
        </label>
        <label class="fi-field">
          <span>{{ t('fileIntakeManagedUnsortedLabel') }}</span>
          <input
            v-model="managedUnsortedInput"
            type="text"
            class="fi-input"
            :placeholder="t('fileIntakeManagedUnsortedPlaceholder')"
          />
        </label>
        <div class="fi-config-actions">
          <button
            type="button"
            class="btn primary tiny"
            :disabled="!archiveRootInput.trim() || busyCommit"
            @click="saveConfig"
          >
            {{ t('fileIntakeSaveConfigBtn') }}
          </button>
        </div>
      </div>
    </section>

    <!-- Three Explicit Disk Usage Metrics -->
    <section class="fi-usage-grid">
      <div class="fi-usage-card">
        <span class="fi-usage-label">{{ t('fileIntakeUsageEstimatedLabel') }}</span>
        <strong class="fi-usage-value">{{ usageSummary.estimatedLabel }}</strong>
      </div>
      <div class="fi-usage-card">
        <span class="fi-usage-label">{{ t('fileIntakeUsageStagingLabel') }}</span>
        <strong class="fi-usage-value">{{ usageSummary.stagingLabel }}</strong>
      </div>
      <div class="fi-usage-card">
        <span class="fi-usage-label">{{ t('fileIntakeUsageArchiveLabel') }}</span>
        <strong class="fi-usage-value">{{ usageSummary.archiveLabel }}</strong>
      </div>
    </section>

    <!-- Isolated Unsorted Dropzone & Manual Path Staging -->
    <section
      ref="dropzoneRef"
      class="fi-card fi-dropzone"
      :class="{ active: isDraggingOver }"
      role="region"
      :aria-label="t('fileIntakeDropTitle')"
    >
      <div class="fi-drop-header">
        <strong>{{ t('fileIntakeDropTitle') }}</strong>
        <p>{{ t('fileIntakeDropHint') }}</p>
      </div>
      <div class="fi-manual-stage">
        <label class="fi-field">
          <span>{{ t('fileIntakeManualPathsLabel') }}</span>
          <textarea
            v-model="manualPathsInput"
            rows="2"
            class="fi-textarea"
            :placeholder="t('fileIntakeManualPathsPlaceholder')"
            :disabled="busyStaging || busyCommit"
          />
        </label>
        <div class="fi-row-actions">
          <button
            type="button"
            class="btn primary tiny"
            :disabled="busyStaging || busyCommit || !manualPathsInput.trim()"
            @click="stageFromManualInput"
          >
            {{ t('fileIntakeStageBtn') }}
          </button>
          <button
            v-if="stagedItems.length > 0"
            type="button"
            class="btn ghost tiny"
            :disabled="busyCommit || busyStaging"
            @click="clearStaged"
          >
            {{ t('fileIntakeClearStagedBtn') }}
          </button>
        </div>
      </div>
    </section>

    <!-- Staged Batch Confirmation Table -->
    <section v-if="stagedItems.length > 0" class="fi-card">
      <div class="fi-row-between fi-batch-bar">
        <span>
          {{
            t('fileIntakeBatchSummary', {
              total: stagedItems.length,
              lowRisk: batchSplit.lowRisk.length,
              review: batchSplit.attention.length,
            })
          }}
        </span>
        <div class="fi-row-actions">
          <button
            type="button"
            class="btn ghost tiny"
            :disabled="busyCommit || busyStaging || busyReconcile || batchSplit.lowRisk.length === 0"
            @click="commitSelected(true)"
          >
            {{ t('fileIntakeConfirmLowRiskBtn') }}
          </button>
          <button
            type="button"
            class="btn primary tiny"
            :disabled="busyCommit || busyStaging || busyReconcile || validStagedCount === 0"
            @click="commitSelected(false)"
          >
            {{ t('fileIntakeConfirmAllBtn') }}
          </button>
          <button
            v-if="busyCommit"
            type="button"
            class="btn danger tiny"
            @click="cancelActiveBatch"
          >
            {{ t('fileIntakeCancelBtn') }}
          </button>
        </div>
      </div>

      <div v-if="progressState && busyCommit" class="fi-progress-box">
        <div class="fi-progress-bar">
          <div class="fi-progress-fill" :style="{ width: `${progressPercent}%` }" />
        </div>
        <small>
          {{
            t('fileIntakeProgressLabel', {
              copied: formatByteSize(progressState.bytes_copied),
              total: formatByteSize(progressState.total_bytes),
            })
          }}
          <span v-if="activeCommitActionId"> ({{ activeCommitActionId }})</span>
        </small>
      </div>

      <div class="fi-staged-list">
        <article
          v-for="item in stagedItems"
          :key="item.intake_item_id || item.source_path"
          class="fi-staged-row"
          :class="{ 'fi-row-error': !item.ok }"
        >
          <div class="fi-staged-head">
            <div class="fi-file-title">
              <strong>{{ item.file_name }}</strong>
              <small>{{ formatByteSize(item.byte_len) }}</small>
              <code v-if="item.content_sha256" class="fi-sha">
                {{ item.content_sha256.slice(0, 12) }}
              </code>
            </div>
            <div class="fi-badges">
              <span v-if="!item.ok" class="fi-badge fi-badge-error">
                {{ formatErrorCode(item.error_code) }}
              </span>
              <span
                v-if="(effectiveMap[item.intake_item_id] || item).has_exact_duplicate"
                class="fi-badge fi-badge-warning"
              >
                {{ t('fileIntakeDupExactBadge') }}
              </span>
              <span
                v-if="(effectiveMap[item.intake_item_id] || item).batch_duplicate"
                class="fi-badge fi-badge-warning"
              >
                {{ t('fileIntakeBatchDupBadge') }}
              </span>
              <span
                v-if="(effectiveMap[item.intake_item_id] || item).same_name_different_content"
                class="fi-badge fi-badge-warning"
              >
                {{ t('fileIntakeSameNameDiffBadge') }}
              </span>
              <span
                v-if="item.ok && isLowRiskCandidate(effectiveMap[item.intake_item_id] || item)"
                class="fi-badge fi-badge-success"
              >
                {{ item.reason_code }}
              </span>
            </div>
          </div>

          <div v-if="item.ok && overrides[item.intake_item_id]" class="fi-controls-grid">
            <label class="fi-field">
              <span>{{ t('fileIntakeColProject') }}</span>
              <select v-model="overrides[item.intake_item_id].project_id" class="fi-select">
                <option value="">{{ t('fileIntakeUnassignedProject') }}</option>
                <option v-for="proj in activeProjects" :key="proj.id" :value="proj.id">
                  {{ proj.title || proj.name || proj.id }}
                </option>
              </select>
            </label>

            <label class="fi-field">
              <span>{{ t('fileIntakeColCategory') }}</span>
              <select v-model="overrides[item.intake_item_id].category" class="fi-select">
                <option value="drawing">{{ t('fileIntakeCatDrawing') }}</option>
                <option value="model">{{ t('fileIntakeCatModel') }}</option>
                <option value="render">{{ t('fileIntakeCatRender') }}</option>
                <option value="doc">{{ t('fileIntakeCatDoc') }}</option>
                <option value="finance">{{ t('fileIntakeCatFinance') }}</option>
                <option value="other">{{ t('fileIntakeCatOther') }}</option>
              </select>
            </label>

            <label class="fi-field">
              <span>{{ t('fileIntakeColSensitivity') }}</span>
              <select v-model="overrides[item.intake_item_id].sensitivity" class="fi-select">
                <option value="local_standard">{{ t('fileIntakeSensLocalStandard') }}</option>
                <option value="local_restricted">{{ t('fileIntakeSensLocalRestricted') }}</option>
                <option value="confirmed_table">{{ t('fileIntakeSensConfirmedTable') }}</option>
                <option value="unclassified">{{ t('fileIntakeSensUnclassified') }}</option>
              </select>
            </label>

            <label class="fi-field">
              <span>{{ t('fileIntakeColVersion') }}</span>
              <input
                v-model="overrides[item.intake_item_id].version_label"
                type="text"
                class="fi-input"
              />
            </label>

            <label class="fi-field">
              <span>{{ t('fileIntakeColTargetSubpath') }}</span>
              <input
                v-model="overrides[item.intake_item_id].target_subpath"
                type="text"
                class="fi-input"
              />
            </label>

            <label class="fi-field">
              <span>{{ t('fileIntakeColTargetFileName') }}</span>
              <input
                v-model="overrides[item.intake_item_id].target_file_name"
                type="text"
                class="fi-input"
              />
            </label>

            <div class="fi-mode-cell">
              <label class="fi-checkbox">
                <input
                  v-model="overrides[item.intake_item_id].use_fast_move"
                  type="checkbox"
                  :disabled="!item.fast_move_eligible"
                />
                <span>
                  {{
                    item.fast_move_eligible
                      ? t('fileIntakeFastMoveLabel')
                      : t('fileIntakeCopyModeLabel')
                  }}
                </span>
              </label>
              <small v-if="!item.fast_move_eligible && item.fast_move_ineligible_reason">
                {{ t('fileIntakeFastMoveIneligiblePrefix') }}:
                {{ formatIneligibleReason(item.fast_move_ineligible_reason) }}
              </small>
            </div>

            <div class="fi-rule-cell">
              <input
                v-model="ruleKeywords[item.intake_item_id]"
                type="text"
                class="fi-input"
                :placeholder="t('fileIntakeKeywordPlaceholder')"
              />
              <button
                type="button"
                class="btn ghost tiny"
                :disabled="
                  !overrides[item.intake_item_id].project_id ||
                  !ruleKeywords[item.intake_item_id]?.trim()
                "
                @click="handleRememberRule(item)"
              >
                {{ t('fileIntakeRememberRuleBtn') }}
              </button>
            </div>
          </div>
        </article>
      </div>
    </section>

    <!-- Batch Commit Outcomes & Conflict-Safe Undo -->
    <section v-if="outcomes.length > 0" class="fi-card">
      <h3>{{ t('fileIntakeOutcomesHeading') }}</h3>
      <div class="fi-outcomes-list">
        <div v-for="out in outcomes" :key="out.action_id" class="fi-outcome-row">
          <div class="fi-row-between">
            <div>
              <span
                class="fi-badge"
                :class="out.ok ? 'fi-badge-success' : 'fi-badge-error'"
              >
                {{ out.ok ? t('fileIntakeOutcomeOk') : t('fileIntakeOutcomeFail') }}
              </span>
              <code class="fi-path">{{ out.target_path || out.error_code }}</code>
            </div>
            <button
              v-if="out.ok"
              type="button"
              class="btn ghost tiny"
              :disabled="undoStates[out.action_id]?.busy"
              @click="handleUndo(out.action_id, false)"
            >
              {{ t('fileIntakeUndoBtn') }}
            </button>
          </div>

          <div v-if="undoStates[out.action_id]?.conflict" class="fi-undo-conflict">
            <small :class="{ 'fi-warn-text': !undoStates[out.action_id].recoverableAltPath }">
              {{ undoStates[out.action_id].conflictMessage || t('fileIntakeUndoConflictHint') }}
            </small>
            <div v-if="undoStates[out.action_id].recoverableAltPath" class="fi-row-actions">
              <input
                v-model="undoStates[out.action_id].altPath"
                type="text"
                class="fi-input"
                :placeholder="t('fileIntakeUndoAltPathPlaceholder')"
              />
              <button
                type="button"
                class="btn primary tiny"
                :disabled="!undoStates[out.action_id].altPath.trim() || undoStates[out.action_id]?.busy"
                @click="handleUndo(out.action_id, true)"
              >
                {{ t('fileIntakeUndoRetryBtn') }}
              </button>
            </div>
          </div>
        </div>
      </div>
    </section>

    <!-- Persistent Recent Undoable Archives (Survives Reload & New Batches) -->
    <section v-if="status?.recent_undoable_actions?.length > 0" class="fi-card">
      <h3>{{ t('fileIntakeRecentUndoHeading') }}</h3>
      <div class="fi-outcomes-list">
        <div
          v-for="act in status.recent_undoable_actions"
          :key="act.action_id"
          class="fi-outcome-row"
        >
          <div class="fi-row-between">
            <div class="fi-hit-main">
              <div class="fi-hit-head">
                <strong>{{ act.canonical_name }}</strong>
                <span v-if="act.project_id" class="fi-badge">{{ act.project_id }}</span>
                <span class="fi-badge">{{ act.intent }}</span>
              </div>
              <code v-if="act.target_path" class="fi-path">{{ act.target_path }}</code>
            </div>
            <button
              type="button"
              class="btn ghost tiny"
              :disabled="undoStates[act.action_id]?.busy"
              @click="handleUndo(act.action_id, false)"
            >
              {{ t('fileIntakeUndoBtn') }}
            </button>
          </div>

          <div v-if="undoStates[act.action_id]?.conflict" class="fi-undo-conflict">
            <small :class="{ 'fi-warn-text': !undoStates[act.action_id].recoverableAltPath }">
              {{ undoStates[act.action_id].conflictMessage || t('fileIntakeUndoConflictHint') }}
            </small>
            <div v-if="undoStates[act.action_id].recoverableAltPath" class="fi-row-actions">
              <input
                v-model="undoStates[act.action_id].altPath"
                type="text"
                class="fi-input"
                :placeholder="t('fileIntakeUndoAltPathPlaceholder')"
              />
              <button
                type="button"
                class="btn primary tiny"
                :disabled="!undoStates[act.action_id].altPath.trim() || undoStates[act.action_id]?.busy"
                @click="handleUndo(act.action_id, true)"
              >
                {{ t('fileIntakeUndoRetryBtn') }}
              </button>
            </div>
          </div>
        </div>
      </div>
    </section>

    <!-- Permission-Filtered Chinese Multi-Token Search -->
    <section class="fi-card">
      <h3>{{ t('fileIntakeSearchHeading') }}</h3>
      <p v-if="authorizedProjectIds.length === 0" class="fi-muted">
        {{ t('fileIntakeNoProjectsWarn') }}
      </p>
      <div class="fi-search-bar">
        <input
          v-model="searchQuery"
          type="search"
          class="fi-input"
          :placeholder="t('fileIntakeSearchPlaceholder')"
          @keydown.enter="runSearch"
        />
        <button
          type="button"
          class="btn primary tiny"
          :disabled="busySearch || !searchQuery.trim() || authorizedProjectIds.length === 0"
          @click="runSearch"
        >
          {{ t('fileIntakeSearchBtn') }}
        </button>
      </div>

      <p v-if="searchExecuted && searchHits.length === 0" class="fi-muted fi-top-gap">
        {{ t('fileIntakeSearchEmpty') }}
      </p>

      <div v-if="searchHits.length > 0" class="fi-search-results">
        <article v-for="hit in searchHits" :key="hit.version_id" class="fi-hit-row">
          <div class="fi-hit-main">
            <div class="fi-hit-head">
              <strong>{{ hit.canonical_name }}</strong>
              <span v-if="hit.version_label" class="fi-badge">{{ hit.version_label }}</span>
              <span v-if="hit.project_id" class="fi-badge">{{ hit.project_id }}</span>
              <span class="fi-badge">{{ hit.category }}</span>
              <span class="fi-badge">
                {{ t('fileIntakeIntakeCountBadge', { count: hit.intake_count }) }}
              </span>
            </div>
            <div class="fi-hit-meta">
              <small>{{ formatByteSize(hit.byte_len) }}</small>
              <code v-if="hit.location_path" class="fi-path">{{ hit.location_path }}</code>
              <small v-if="hit.availability !== 'available'" class="fi-warn-text">
                {{ t('fileIntakeUnavailablePrefix') }}: {{ hit.unavailable_reason || hit.availability }}
              </small>
            </div>
          </div>
          <div class="fi-row-actions">
            <button
              type="button"
              class="btn ghost tiny"
              :disabled="!hit.replica_id || hit.availability !== 'available'"
              @click="handleOpenHit(hit)"
            >
              {{ t('fileIntakeOpenBtn') }}
            </button>
            <button
              v-if="hit.archive_action_id"
              type="button"
              class="btn ghost tiny"
              :disabled="undoStates[hit.archive_action_id]?.busy"
              @click="handleUndo(hit.archive_action_id, false)"
            >
              {{ t('fileIntakeUndoBtn') }}
            </button>
          </div>
        </article>
      </div>

      <div
        v-for="hit in searchHits.filter(h => h.archive_action_id && undoStates[h.archive_action_id]?.conflict)"
        :key="`undo_${hit.archive_action_id}`"
        class="fi-undo-conflict"
      >
        <small :class="{ 'fi-warn-text': !undoStates[hit.archive_action_id].recoverableAltPath }">
          {{ hit.canonical_name }}:
          {{ undoStates[hit.archive_action_id].conflictMessage || t('fileIntakeUndoConflictHint') }}
        </small>
        <div v-if="undoStates[hit.archive_action_id].recoverableAltPath" class="fi-row-actions">
          <input
            v-model="undoStates[hit.archive_action_id].altPath"
            type="text"
            class="fi-input"
            :placeholder="t('fileIntakeUndoAltPathPlaceholder')"
          />
          <button
            type="button"
            class="btn primary tiny"
            :disabled="
              !undoStates[hit.archive_action_id].altPath.trim() ||
              undoStates[hit.archive_action_id]?.busy
            "
            @click="handleUndo(hit.archive_action_id, true)"
          >
            {{ t('fileIntakeUndoRetryBtn') }}
          </button>
        </div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.fi-root {
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}

.fi-card {
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  border-radius: var(--radius-card);
  padding: 0.85rem 1rem;
}

.fi-card h3 {
  margin: 0;
  font-size: var(--text-md);
  color: var(--text-primary);
}

.fi-row-between {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.75rem;
}

.fi-row-actions {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
}

.fi-banner-warning {
  background: var(--warning-soft);
  color: var(--warning-text);
  border-color: var(--color-warning);
}

.fi-banner-error {
  background: var(--error-soft);
  color: var(--error-text);
  border-color: var(--color-error);
}

.fi-banner-success {
  background: var(--success-soft);
  color: var(--success-text);
  border-color: var(--color-success);
}

.fi-config-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(14rem, 1fr));
  gap: 0.65rem;
  align-items: end;
  margin-top: 0.65rem;
}

.fi-field {
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.fi-input,
.fi-select,
.fi-textarea {
  width: 100%;
  box-sizing: border-box;
  background: var(--bg-primary);
  color: var(--text-primary);
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  padding: 0.4rem 0.55rem;
  font-size: var(--text-sm);
}

.fi-usage-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(11rem, 1fr));
  gap: 0.65rem;
}

.fi-usage-card {
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  border-radius: var(--radius-card);
  padding: 0.7rem 0.9rem;
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
}

.fi-usage-label {
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.fi-usage-value {
  font-size: var(--text-md);
  color: var(--text-primary);
}

.fi-dropzone {
  border-style: dashed;
  background: var(--bg-tertiary);
}

.fi-dropzone.active {
  border-color: var(--accent-primary);
  background: var(--accent-soft);
}

.fi-drop-header p {
  margin: 0.25rem 0 0;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.fi-manual-stage {
  display: flex;
  flex-direction: column;
  gap: 0.5rem;
  margin-top: 0.65rem;
}

.fi-progress-box {
  margin-top: 0.65rem;
  display: flex;
  flex-direction: column;
  gap: 0.25rem;
}

.fi-progress-bar {
  height: 0.4rem;
  background: var(--bg-tertiary);
  border-radius: var(--radius-sm);
  overflow: hidden;
}

.fi-progress-fill {
  height: 100%;
  background: var(--accent-primary);
}

.fi-staged-list,
.fi-outcomes-list,
.fi-search-results {
  display: flex;
  flex-direction: column;
  gap: 0.6rem;
  margin-top: 0.75rem;
}

.fi-staged-row,
.fi-outcome-row,
.fi-hit-row {
  background: var(--bg-primary);
  border: 1px solid var(--line);
  border-radius: var(--radius-sm);
  padding: 0.65rem 0.8rem;
}

.fi-staged-row.fi-row-error {
  border-color: var(--color-error);
}

.fi-staged-head,
.fi-hit-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem;
  flex-wrap: wrap;
}

.fi-file-title {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
  color: var(--text-primary);
}

.fi-badges {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  flex-wrap: wrap;
}

.fi-badge {
  display: inline-block;
  font-size: var(--text-xs);
  padding: 0.1rem 0.45rem;
  border-radius: var(--radius-sm);
  background: var(--bg-tertiary);
  color: var(--text-secondary);
}

.fi-badge-warning {
  background: var(--warning-soft);
  color: var(--warning-text);
}

.fi-badge-error {
  background: var(--error-soft);
  color: var(--error-text);
}

.fi-badge-success {
  background: var(--success-soft);
  color: var(--success-text);
}

.fi-controls-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(11rem, 1fr));
  gap: 0.55rem;
  margin-top: 0.65rem;
}

.fi-mode-cell {
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.fi-checkbox {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  color: var(--text-primary);
}

.fi-rule-cell {
  display: flex;
  align-items: center;
  gap: 0.4rem;
}

.fi-undo-conflict {
  margin-top: 0.5rem;
  padding-top: 0.5rem;
  border-top: 1px solid var(--line);
  display: flex;
  flex-direction: column;
  gap: 0.4rem;
}

.fi-search-bar {
  display: flex;
  gap: 0.5rem;
  margin-top: 0.65rem;
}

.fi-hit-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.75rem;
}

.fi-hit-main {
  display: flex;
  flex-direction: column;
  gap: 0.3rem;
}

.fi-hit-meta {
  display: flex;
  align-items: center;
  gap: 0.5rem;
  flex-wrap: wrap;
  color: var(--text-secondary);
}

.fi-sha,
.fi-path {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  word-break: break-all;
}

.fi-muted {
  color: var(--text-secondary);
  font-size: var(--text-xs);
  margin: 0;
}

.fi-top-gap {
  margin-top: 0.5rem;
}

.fi-warn-text {
  color: var(--warning-text);
}
</style>
