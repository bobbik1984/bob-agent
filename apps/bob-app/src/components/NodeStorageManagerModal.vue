<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { kernelBridge } from '../native-bridge.mjs';

const props = defineProps({
  open: { type: Boolean, default: false },
  connectionId: { type: String, default: 'local' },
  nodeName: { type: String, default: 'Local' },
});

const emit = defineEmits(['close', 'archived']);
const { t } = useI18n();

const scanning = ref(false);
const compacting = ref(false);
const compactProgress = ref({ current: 0, total: 0 });
const report = ref(null);
const selectedPaths = ref(new Set());
const errorText = ref('');
const toastText = ref('');

function formatBytes(bytes) {
  const n = Number(bytes || 0);
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  if (n >= 1024 * 1024 * 1024) return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  if (n >= 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} KB`;
}

const selectableCandidates = computed(() =>
  (report.value?.candidates || []).filter(c => !c.already_archived),
);

const selectedList = computed(() =>
  (report.value?.candidates || []).filter(c => selectedPaths.value.has(c.file_path)),
);

async function runScan() {
  if (!props.open) return;
  scanning.value = true;
  errorText.value = '';
  try {
    const res = await kernelBridge.sessionArchiveScan(
      props.connectionId || 'local',
      props.nodeName || props.connectionId || 'local',
    );
    report.value = res || null;
    selectedPaths.value = new Set();
  } catch (err) {
    errorText.value = String(err?.message || err || 'SCAN_FAILED');
  } finally {
    scanning.value = false;
  }
}

function toggleSelect(filePath) {
  const next = new Set(selectedPaths.value);
  if (next.has(filePath)) next.delete(filePath);
  else next.add(filePath);
  selectedPaths.value = next;
}

async function compactSelected() {
  const items = selectedList.value;
  if (!items.length || compacting.value) return;
  compacting.value = true;
  errorText.value = '';
  toastText.value = '';
  compactProgress.value = { current: 0, total: items.length };
  let totalSaved = 0;
  let succeeded = 0;
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i];
    compactProgress.value = { current: i + 1, total: items.length };
    try {
      const digest = await kernelBridge.sessionArchiveCompact({
        connectionId: props.connectionId || 'local',
        nodeId: props.connectionId || 'local',
        nodeName: props.nodeName || props.connectionId || 'local',
        sessionId: item.session_id,
        filePath: item.file_path,
        harness: item.harness,
        workspace: item.workspace || null,
        sessionTitle: item.title || item.session_id,
        generateDigest: true,
      });
      totalSaved += Number(digest?.bytes_saved || 0);
      succeeded += 1;
    } catch (err) {
      errorText.value = String(err?.message || err || 'COMPACT_FAILED');
    }
  }
  compacting.value = false;
  if (succeeded > 0) {
    toastText.value = t('storageManagerSavedToast', {
      count: succeeded,
      saved: formatBytes(totalSaved),
    });
    emit('archived', { count: succeeded, totalSaved });
    await runScan();
  }
}

function onKeydown(e) {
  if (e.key === 'Escape' && props.open && !compacting.value) {
    emit('close');
  }
}

watch(
  () => [props.open, props.connectionId],
  ([isOpen]) => {
    if (isOpen) {
      toastText.value = '';
      runScan();
    }
  },
  { immediate: true },
);

onMounted(() => window.addEventListener('keydown', onKeydown));
onUnmounted(() => window.removeEventListener('keydown', onKeydown));
</script>

<template>
  <Teleport to="body">
    <div
      v-if="open"
      class="storage-modal-backdrop"
      role="dialog"
      aria-modal="true"
      :aria-label="t('storageManagerTitle')"
      @click.self="!compacting && emit('close')"
    >
      <div class="storage-modal-card">
        <header class="storage-modal-head">
          <div>
            <h3>{{ t('storageManagerTitle') }} · {{ nodeName }}</h3>
            <p class="storage-modal-sub">{{ t('storageManagerSubtitle') }}</p>
          </div>
          <button
            type="button"
            class="storage-close-btn"
            :disabled="compacting"
            :aria-label="t('scheduleClose')"
            @click="emit('close')"
          >
            ×
          </button>
        </header>

        <div v-if="report && report.disk_total_bytes > 0" class="storage-disk-card">
          <div class="storage-disk-row">
            <span>{{
              t('storageManagerDiskLabel', {
                used: formatBytes(report.disk_used_bytes),
                total: formatBytes(report.disk_total_bytes),
                pct: report.disk_used_pct,
              })
            }}</span>
            <strong v-if="report.total_reclaimable_bytes > 0" class="storage-reclaim-pill">
              {{ t('storageManagerReclaimable', { size: formatBytes(report.total_reclaimable_bytes) }) }}
            </strong>
          </div>
          <div class="storage-bar-track">
            <div
              class="storage-bar-fill"
              :class="{ 'is-warn': report.disk_used_pct >= 75 }"
              :style="{ width: `${Math.min(100, Math.max(2, report.disk_used_pct))}%` }"
            ></div>
          </div>
        </div>

        <p v-if="toastText" class="storage-toast" role="status">{{ toastText }}</p>
        <p v-if="errorText" class="storage-error" role="alert">{{ errorText }}</p>

        <div class="storage-body">
          <p v-if="scanning" class="storage-empty">{{ t('storageManagerScanning') }}</p>
          <p v-else-if="!report?.candidates?.length" class="storage-empty">{{ t('storageManagerEmpty') }}</p>
          <ul v-else class="storage-list">
            <li
              v-for="item in report.candidates"
              :key="item.file_path"
              class="storage-row"
              :class="{ 'is-archived': item.already_archived }"
            >
              <label class="storage-row-label">
                <input
                  type="checkbox"
                  :disabled="item.already_archived || compacting"
                  :checked="selectedPaths.has(item.file_path)"
                  @change="toggleSelect(item.file_path)"
                />
                <span class="storage-row-main">
                  <strong class="storage-row-title">{{ item.title }}</strong>
                  <small class="storage-row-meta">
                    {{ item.harness }} · {{ item.workspace || item.file_path }}
                  </small>
                </span>
                <span class="storage-row-size">
                  <strong>{{ formatBytes(item.size_bytes) }}</strong>
                  <small v-if="item.already_archived" class="storage-archived-tag">
                    {{ t('storageManagerAlreadyArchived') }}
                  </small>
                  <small v-else class="storage-est-tag">
                    -{{ formatBytes(item.estimated_reclaimable_bytes) }}
                  </small>
                </span>
              </label>
            </li>
          </ul>
        </div>

        <footer class="storage-modal-foot">
          <p class="storage-safety-note">{{ t('storageManagerSafetyNote') }}</p>
          <div class="storage-foot-actions">
            <button type="button" class="mini-ghost-btn" :disabled="compacting || scanning" @click="runScan">
              {{ t('nodeMenuRefreshNow') }}
            </button>
            <button
              type="button"
              class="primary-action-btn"
              :disabled="!selectedList.length || compacting"
              @click="compactSelected"
            >
              {{
                compacting
                  ? t('storageManagerCompacting', compactProgress)
                  : t('storageManagerCompactSelectedBtn', { count: selectedList.length })
              }}
            </button>
          </div>
        </footer>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.storage-modal-backdrop {
  position: fixed;
  inset: 0;
  z-index: 105;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 1rem;
  background: color-mix(in srgb, var(--bg-root) 66%, transparent);
  backdrop-filter: blur(12px);
}
.storage-modal-card {
  width: min(640px, 100%);
  max-height: min(86dvh, 720px);
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
  border: 1px solid var(--line);
  border-radius: 16px;
  box-shadow: var(--shadow-lg);
  overflow: hidden;
}
.storage-modal-head {
  padding: 16px 18px 12px;
  border-bottom: 1px solid var(--line);
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
}
.storage-modal-head h3 {
  margin: 0;
  font-size: var(--text-md);
  color: var(--text-primary);
}
.storage-modal-sub {
  margin: 4px 0 0;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}
.storage-close-btn {
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  border-radius: 8px;
  width: 28px;
  height: 28px;
  cursor: pointer;
}
.storage-disk-card {
  margin: 12px 18px 0;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--bg-secondary);
  border: 1px solid var(--line);
}
.storage-disk-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}
.storage-reclaim-pill {
  color: var(--accent-primary);
  font-weight: 700;
}
.storage-bar-track {
  margin-top: 8px;
  height: 6px;
  border-radius: 999px;
  background: var(--bg-tertiary);
  overflow: hidden;
}
.storage-bar-fill {
  height: 100%;
  background: var(--accent-primary);
  border-radius: 999px;
}
.storage-bar-fill.is-warn {
  background: var(--color-warning);
}
.storage-toast {
  margin: 10px 18px 0;
  padding: 8px 12px;
  border-radius: 8px;
  background: var(--success-soft, var(--bg-secondary));
  color: var(--success-text, var(--color-success));
  font-size: var(--text-xs);
}
.storage-error {
  margin: 10px 18px 0;
  padding: 8px 12px;
  border-radius: 8px;
  background: var(--error-soft, var(--bg-secondary));
  color: var(--error-text, var(--color-error));
  font-size: var(--text-xs);
}
.storage-body {
  flex: 1;
  overflow-y: auto;
  padding: 12px 18px;
}
.storage-empty {
  text-align: center;
  color: var(--text-tertiary);
  font-size: var(--text-sm);
  padding: 28px 0;
}
.storage-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.storage-row {
  border: 1px solid var(--line);
  border-radius: 10px;
  background: var(--bg-secondary);
}
.storage-row.is-archived {
  opacity: 0.7;
}
.storage-row-label {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr) auto;
  align-items: center;
  gap: 10px;
  padding: 10px 12px;
  cursor: pointer;
}
.storage-row-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.storage-row-title {
  font-size: var(--text-sm);
  color: var(--text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.storage-row-meta {
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.storage-row-size {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 2px;
  font-size: var(--text-xs);
  color: var(--text-primary);
  font-variant-numeric: tabular-nums;
}
.storage-est-tag {
  color: var(--success-text, var(--color-success));
  font-size: var(--text-2xs);
}
.storage-archived-tag {
  color: var(--text-tertiary);
  font-size: var(--text-2xs);
}
.storage-modal-foot {
  padding: 12px 18px 16px;
  border-top: 1px solid var(--line);
  background: var(--bg-secondary);
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.storage-safety-note {
  margin: 0;
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
}
.storage-foot-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
