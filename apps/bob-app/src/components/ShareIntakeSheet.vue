<script setup>
import { computed, inject, onMounted, onUnmounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { createShareIntakeController, subscribeShareIntakeEvent } from '../share-intake-controller.mjs';

const shell = inject('bobAppShell', null);
const { t } = useI18n();

const state = ref({
  pending: null,
  summary: null,
  selectedProjectId: '',
  busy: false,
  error: null,
  statusNotice: null,
});

let noticeTimer = null;
let unlistenShareEvent = null;

const controller = createShareIntakeController({
  bridge: shell?.kernelBridge,
  onChange: next => {
    state.value = next;
    if (noticeTimer) {
      clearTimeout(noticeTimer);
      noticeTimer = null;
    }
    if (next?.statusNotice?.kind === 'saved') {
      noticeTimer = setTimeout(() => {
        controller.clearStatusNotice();
      }, 4500);
    }
  },
  onSaved: async () => {
    if (typeof shell?.loadPersonalOps === 'function') {
      void shell.loadPersonalOps();
    }
    if (typeof shell?.inbox?.loadInbox === 'function') {
      void shell.inbox.loadInbox();
    }
  },
  onUseOnce: async ({ text, batch, summaryLabel, itemCount, ephemeralPaths }) => {
    const clean = String(text || '').trim();
    if (!clean) return;
    if (typeof shell?.navigateToChat === 'function') shell.navigateToChat();
    else shell?.switchPrimaryDrawer?.('chat');
    // P0-5: NEVER write `once` shared content into persistent SQLite composer drafts.
    shell?.setEphemeralShareContext?.({
      batchId: batch?.batch_id,
      text: clean,
      summaryLabel,
      itemCount,
      ephemeralPaths,
    });
    shell?.focusComposer?.();
  },
});

const activeProjects = computed(() => {
  const list = shell?.projectList?.value ?? shell?.projectList ?? [];
  return (Array.isArray(list) ? list : []).filter(
    p => p && p.id && p.status !== 'archived',
  );
});

function kindLabel(kind) {
  switch (kind) {
    case 'url':
      return t('shareIntakeKindUrl');
    case 'image':
      return t('shareIntakeKindImage');
    case 'file':
      return t('shareIntakeKindFile');
    default:
      return t('shareIntakeKindText');
  }
}

function triggerCheck() {
  if (shell?.securityLock?.isBlocked?.value) return;
  void controller.checkPending();
}

function handleVisibility() {
  if (typeof document !== 'undefined' && !document.hidden) {
    triggerCheck();
  }
}

function handleKeydown(event) {
  if (event.key === 'Escape' && state.value?.pending && !state.value?.busy) {
    event.preventDefault();
    void controller.chooseDiscard();
  }
}

onMounted(() => {
  triggerCheck();
  if (typeof window !== 'undefined') {
    window.addEventListener('focus', triggerCheck, { passive: true });
  }
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', handleVisibility);
    document.addEventListener('keydown', handleKeydown);
  }
  const hasTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
  unlistenShareEvent = subscribeShareIntakeEvent({
    win: typeof window !== 'undefined' ? window : null,
    listenFn: hasTauri
      ? (eventName, cb) =>
          import('@tauri-apps/api/event').then(({ listen }) => listen(eventName, cb))
      : null,
    onReceive: triggerCheck,
  });
});

onUnmounted(() => {
  if (noticeTimer) {
    clearTimeout(noticeTimer);
    noticeTimer = null;
  }
  if (typeof unlistenShareEvent === 'function') {
    unlistenShareEvent();
    unlistenShareEvent = null;
  }
  if (typeof window !== 'undefined') {
    window.removeEventListener('focus', triggerCheck);
  }
  if (typeof document !== 'undefined') {
    document.removeEventListener('visibilitychange', handleVisibility);
    document.removeEventListener('keydown', handleKeydown);
  }
});
</script>

<template>
  <div
    v-if="state?.pending && state?.summary"
    class="share-sheet-backdrop"
    role="dialog"
    aria-modal="true"
    :aria-label="t('shareIntakeTitle')"
  >
    <section class="share-sheet-card">
      <header class="share-sheet-header">
        <div class="share-sheet-title-group">
          <h2 class="share-sheet-title">{{ t('shareIntakeTitle') }}</h2>
          <span class="share-sheet-count">
            {{ t('shareIntakeItemCount', { count: state.summary.count }) }}
          </span>
        </div>
        <button
          type="button"
          class="share-sheet-close"
          :disabled="state.busy"
          :aria-label="t('shareIntakeActionDiscard')"
          @click="controller.chooseDiscard()"
        >
          ×
        </button>
      </header>

      <div class="share-sheet-privacy-pill" role="note">
        <svg class="share-sheet-icon-xs" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 3 5 6v6c0 4.5 3 7.8 7 9 4-1.2 7-4.5 7-9V6l-7-3z" />
        </svg>
        <span>{{ t('shareIntakeLocalPrivacyBadge') }}</span>
      </div>

      <ul class="share-sheet-items" :aria-label="t('shareIntakePreviewListAria')">
        <li
          v-for="item in state.summary.items"
          :key="item.item_id"
          class="share-sheet-item"
        >
          <span class="share-sheet-kind-icon" aria-hidden="true">
            <svg v-if="item.kind === 'url'" class="share-sheet-icon-sm" viewBox="0 0 24 24">
              <path d="M10 13a5 5 0 0 0 7.07 0l2.83-2.83a5 5 0 0 0-7.07-7.07L11 4.93" />
              <path d="M14 11a5 5 0 0 0-7.07 0L4.1 13.83a5 5 0 0 0 7.07 7.07L13 19.07" />
            </svg>
            <svg v-else-if="item.kind === 'image'" class="share-sheet-icon-sm" viewBox="0 0 24 24">
              <rect x="3" y="4" width="18" height="16" rx="2" />
              <circle cx="8.5" cy="9.5" r="1.5" />
              <path d="m21 16-5-5-4 4-2-2-5 5" />
            </svg>
            <svg v-else-if="item.kind === 'file'" class="share-sheet-icon-sm" viewBox="0 0 24 24">
              <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
              <path d="M14 2v6h6" />
            </svg>
            <svg v-else class="share-sheet-icon-sm" viewBox="0 0 24 24">
              <path d="M4 6h16M4 12h16M4 18h10" />
            </svg>
          </span>
          <div class="share-sheet-item-body">
            <div class="share-sheet-item-top">
              <span class="share-sheet-item-name">{{ item.display_name }}</span>
              <span class="share-sheet-item-meta">
                {{ kindLabel(item.kind) }} · {{ item.size_label }}
              </span>
            </div>
            <p v-if="item.preview_text" class="share-sheet-item-preview">
              {{ item.preview_text }}
            </p>
          </div>
        </li>
      </ul>

      <div class="share-sheet-project-row">
        <label class="share-sheet-project-label" for="share-intake-project-select">
          {{ t('shareIntakeProjectLabel') }}
        </label>
        <select
          id="share-intake-project-select"
          class="share-sheet-project-select"
          :disabled="state.busy"
          :value="state.selectedProjectId"
          @change="controller.setSelectedProjectId($event.target.value)"
        >
          <option value="">{{ t('shareIntakeProjectUnassigned') }}</option>
          <option
            v-for="proj in activeProjects"
            :key="proj.id"
            :value="proj.id"
          >
            {{ proj.title }}
          </option>
        </select>
      </div>

      <p v-if="state.error" class="share-sheet-error" role="alert">
        {{ t('shareIntakeErrorNotice') }}
      </p>

      <div class="share-sheet-actions">
        <button
          type="button"
          class="share-sheet-btn share-sheet-btn-primary"
          :disabled="state.busy"
          @click="controller.chooseSave()"
        >
          <span class="share-sheet-btn-label">{{ t('shareIntakeActionSave') }}</span>
          <span class="share-sheet-btn-sub">{{ t('shareIntakeLocalOnlyHint') }}</span>
        </button>
        <div class="share-sheet-secondary-row">
          <button
            type="button"
            class="share-sheet-btn share-sheet-btn-tonal"
            :disabled="state.busy"
            @click="controller.chooseOnce()"
          >
            {{ t('shareIntakeActionOnce') }}
          </button>
          <button
            type="button"
            class="share-sheet-btn share-sheet-btn-ghost"
            :disabled="state.busy"
            @click="controller.chooseDiscard()"
          >
            {{ t('shareIntakeActionDiscard') }}
          </button>
        </div>
      </div>
    </section>
  </div>

  <div
    v-else-if="state?.statusNotice?.kind === 'saved'"
    class="share-sheet-toast"
    role="status"
  >
    <span>{{ t('shareIntakeSavedToast', { count: state.statusNotice.savedCount }) }}</span>
    <button
      type="button"
      class="share-sheet-toast-close"
      :aria-label="t('shareIntakeDismissToast')"
      @click="controller.clearStatusNotice()"
    >
      ×
    </button>
  </div>
</template>

<style scoped>
.share-sheet-backdrop {
  position: fixed;
  inset: 0;
  z-index: 960;
  display: flex;
  align-items: flex-end;
  justify-content: center;
  padding: var(--gap-md);
  background: color-mix(in srgb, var(--text-primary) 36%, transparent);
}

.share-sheet-card {
  width: min(100%, 28rem);
  display: flex;
  flex-direction: column;
  gap: var(--gap-md);
  padding: var(--gap-lg);
  border-radius: var(--radius-modal);
  border: 1px solid var(--line);
  background: var(--bg-primary);
  color: var(--text-primary);
  box-shadow: var(--shadow-lg);
}

.share-sheet-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--gap-sm);
}

.share-sheet-title-group {
  display: flex;
  align-items: center;
  gap: var(--gap-sm);
  min-width: 0;
}

.share-sheet-title {
  margin: 0;
  font-size: var(--text-md);
  font-weight: 600;
  color: var(--text-primary);
}

.share-sheet-count {
  padding: 0.1rem 0.45rem;
  border-radius: var(--radius-pill);
  background: var(--bg-tertiary);
  color: var(--text-secondary);
  font-size: var(--text-xs);
  white-space: nowrap;
}

.share-sheet-close {
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--text-lg);
  line-height: 1;
  padding: 0.2rem 0.4rem;
  border-radius: var(--radius-sm);
  cursor: pointer;
}

.share-sheet-close:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.share-sheet-privacy-pill {
  display: flex;
  align-items: center;
  gap: var(--gap-xs);
  padding: 0.45rem 0.65rem;
  border-radius: var(--radius-card);
  background: var(--bg-secondary);
  border: 1px solid var(--line);
  color: var(--text-secondary);
  font-size: var(--text-xs);
}

.share-sheet-icon-xs {
  width: 0.9rem;
  height: 0.9rem;
  flex: none;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.share-sheet-icon-sm {
  width: 1rem;
  height: 1rem;
  flex: none;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.75;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.share-sheet-items {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: var(--gap-xs);
  max-height: 12.5rem;
  overflow-y: auto;
}

.share-sheet-item {
  display: flex;
  align-items: flex-start;
  gap: var(--gap-sm);
  padding: 0.55rem 0.65rem;
  border-radius: var(--radius-card);
  background: var(--bg-secondary);
  border: 1px solid var(--line);
}

.share-sheet-kind-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 1.75rem;
  height: 1.75rem;
  border-radius: var(--radius-md);
  background: var(--bg-tertiary);
  color: var(--text-secondary);
  flex: none;
}

.share-sheet-item-body {
  min-width: 0;
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
}

.share-sheet-item-top {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--gap-sm);
}

.share-sheet-item-name {
  font-size: var(--text-sm);
  font-weight: 500;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.share-sheet-item-meta {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  white-space: nowrap;
}

.share-sheet-item-preview {
  margin: 0;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  word-break: break-word;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.share-sheet-project-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--gap-sm);
}

.share-sheet-project-label {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  white-space: nowrap;
}

.share-sheet-project-select {
  flex: 1;
  min-width: 0;
  padding: 0.4rem 0.6rem;
  border-radius: var(--radius-btn);
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  color: var(--text-primary);
  font-size: var(--text-sm);
}

.share-sheet-error {
  margin: 0;
  padding: 0.45rem 0.65rem;
  border-radius: var(--radius-card);
  background: var(--error-soft);
  color: var(--error-text);
  font-size: var(--text-xs);
}

.share-sheet-actions {
  display: flex;
  flex-direction: column;
  gap: var(--gap-sm);
}

.share-sheet-secondary-row {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: var(--gap-sm);
}

.share-sheet-btn {
  border-radius: var(--radius-btn);
  padding: 0.6rem 0.85rem;
  font-size: var(--text-sm);
  font-weight: 500;
  cursor: pointer;
  border: 1px solid transparent;
  transition: opacity 0.15s ease;
}

.share-sheet-btn:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}

.share-sheet-btn-primary {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.15rem;
  background: var(--accent-primary);
  color: var(--text-on-accent);
}

.share-sheet-btn-label {
  font-size: var(--text-base);
  font-weight: 600;
}

.share-sheet-btn-sub {
  font-size: var(--text-2xs);
  opacity: 0.9;
}

.share-sheet-btn-tonal {
  background: var(--accent-soft);
  color: var(--accent-primary);
  border-color: var(--line);
}

.share-sheet-btn-ghost {
  background: var(--bg-secondary);
  color: var(--text-secondary);
  border-color: var(--line);
}

.share-sheet-toast {
  position: fixed;
  left: 50%;
  bottom: 4.5rem;
  transform: translateX(-50%);
  z-index: 950;
  display: inline-flex;
  align-items: center;
  gap: var(--gap-sm);
  padding: 0.5rem 0.85rem;
  border-radius: var(--radius-pill);
  border: 1px solid var(--line);
  background: var(--success-soft);
  color: var(--success-text);
  font-size: var(--text-xs);
  box-shadow: var(--shadow-lg);
}

.share-sheet-toast-close {
  border: 0;
  background: transparent;
  color: currentColor;
  font-size: var(--text-base);
  cursor: pointer;
  padding: 0 0.2rem;
}

@media (min-width: 768px) {
  .share-sheet-backdrop {
    align-items: center;
  }
}
</style>
