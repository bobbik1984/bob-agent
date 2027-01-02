<script setup>
import { computed, onBeforeUnmount, reactive, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

const props = defineProps({
  card: {
    type: Object,
    required: true,
  },
  busy: {
    type: Boolean,
    default: false,
  },
  previewArtifact: {
    type: Function,
    default: null,
  },
});

const emit = defineEmits([
  'approve',
  'reject',
  'open-takeover',
  'save-routine',
  'orch-accept',
  'orch-continue',
  'orch-inspect',
  'undo-todo',
]);

const { t } = useI18n();

const kind = computed(() => props.card?.kind || 'info');
const status = computed(() => props.card?.status || 'pending');
const isPending = computed(() => !props.card?.status || props.card?.status === 'pending');

const orchestrationMeta = computed(() => {
  if (kind.value !== 'orchestration_review' && kind.value !== 'offload_result') return null;
  const raw = props.card?.technicalDetail ?? props.card?.technical_detail;
  if (!raw) return null;
  if (typeof raw === 'object') return raw;
  try {
    return JSON.parse(String(raw));
  } catch {
    return null;
  }
});

const orchestrationArtifacts = computed(() => {
  const list = orchestrationMeta.value?.artifacts;
  return Array.isArray(list) ? list : [];
});

const followupDraft = ref('');
watch(
  () => orchestrationMeta.value?.suggested_next_prompt,
  val => {
    if (!followupDraft.value && val) {
      followupDraft.value = String(val);
    }
  },
  { immediate: true },
);

const artifactThumbs = reactive({});
const artifactLoading = reactive({});
const artifactFailed = reactive({});
let isDisposed = false;
let previewGeneration = 0;

function revokeAllArtifactBlobUrls() {
  if (typeof URL?.revokeObjectURL === 'function') {
    for (const val of Object.values(artifactThumbs)) {
      if (typeof val === 'string' && val.startsWith('blob:')) {
        URL.revokeObjectURL(val);
      }
    }
  }
  for (const k of Object.keys(artifactThumbs)) delete artifactThumbs[k];
  for (const k of Object.keys(artifactLoading)) delete artifactLoading[k];
  for (const k of Object.keys(artifactFailed)) delete artifactFailed[k];
}

watch(
  () => props.card?.id,
  () => {
    previewGeneration += 1;
    revokeAllArtifactBlobUrls();
  },
);

onBeforeUnmount(() => {
  isDisposed = true;
  previewGeneration += 1;
  revokeAllArtifactBlobUrls();
});

async function loadArtifactThumbnail(artifact) {
  const key = artifact?.path_or_url;
  if (!key || artifactThumbs[key] || artifactLoading[key] || typeof props.previewArtifact !== 'function') {
    return;
  }
  const gen = previewGeneration;
  artifactLoading[key] = true;
  artifactFailed[key] = false;
  try {
    const res = await props.previewArtifact(artifact);
    if (isDisposed || gen !== previewGeneration) {
      if (typeof res === 'string' && res.startsWith('blob:') && typeof URL?.revokeObjectURL === 'function') {
        URL.revokeObjectURL(res);
      }
      return;
    }
    if (res && typeof res === 'string') {
      artifactThumbs[key] = res;
    } else {
      artifactFailed[key] = true;
    }
  } catch {
    if (!isDisposed && gen === previewGeneration) {
      artifactFailed[key] = true;
    }
  } finally {
    if (!isDisposed && gen === previewGeneration) {
      artifactLoading[key] = false;
    }
  }
}

function submitOrchContinue() {
  if (!orchestrationMeta.value) return;
  const trimmed = followupDraft.value.trim();
  if (!trimmed) return;
  emit('orch-continue', {
    ...orchestrationMeta.value,
    custom_prompt: trimmed,
  });
}

const resolvedIcon = computed(() => {
  if (props.card?.icon) {
    const raw = String(props.card.icon).toLowerCase();
    if (['calendar', 'weather', 'browser', 'shield', 'file', 'terminal', 'routine', 'spark'].includes(raw)) {
      return raw;
    }
  }
  switch (kind.value) {
    case 'takeover':
      return 'browser';
    case 'approval':
      return 'shield';
    case 'routine_draft':
      return 'routine';
    case 'info':
    default:
      return 'spark';
  }
});

const showHeaderIcon = computed(() => ['approval', 'takeover', 'routine_draft'].includes(kind.value));

const TODO_ID_RE = /\b(TODO-\d{8}-\d{2,4})\b/;

function parseToneAndClean(raw) {
  const s = String(raw || '').trim();
  if (!s) return { text: '', tone: 'neutral' };
  if (s.startsWith('\u2705')) return { text: s.slice(1).trim(), tone: 'ok' };
  if (s.startsWith('\u274c')) return { text: s.slice(1).trim(), tone: 'warn' };
  if (s.startsWith('\u26a0')) return { text: s.replace(/^\u26a0\ufe0f?\s*/, '').trim(), tone: 'warn' };
  return { text: s, tone: 'neutral' };
}

function classifyItemTone(statusText, detailText) {
  const combined = `${statusText} ${detailText}`;
  if (/\bP1\b/i.test(combined)) return 'p1';
  if (/进行中|in[_\s-]?progress|active|已在待办/i.test(combined)) return 'ok';
  if (/逾期|overdue|未录入|blocked/i.test(combined)) return 'warn';
  return 'neutral';
}

const activeItemGroup = ref('all');
watch(
  () => props.card?.id,
  () => {
    activeItemGroup.value = 'all';
  },
);

const normalizedItems = computed(() => {
  if (!Array.isArray(props.card?.items)) return [];
  return props.card.items.map(item => {
    const rawTitle = typeof item === 'string' ? item : String(item?.title || '');
    const rawDetail = typeof item === 'string' ? '' : String(item?.detail || '');
    const rawStatus = typeof item === 'string' ? '' : String(item?.status || '');
    const idMatch = rawDetail.match(TODO_ID_RE) || rawTitle.match(TODO_ID_RE);
    const codeId = idMatch ? idMatch[1] : '';
    const statusParts = rawStatus.split(/[·•]/).map(p => p.trim()).filter(Boolean);
    const group = statusParts.length >= 2 ? statusParts[0] : '';
    const priorityMatch = rawStatus.match(/\b(P[0-3])\b/i);
    const priority = priorityMatch ? priorityMatch[1].toUpperCase() : '';
    const metaRest = statusParts
      .filter((p, idx) => !(idx === 0 && group && activeItemGroup.value !== 'all'))
      .filter(p => !/^P[0-3]$/i.test(p))
      .join(' · ');
    return {
      title: rawTitle,
      detail: rawDetail,
      status: rawStatus,
      codeId,
      group,
      priority,
      metaRest: metaRest || rawStatus,
      tone: classifyItemTone(rawStatus, rawDetail),
    };
  });
});

const itemGroups = computed(() => {
  if (normalizedItems.value.length < 4) return [];
  const counts = new Map();
  for (const item of normalizedItems.value) {
    if (!item.group) continue;
    counts.set(item.group, (counts.get(item.group) || 0) + 1);
  }
  if (counts.size < 2) return [];
  return Array.from(counts.entries()).map(([name, count]) => ({ name, count }));
});

const filteredItems = computed(() => {
  if (activeItemGroup.value === 'all' || itemGroups.value.length === 0) {
    return normalizedItems.value;
  }
  return normalizedItems.value.filter(it => it.group === activeItemGroup.value);
});

const hasAnyItemCodeId = computed(() => normalizedItems.value.some(it => Boolean(it.codeId)));

const decoratedFields = computed(() =>
  visibleFields.value.map(field => {
    const parsed = parseToneAndClean(field?.value);
    const clean =
      kind.value === 'approval' && parsed.text.length > 180
        ? `${parsed.text.replace(/\s+/g, ' ').slice(0, 179)}…`
        : parsed.text;
    return {
      label: field?.label || '',
      value: clean,
      tone: parsed.tone,
      long: clean.length > 48 || clean.includes('\n'),
    };
  }),
);

const riskBadgeLabel = computed(() => {
  switch (props.card?.riskLevel) {
    case 'side_effect':
      return t('cardRiskSideEffect');
    case 'irreversible':
      return t('cardRiskIrreversible');
    case 'settings':
      return t('cardRiskSettings');
    default:
      return '';
  }
});

const statusBadgeLabel = computed(() => {
  switch (status.value) {
    case 'running':
      return t('cardRunning');
    case 'failed':
      return t('cardFailed');
    case 'approved':
      return t('cardApproved');
    case 'rejected':
      return t('cardRejected');
    case 'expired':
      return t('cardExpired');
    case 'auto_dismissed':
      return t('cardHandledInChat');
    case 'auto_resolved':
      return t('cardAutoResolved');
    case 'reopened':
      return t('cardReopened');
    default:
      return '';
  }
});

const compactSummary = computed(() => {
  const raw = String(props.card?.summary || '').trim();
  if (!raw) return '';
  if (kind.value === 'approval' && raw.length > 140) {
    const clean = raw.replace(/\s+/g, ' ');
    return `${clean.slice(0, 140)}…`;
  }
  return raw;
});

const APPROVAL_HIDDEN_KEYS = new Set([
  'prompt',
  'dod',
  'content',
  'script_content',
  'scriptcontent',
  'conversation_id',
  'conversationid',
  'project_id',
  'projectid',
  'request_id',
  'requestid',
  'autonomy_mode',
  'autonomymode',
  'max_auto_rounds',
  'maxautorounds',
]);

const visibleFields = computed(() => {
  if (!Array.isArray(props.card?.fields)) return [];
  if (kind.value !== 'approval') return props.card.fields;
  return props.card.fields.filter(f => {
    const lbl = String(f?.label || '').trim().toLowerCase();
    const val = String(f?.value || '').trim();
    if (!val) return false;
    if (APPROVAL_HIDDEN_KEYS.has(lbl)) return false;
    // Hide raw 24+ hex node hashes when not human-readable
    if ((lbl === 'connection_id' || lbl === 'connectionid') && /^[0-9a-f]{24,}$/i.test(val)) {
      return false;
    }
    // Hide long inline command/script walls from top-level KV rows; they live in collapsible Technical Details.
    if (['command', 'code', 'script', 'payload', 'body'].includes(lbl) && val.length > 120) {
      return false;
    }
    return true;
  });
});

const hasExplicitProgressField = computed(() =>
  visibleFields.value.some(f => /确认进度|confirmation|progress|scope/i.test(String(f?.label || ''))),
);
</script>

<template>
  <article
    class="action-card"
    :class="[`card-${kind}`, `status-${status}`]"
    :data-card-id="card.id"
  >
    <!-- Header -->
    <header class="card-header">
      <div v-if="showHeaderIcon" class="card-icon-chip" aria-hidden="true">
        <!-- SVG icon map -->
        <svg
          v-if="resolvedIcon === 'calendar'"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <rect x="3" y="4" width="18" height="18" rx="2" ry="2"/>
          <line x1="16" y1="2" x2="16" y2="6"/>
          <line x1="8" y1="2" x2="8" y2="6"/>
          <line x1="3" y1="10" x2="21" y2="10"/>
        </svg>

        <svg
          v-else-if="resolvedIcon === 'weather'"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/>
        </svg>

        <svg
          v-else-if="resolvedIcon === 'browser'"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <rect width="20" height="16" x="2" y="4" rx="2"/>
          <path d="M2 8h20"/>
          <circle cx="5" cy="6" r="0.75" fill="currentColor"/>
          <circle cx="8" cy="6" r="0.75" fill="currentColor"/>
        </svg>

        <svg
          v-else-if="resolvedIcon === 'shield'"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>
        </svg>

        <svg
          v-else-if="resolvedIcon === 'file'"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/>
          <polyline points="14 2 14 8 20 8"/>
        </svg>

        <svg
          v-else-if="resolvedIcon === 'terminal'"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <polyline points="4 17 10 11 4 5"/>
          <line x1="12" y1="19" x2="20" y2="19"/>
        </svg>

        <svg
          v-else-if="resolvedIcon === 'routine'"
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <polyline points="23 4 23 10 17 10"/>
          <polyline points="1 20 1 14 7 14"/>
          <path d="M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15"/>
        </svg>

        <svg
          v-else
          viewBox="0 0 24 24"
          width="18"
          height="18"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          <path d="m12 3-1.912 5.813a2 2 0 0 1-1.275 1.275L3 12l5.813 1.912a2 2 0 0 1 1.275 1.275L12 21l1.912-5.813a2 2 0 0 1 1.275-1.275L21 12l-5.813-1.912a2 2 0 0 1-1.275-1.275L12 3Z"/>
        </svg>
      </div>

      <div class="card-header-main">
        <div class="card-title-row">
          <h3 class="card-title">{{ card.title }}</h3>
          <span
            v-if="riskBadgeLabel"
            class="risk-badge"
            :class="`risk-${card.riskLevel}`"
          >{{ riskBadgeLabel }}</span>
        </div>
        <p v-if="compactSummary" class="card-summary">{{ compactSummary }}</p>
        <p v-if="card.statusMessage" class="card-summary card-error-msg">{{ card.statusMessage }}</p>
      </div>

      <span
        v-if="statusBadgeLabel"
        class="status-badge"
        :class="`status-${status}`"
      >{{ statusBadgeLabel }}</span>
    </header>

    <!-- Key-Value Fields -->
    <div v-if="decoratedFields.length > 0" class="card-fields">
      <div
        v-for="(field, index) in decoratedFields"
        :key="index"
        class="kv-row"
        :class="{ 'kv-row-stacked': field.long }"
      >
        <span class="kv-label">
          <span v-if="field.tone !== 'neutral'" class="lin-dot" :class="`dot-${field.tone}`" aria-hidden="true"></span>
          <span>{{ field.label }}</span>
        </span>
        <span class="kv-value" :class="{ 'kv-value-long': field.long }">{{ field.value }}</span>
      </div>
    </div>

    <!-- Structured Items List (Scheme B Linear Ledger) -->
    <div v-if="normalizedItems.length > 0" class="card-items">
      <div v-if="itemGroups.length > 0" class="lin-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          class="lin-tab"
          :class="{ active: activeItemGroup === 'all' }"
          :aria-selected="activeItemGroup === 'all'"
          @click="activeItemGroup = 'all'"
        >
          {{ t('cardFilterAll') }} ({{ normalizedItems.length }})
        </button>
        <button
          v-for="grp in itemGroups"
          :key="grp.name"
          type="button"
          role="tab"
          class="lin-tab"
          :class="{ active: activeItemGroup === grp.name }"
          :aria-selected="activeItemGroup === grp.name"
          @click="activeItemGroup = grp.name"
        >
          {{ grp.name }} ({{ grp.count }})
        </button>
      </div>
      <div
        v-for="(item, index) in filteredItems"
        :key="index"
        class="card-item-entry"
      >
        <span class="lin-dot" :class="`dot-${item.tone}`" aria-hidden="true"></span>
        <span v-if="hasAnyItemCodeId" class="lin-code-id">{{ item.codeId || '' }}</span>
        <div class="item-content">
          <span class="item-title">{{ item.title }}</span>
          <span v-if="item.detail" class="item-detail">{{ item.detail }}</span>
        </div>
        <span v-if="item.priority || item.metaRest" class="item-meta-col">
          <span v-if="item.priority" class="lin-prio" :class="`prio-${item.priority.toLowerCase()}`">{{ item.priority }}</span>
          <span v-if="item.metaRest" class="item-status">{{ item.metaRest }}</span>
        </span>
      </div>
    </div>

    <!-- Progressive Disclosure: Collapsible Technical Detail -->
    <details v-if="card.technicalDetail" class="card-technical">
      <summary class="technical-summary">{{ t('cardTechnicalDetails') }}</summary>
      <pre class="technical-body"><code>{{ card.technicalDetail }}</code></pre>
    </details>

    <!-- Actions Section -->
    <footer v-if="isPending && (kind === 'approval' || kind === 'takeover' || kind === 'routine_draft')" class="card-actions">
      <span v-if="kind === 'approval' && !hasExplicitProgressField" class="card-approval-hint">{{ t('cardApprovalFinalHint') }}</span>
      <!-- Secondary dismiss/reject button -->
      <button
        type="button"
        class="btn btn-secondary"
        :disabled="busy"
        @click="emit('reject', card.id)"
      >
        {{ t('cardReject') }}
      </button>

      <!-- Primary action button per kind -->
      <button
        v-if="kind === 'approval'"
        type="button"
        class="btn btn-primary"
        :disabled="busy"
        @click="emit('approve', card.id)"
      >
        {{ t('cardAllowOnce') }}
      </button>

      <button
        v-else-if="kind === 'takeover'"
        type="button"
        class="btn btn-primary btn-warning"
        :disabled="busy"
        @click="emit('open-takeover', card.id)"
      >
        {{ t('cardOpenTakeover') }}
      </button>

      <button
        v-else-if="kind === 'routine_draft'"
        type="button"
        class="btn btn-primary"
        :disabled="busy"
        @click="emit('save-routine', card.id)"
      >
        {{ t('cardSaveAsRoutine') }}
      </button>
    </footer>

    <!-- Child Node & Offload Deliverables (BOB-D-018) -->
    <div
      v-if="(kind === 'orchestration_review' || kind === 'offload_result') && orchestrationArtifacts.length > 0"
      class="orch-artifacts"
    >
      <span class="orch-section-label">
        {{ kind === 'offload_result' ? t('cardOffloadArtifactsTitle') : t('cardOrchArtifactsTitle') }}
      </span>
      <div class="orch-artifact-list">
        <template v-for="(art, idx) in orchestrationArtifacts" :key="art.path_or_url || idx">
          <a
            v-if="art.kind === 'link' || /^https?:\/\//i.test(art.path_or_url || '')"
            class="orch-artifact-chip"
            :href="art.path_or_url"
            target="_blank"
            rel="noopener noreferrer"
          >
            <span class="orch-artifact-kind">{{ art.kind }}</span>
            <span class="orch-artifact-label">{{ art.label }}</span>
          </a>
          <div v-else-if="art.kind === 'image'" class="orch-artifact-image-item">
            <img
              v-if="artifactThumbs[art.path_or_url]"
              :src="artifactThumbs[art.path_or_url]"
              :alt="art.label"
              class="orch-artifact-thumb"
            />
            <button
              v-else
              type="button"
              class="orch-artifact-chip"
              :disabled="Boolean(artifactLoading[art.path_or_url])"
              @click="loadArtifactThumbnail(art)"
            >
              <span class="orch-artifact-kind">{{ t('cardOrchLoadPreview') }}</span>
              <span class="orch-artifact-label">{{ art.label }}</span>
            </button>
          </div>
          <div v-else-if="art.kind === 'video'" class="orch-artifact-video-item">
            <video
              v-if="artifactThumbs[art.path_or_url]"
              :src="artifactThumbs[art.path_or_url]"
              class="orch-artifact-video"
              controls
              playsinline
              preload="metadata"
            />
            <button
              v-else
              type="button"
              class="orch-artifact-chip"
              :disabled="Boolean(artifactLoading[art.path_or_url])"
              @click="loadArtifactThumbnail(art)"
            >
              <span class="orch-artifact-kind">
                {{ artifactFailed[art.path_or_url] ? t('cardOrchPreviewUnavailable') : t('cardOrchLoadVideo') }}
              </span>
              <span class="orch-artifact-label">{{ art.label }}</span>
            </button>
          </div>
          <span v-else class="orch-artifact-chip">
            <span class="orch-artifact-kind">{{ art.kind }}</span>
            <span class="orch-artifact-label">{{ art.label }}</span>
          </span>
        </template>
      </div>
    </div>

    <!-- Editable Follow-up Instruction (BOB-D-018) -->
    <div
      v-if="kind === 'orchestration_review' && orchestrationMeta && isPending && orchestrationMeta.can_continue"
      class="orch-followup-box"
    >
      <label class="orch-section-label" :for="`orch-followup-${card.id}`">{{ t('cardOrchFollowupLabel') }}</label>
      <textarea
        :id="`orch-followup-${card.id}`"
        v-model="followupDraft"
        class="orch-followup-input"
        rows="2"
        :disabled="busy"
        :placeholder="t('cardOrchFollowupPlaceholder')"
      ></textarea>
    </div>

    <footer v-if="kind === 'orchestration_review' && orchestrationMeta" class="card-actions">
      <button
        v-if="orchestrationMeta.session_id"
        type="button"
        class="btn btn-secondary"
        :disabled="busy"
        @click="emit('orch-inspect', orchestrationMeta)"
      >
        {{ t('cardOrchInspect') }}
      </button>
      <button
        v-if="isPending && orchestrationMeta.can_continue"
        type="button"
        class="btn btn-secondary"
        :disabled="busy || !followupDraft.trim()"
        @click="submitOrchContinue"
      >
        {{ t('cardOrchContinue') }}
      </button>
      <button
        v-if="isPending && orchestrationMeta.can_accept !== false"
        type="button"
        class="btn btn-primary"
        :disabled="busy"
        @click="emit('orch-accept', orchestrationMeta.run_id)"
      >
        {{ t('cardOrchAccept') }}
      </button>
    </footer>

    <footer
      v-else-if="kind === 'todo_auto_resolved' && status === 'auto_resolved'"
      class="card-actions"
    >
      <button
        type="button"
        class="btn btn-secondary"
        :disabled="busy"
        @click="emit('undo-todo', card)"
      >
        {{ t('cardUndoAutoResolve') }}
      </button>
    </footer>
  </article>
</template>

<style scoped>
.action-card {
  display: flex;
  flex-direction: column;
  gap: 0;
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  border-radius: var(--radius-lg);
  padding: 0;
  box-shadow: none;
  color: var(--text-primary);
  overflow: hidden;
  transition: border-color 0.16s ease;
}

.action-card.card-approval,
.action-card.card-takeover {
  border-color: color-mix(in srgb, var(--color-warning) 36%, var(--line));
}

.action-card.status-approved {
  border-color: color-mix(in srgb, var(--color-success) 34%, var(--line));
}

.action-card.status-rejected,
.action-card.status-auto_dismissed {
  border-color: var(--line);
  opacity: 0.78;
}

.card-header {
  display: flex;
  align-items: flex-start;
  gap: var(--gap-sm);
  padding: 0.65rem 0.9rem;
  background: var(--bg-subtle);
  border-bottom: 1px solid color-mix(in srgb, var(--line) 75%, transparent);
}

.card-icon-chip {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 1.75rem;
  height: 1.75rem;
  border-radius: var(--radius-sm);
  background: var(--bg-tertiary);
  color: var(--text-secondary);
  flex-shrink: 0;
}

.card-approval .card-icon-chip,
.card-takeover .card-icon-chip {
  background: var(--warning-soft);
  color: var(--warning-text);
}

.card-header-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 0.18rem;
}

.card-title-row {
  display: flex;
  align-items: center;
  gap: var(--gap-xs);
  flex-wrap: wrap;
}

.card-title {
  margin: 0;
  font-size: 0.84375rem;
  font-weight: 600;
  line-height: 1.4;
  color: var(--text-primary);
  word-break: break-word;
}

.risk-badge {
  display: inline-flex;
  align-items: center;
  padding: 0.08rem 0.42rem;
  border-radius: var(--radius-sm);
  font-size: var(--text-2xs);
  font-weight: 500;
  line-height: 1.25;
}

.risk-badge.risk-side_effect,
.risk-badge.risk-side-effect {
  background: var(--warning-soft);
  color: var(--warning-text);
  border: 1px solid color-mix(in srgb, var(--color-warning) 28%, transparent);
}

.risk-badge.risk-irreversible {
  background: var(--error-soft);
  color: var(--error-text);
  border: 1px solid color-mix(in srgb, var(--color-error) 28%, transparent);
}

.risk-badge.risk-settings {
  background: var(--accent-soft);
  color: var(--accent-primary);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 28%, transparent);
}

.status-badge {
  display: inline-flex;
  align-items: center;
  padding: 0.12rem 0.45rem;
  border-radius: var(--radius-sm);
  font-size: var(--text-2xs);
  font-weight: 500;
  align-self: flex-start;
  margin-left: auto;
  flex-shrink: 0;
}

.status-badge.status-running {
  background: var(--accent-soft);
  color: var(--accent-primary);
}

.status-badge.status-failed {
  background: var(--error-soft);
  color: var(--error-text);
}

.status-badge.status-approved {
  background: var(--success-soft);
  color: var(--success-text);
}

.status-badge.status-rejected {
  background: color-mix(in srgb, var(--text-secondary) 14%, var(--bg-primary));
  color: var(--text-secondary);
}

.status-badge.status-expired {
  background: color-mix(in srgb, var(--text-tertiary) 14%, var(--bg-primary));
  color: var(--text-tertiary);
}

.card-summary {
  margin: 0;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  line-height: 1.5;
}

.card-error-msg {
  color: var(--error-text, var(--color-error));
  margin-top: 0.25rem;
  font-weight: 500;
}

.lin-dot {
  display: inline-block;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-tertiary);
}

.lin-dot.dot-ok {
  background: var(--color-success);
}

.lin-dot.dot-warn {
  background: var(--color-warning);
}

.lin-dot.dot-p1 {
  background: var(--color-error);
}

.lin-dot.dot-neutral {
  background: var(--text-tertiary);
}

.card-fields {
  display: flex;
  flex-direction: column;
  gap: 0;
  padding: 0;
  border-top: 0;
}

.kv-row {
  display: flex;
  justify-content: space-between;
  align-items: baseline;
  gap: var(--gap-md);
  padding: 0.52rem 0.9rem;
  font-size: var(--text-sm);
  line-height: 1.5;
  border-bottom: 1px solid color-mix(in srgb, var(--line) 55%, transparent);
  transition: background 0.12s ease;
}

.kv-row:hover {
  background: var(--bg-tertiary);
}

.kv-row:last-child {
  border-bottom: 0;
}

.kv-label {
  display: inline-flex;
  align-items: center;
  gap: 0.5rem;
  color: var(--text-secondary);
  flex-shrink: 0;
}

.kv-row-stacked {
  flex-direction: column;
  align-items: flex-start;
  gap: 0.2rem;
}

.kv-value {
  color: var(--text-primary);
  font-weight: 450;
  text-align: right;
  word-break: break-word;
  font-variant-numeric: tabular-nums;
}

.kv-value-long {
  text-align: left;
  width: 100%;
  font-size: var(--text-xs);
  line-height: 1.55;
}

.card-approval-hint {
  margin-right: auto;
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
  line-height: 1.4;
}

.card-items {
  display: flex;
  flex-direction: column;
  gap: 0;
  padding: 0;
  border-top: 1px solid color-mix(in srgb, var(--line) 75%, transparent);
}

.lin-tabs {
  display: flex;
  align-items: center;
  gap: 1rem;
  padding: 0 0.9rem;
  background: var(--bg-subtle);
  border-bottom: 1px solid color-mix(in srgb, var(--line) 65%, transparent);
  overflow-x: auto;
}

.lin-tab {
  border: 0;
  border-bottom: 1.5px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: var(--text-xs);
  font-weight: 450;
  padding: 0.5rem 0;
  margin-bottom: -1px;
  cursor: pointer;
  white-space: nowrap;
  transition: color 0.14s ease, border-color 0.14s ease;
}

.lin-tab:hover {
  color: var(--text-primary);
}

.lin-tab.active {
  color: var(--text-primary);
  border-bottom-color: var(--text-primary);
  font-weight: 500;
}

.card-item-entry {
  display: flex;
  align-items: baseline;
  gap: 0.65rem;
  padding: 0.52rem 0.9rem;
  font-size: var(--text-sm);
  line-height: 1.48;
  border-bottom: 1px solid color-mix(in srgb, var(--line) 55%, transparent);
  transition: background 0.12s ease;
}

.card-item-entry:hover {
  background: var(--bg-tertiary);
}

.card-item-entry:last-child {
  border-bottom: 0;
}

.card-item-entry > .lin-dot {
  align-self: center;
}

.lin-code-id {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
  width: 7.5rem;
  flex-shrink: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.item-content {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 0.12rem;
}

.item-title {
  color: var(--text-primary);
  font-weight: 450;
  word-break: break-word;
}

.item-detail {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  word-break: break-word;
}

.item-meta-col {
  display: inline-flex;
  align-items: center;
  gap: 0.45rem;
  flex-shrink: 0;
  margin-left: auto;
  font-variant-numeric: tabular-nums;
}

.lin-prio {
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: var(--text-2xs);
  font-weight: 600;
  color: var(--text-secondary);
}

.lin-prio.prio-p1,
.lin-prio.prio-p0 {
  color: var(--error-text);
}

.item-status {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  background: transparent;
  padding: 0;
  border-radius: 0;
  flex-shrink: 0;
  white-space: nowrap;
}

@media (max-width: 560px) {
  .lin-code-id {
    display: none;
  }
  .kv-row {
    flex-direction: column;
    gap: 0.15rem;
  }
  .kv-value {
    text-align: left;
  }
  .card-item-entry {
    flex-wrap: wrap;
    row-gap: 0.2rem;
  }
  .item-meta-col {
    margin-left: 1rem;
  }
}

.card-technical {
  border-radius: 0;
  background: var(--bg-subtle);
  border: 0;
  border-top: 1px solid color-mix(in srgb, var(--line) 75%, transparent);
  font-size: var(--text-xs);
  overflow: hidden;
}

.technical-summary {
  padding: 0.5rem 0.9rem;
  cursor: pointer;
  color: var(--text-secondary);
  font-weight: 500;
  user-select: none;
}

.technical-summary:hover {
  color: var(--text-primary);
}

.technical-body {
  margin: 0;
  padding: 0.55rem 0.9rem;
  border-top: 1px solid var(--line);
  background: var(--bg-tertiary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  font-size: var(--text-2xs);
  line-height: 1.45;
  color: var(--text-primary);
  overflow-x: auto;
  white-space: pre-wrap;
  word-break: break-word;
}

.card-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--gap-sm);
  margin-top: 0;
  padding: 0.6rem 0.9rem;
  border-top: 1px solid color-mix(in srgb, var(--line) 75%, transparent);
  background: var(--bg-subtle);
}

.card-actions .btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0.35rem 0.85rem;
  border-radius: var(--radius-btn);
  font-size: var(--text-sm);
  font-weight: 500;
  cursor: pointer;
  transition: opacity 0.15s ease, background 0.15s ease;
  min-height: 2rem;
}

.card-actions .btn:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.card-actions .btn-secondary {
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  color: var(--text-primary);
}

.card-actions .btn-secondary:not(:disabled):hover {
  background: var(--bg-tertiary);
}

.card-actions .btn-primary {
  background: var(--accent-primary);
  border: 1px solid var(--accent-primary);
  color: var(--text-on-accent);
}

.card-actions .btn-primary:not(:disabled):hover {
  opacity: 0.92;
}

.card-actions .btn-warning {
  background: var(--color-warning);
  border-color: var(--color-warning);
  color: var(--text-on-accent);
}

.card-actions .btn-warning:not(:disabled):hover {
  opacity: 0.92;
}

.orch-artifacts,
.orch-followup-box {
  display: flex;
  flex-direction: column;
  gap: 0.4rem;
  margin-top: 0;
  padding: 0.6rem 0.9rem;
  border-top: 1px solid color-mix(in srgb, var(--line) 65%, transparent);
}

.orch-section-label {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  font-weight: 500;
}

.orch-artifact-list {
  display: flex;
  flex-wrap: wrap;
  gap: 0.4rem;
}

.orch-artifact-chip {
  display: inline-flex;
  align-items: center;
  gap: 0.35rem;
  padding: 0.25rem 0.6rem;
  border-radius: var(--radius-btn);
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  color: var(--text-primary);
  font-size: var(--text-xs);
  text-decoration: none;
  cursor: pointer;
}

.orch-artifact-kind {
  color: var(--accent-primary);
  font-weight: 600;
  text-transform: uppercase;
}

.orch-artifact-label {
  max-width: 14rem;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.orch-artifact-thumb {
  display: block;
  max-width: 100%;
  max-height: 14rem;
  border-radius: var(--radius-btn);
  object-fit: contain;
}

.orch-artifact-video-item {
  width: 100%;
}

.orch-artifact-video {
  display: block;
  width: 100%;
  max-height: 18rem;
  border-radius: var(--radius-btn);
  border: 1px solid var(--line);
  background: var(--bg-tertiary);
}

.orch-followup-input {
  width: 100%;
  box-sizing: border-box;
  resize: vertical;
  min-height: 3.2rem;
  padding: 0.45rem 0.65rem;
  border-radius: var(--radius-btn);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  color: var(--text-primary);
  font: inherit;
  font-size: var(--text-sm);
  line-height: 1.45;
}

.orch-followup-input:focus {
  outline: none;
  border-color: var(--accent-primary);
}
</style>
