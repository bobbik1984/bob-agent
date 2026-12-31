<script setup>
import { inject, onUnmounted, ref, watch } from 'vue';

const {
  t,
  catalog,
  layoutState,
  activeDrawer,
  settingsOpen,
  navigationOpen,
  projectDetailOpen,
  isDraggingFab,
  fabPos,
  onFabPointerDown,
  onFabPointerMove,
  onFabPointerUp,
  onFabPointerCancel,
  onFabClick,
  resetFabDragState,
  quickNoteOpen,
  submitQuickNote,
  quickNoteInputRef,
  quickNoteText,
  quickNoteBusy,
  quickNoteSaved,
  quickNoteError,
  quickNoteMediaId,
  quickNoteProject,
  quickNoteProjectTitle,
  quickNoteFileRef,
  quickNoteCameraRef,
  selectCaptureImage,
  quickNoteImageBusy,
  quickNoteRecognizing,
  quickNoteImage,
  removeCaptureImage,
  quickNoteVisionTarget,
  recognizeCaptureImage,
  recognizeCaptureAsTicket,
  quickNoteSuggestion,
  applyCaptureSuggestion,
  quickNoteImageError,
  brandLogo,
  organizeSessionsViaAgent,
} = inject('bobAppShell');

const pilotPreviewOpen = ref(false);
const quickNoteCardRef = ref(null);

watch(quickNoteOpen, open => {
  if (!open) pilotPreviewOpen.value = false;
});

watch(
  () => Boolean(
    layoutState?.value?.isCompact &&
    activeDrawer?.value === 'chat' &&
    !settingsOpen?.value &&
    !navigationOpen?.value &&
    !projectDetailOpen?.value
  ),
  visible => {
    if (!visible) resetFabDragState?.();
  },
);

onUnmounted(() => {
  resetFabDragState?.();
});

function trapQuickNoteFocus(event) {
  const root = quickNoteCardRef.value;
  if (!root) return;
  const focusable = Array.from(
    root.querySelectorAll('button:not([disabled]), textarea:not([disabled]), input:not([disabled]):not([type="file"]), select:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])'),
  ).filter(el => el.offsetParent !== null || el === document.activeElement);
  if (!focusable.length) {
    event.preventDefault();
    return;
  }
  const first = focusable[0];
  const last = focusable[focusable.length - 1];
  const active = document.activeElement;
  if (event.shiftKey) {
    if (active === first || !root.contains(active)) {
      event.preventDefault();
      last.focus();
    }
  } else if (active === last || !root.contains(active)) {
    event.preventDefault();
    first.focus();
  }
}

async function handleOrganizeCurrentInfo() {
  quickNoteOpen.value = false;
  if (organizeSessionsViaAgent) {
    await organizeSessionsViaAgent();
  }
}
</script>

<template>
    <!-- Draggable Safe-Margin Bob Pocket Orb (compact unobstructed Chat only) -->
    <button
      v-if="layoutState?.isCompact && activeDrawer === 'chat' && !settingsOpen && !navigationOpen && !projectDetailOpen"
      type="button"
      class="mobile-fab pocket-orb-fab"
      :class="{
        dragging: isDraggingFab,
        'snap-right': fabPos.isRight && fabPos.x === -1,
        'snap-left': !fabPos.isRight && fabPos.x === -1,
      }"
      :style="
        fabPos.x !== -1
          ? { left: `${fabPos.x}px`, top: `${fabPos.y}px` }
          : { top: `${fabPos.y}px` }
      "
      :aria-label="t('quickNoteOpenAria')"
      :title="t('quickNoteOpenAria')"
      @pointerdown="onFabPointerDown"
      @pointermove="onFabPointerMove"
      @pointerup="onFabPointerUp"
      @pointercancel="onFabPointerCancel"
      @lostpointercapture="onFabPointerCancel"
      @click="onFabClick"
    >
      <span class="pocket-orb-ring" aria-hidden="true"></span>
      <svg class="fab-svg pocket-orb-svg" viewBox="0 0 32 32" fill="none" aria-hidden="true">
        <circle cx="16" cy="16" r="2.7" fill="currentColor" />
        <circle cx="16" cy="8.5" r="1.65" fill="currentColor" opacity="0.92" />
        <circle cx="22.5" cy="12.2" r="1.5" fill="currentColor" opacity="0.78" />
        <circle cx="22.5" cy="19.8" r="1.65" fill="currentColor" opacity="0.88" />
        <circle cx="16" cy="23.5" r="1.5" fill="currentColor" opacity="0.74" />
        <circle cx="9.5" cy="19.8" r="1.65" fill="currentColor" opacity="0.88" />
        <circle cx="9.5" cy="12.2" r="1.5" fill="currentColor" opacity="0.78" />
        <circle cx="16" cy="16" r="11.5" stroke="currentColor" stroke-opacity="0.24" stroke-width="1" />
      </svg>
    </button>

    <!-- Unified Bob Pocket Bottom Sheet (compact) / Modal (desktop) -->
    <div
      v-if="quickNoteOpen"
      class="quicknote-overlay"
      :class="{ 'is-compact-sheet': layoutState?.isCompact }"
      role="dialog"
      aria-modal="true"
      :aria-label="t('pocketSheetTitle')"
      @click.self="quickNoteOpen = false"
      @keydown.tab="trapQuickNoteFocus"
    >
      <div ref="quickNoteCardRef" class="quicknote-card pocket-sheet-card" tabindex="-1">
        <div class="mobile-sheet-handle" aria-hidden="true"></div>
        <header class="pocket-sheet-header">
          <div class="pocket-sheet-brand">
            <span class="pocket-sheet-orb-badge" aria-hidden="true">
              <svg viewBox="0 0 32 32" width="18" height="18" fill="none">
                <circle cx="16" cy="16" r="2.8" fill="currentColor" />
                <circle cx="16" cy="8.5" r="1.65" fill="currentColor" opacity="0.92" />
                <circle cx="22.5" cy="12.2" r="1.5" fill="currentColor" opacity="0.78" />
                <circle cx="22.5" cy="19.8" r="1.65" fill="currentColor" opacity="0.88" />
                <circle cx="16" cy="23.5" r="1.5" fill="currentColor" opacity="0.74" />
                <circle cx="9.5" cy="19.8" r="1.65" fill="currentColor" opacity="0.88" />
                <circle cx="9.5" cy="12.2" r="1.5" fill="currentColor" opacity="0.78" />
              </svg>
            </span>
            <div class="pocket-sheet-titles">
              <strong class="pocket-sheet-title">{{ t('pocketSheetTitle') }}</strong>
              <span class="pocket-sheet-sub">{{ t('pocketSheetSubtitle') }}</span>
            </div>
          </div>
          <button
            type="button"
            class="pocket-sheet-close"
            :aria-label="t('close')"
            @click="quickNoteOpen = false"
          >
            {{ t('close') }}
          </button>
        </header>

        <div class="pocket-composer-bay">
          <form class="quicknote-input-row" @submit.prevent="submitQuickNote">
            <textarea ref="quickNoteInputRef" v-model="quickNoteText" class="quicknote-input" rows="2"
              :disabled="quickNoteBusy" :aria-label="t('quickNotePlaceholder')" :placeholder="t('quickNotePlaceholder')"
              @keydown.enter.exact.prevent="!$event.isComposing && submitQuickNote()"></textarea>
            <span v-if="quickNoteSaved" class="quicknote-saved-badge">
              {{ t('quickNoteSavedHint') }}
            </span>
          </form>
          <p v-if="quickNoteError" class="pocket-inline-error" role="alert">{{ t('quickNoteSaveError') }}</p>

          <div class="quicknote-actions-row">
            <input ref="quickNoteFileRef" class="capture-file-input" type="file" accept="image/png,image/jpeg,image/webp" @change="selectCaptureImage" />
            <input ref="quickNoteCameraRef" class="capture-file-input" type="file" accept="image/png,image/jpeg,image/webp" capture="environment" @change="selectCaptureImage" />
            <button class="quicknote-action-pill" type="button" :disabled="quickNoteBusy || quickNoteImageBusy || quickNoteRecognizing" @click="quickNoteCameraRef?.click()">
              <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 6h4l2-3h4l2 3h4v15H4z"/><circle cx="12" cy="13" r="4"/></svg>{{ t('captureCamera') }}
            </button>
            <button class="quicknote-action-pill" type="button" :disabled="quickNoteBusy || quickNoteImageBusy || quickNoteRecognizing" @click="quickNoteFileRef?.click()">
              <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><path d="m3 17 6-6 4 4 3-3 5 5"/><circle cx="16" cy="7" r="1"/></svg>{{ t('captureChooseImage') }}
            </button>
            <span v-if="quickNoteImageBusy" class="pocket-inline-status" role="status">{{ t('saving') }}</span>
            <span class="pocket-actions-spacer"></span>
            <button class="btn primary tiny" type="button" :disabled="quickNoteBusy || (!quickNoteText.trim() && !quickNoteMediaId)" @click="submitQuickNote">
              {{ t(quickNoteBusy ? 'saving' : 'quickNoteSave') }}
            </button>
          </div>
        </div>

        <div v-if="quickNoteMediaId" class="capture-photo-panel">
          <img v-if="quickNoteImage" :src="quickNoteImage" :alt="t('captureOriginal')" />
          <p>{{ t('captureImageStored') }}</p>
          <button type="button" :disabled="quickNoteBusy || quickNoteRecognizing" @click="removeCaptureImage">{{ t('captureRemove') }}</button>
          <template v-if="quickNoteVisionTarget">
            <p>{{ t('captureRecognitionDestination', { model: quickNoteVisionTarget.model_ref, endpoint: quickNoteVisionTarget.base_url }) }}</p>
            <div class="pocket-vision-actions">
              <button type="button" :disabled="quickNoteBusy || quickNoteRecognizing" @click="recognizeCaptureImage">{{ t(quickNoteRecognizing ? 'captureRecognizing' : 'captureRecognize') }}</button>
              <button type="button" :disabled="quickNoteBusy || quickNoteRecognizing" @click="recognizeCaptureAsTicket">{{ t(quickNoteRecognizing ? 'ticketRecognizingBtn' : 'ticketRecognizeBtn') }}</button>
            </div>
          </template>
          <p v-else>{{ t('captureVisionUnconfigured') }}</p>
        </div>
        <div v-if="quickNoteSuggestion" class="capture-suggestion">
          <label for="capture-suggestion">{{ t('captureSuggestion') }}</label>
          <textarea id="capture-suggestion" v-model="quickNoteSuggestion" rows="4" />
          <button type="button" :disabled="quickNoteBusy" @click="applyCaptureSuggestion">{{ t('captureUseSuggestion') }}</button>
        </div>
        <p v-if="quickNoteImageError" class="pocket-inline-error" role="alert">{{ t(quickNoteImageError) }}</p>

        <div class="pocket-action-group">
          <button
            type="button"
            class="pocket-action-row bob-organize-header-btn"
            :title="t('organizeCurrentInfoTooltip')"
            @click="handleOrganizeCurrentInfo"
          >
            <div class="pocket-action-copy">
              <span class="pocket-action-label">{{ t('organizeCurrentInfoBtn') }}</span>
              <span class="pocket-action-desc">{{ t('pocketOrganizeDesc') }}</span>
            </div>
            <svg class="pocket-row-chevron" viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>
          </button>

          <button
            v-if="layoutState?.isCompact"
            type="button"
            class="pocket-action-row pocket-pilot-row"
            :aria-expanded="pilotPreviewOpen"
            @click="pilotPreviewOpen = !pilotPreviewOpen"
          >
            <div class="pocket-action-copy">
              <span class="pocket-action-label-line">
                <span class="pocket-action-label">{{ t('pocketPilotTitle') }}</span>
                <span class="pocket-pilot-badge">{{ t('pocketPilotBadge') }}</span>
              </span>
              <span class="pocket-action-desc">{{ t('pocketPilotDesc') }}</span>
            </div>
            <svg class="pocket-row-chevron" :class="{ rotated: pilotPreviewOpen }" viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>
          </button>
          <p v-if="layoutState?.isCompact && pilotPreviewOpen" class="pocket-pilot-hint" role="status">
            {{ t('pocketPilotPreviewHint') }}
          </p>
        </div>
      </div>
    </div>
</template>
