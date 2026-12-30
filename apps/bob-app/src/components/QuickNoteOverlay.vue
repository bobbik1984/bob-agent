<script setup>
import { inject } from 'vue';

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

async function handleOrganizeCurrentInfo() {
  quickNoteOpen.value = false;
  if (organizeSessionsViaAgent) {
    await organizeSessionsViaAgent();
  }
}
</script>

<template>
    <!-- Draggable Edge-Snapping QuickNote Floating Bubble (compact unobstructed Chat only) -->
    <button
      v-if="layoutState?.isCompact && activeDrawer === 'chat' && !settingsOpen && !navigationOpen && !projectDetailOpen"
      type="button"
      class="mobile-fab"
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
      @pointercancel="onFabPointerUp"
    >
      <svg class="fab-svg fab-pen-svg" viewBox="0 0 24 24" aria-hidden="true">
        <path d="M12 20h9" />
        <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z" />
      </svg>
    </button>

    <!-- QuickNote Glassmorphism Overlay (Restored from legacy QuickNoteOverlay.vue) -->
    <div
      v-if="quickNoteOpen"
      class="quicknote-overlay"
      @click.self="quickNoteOpen = false"
    >
      <div class="quicknote-card">
        <div class="inbox-title-group" style="justify-content: space-between; padding-bottom: 6px; border-bottom: 1px solid var(--line);">
          <div style="display: flex; align-items: center; gap: 6px;">
            <img :src="brandLogo" alt="" style="width: 24px; height: 16px; object-fit: contain;" />
          </div>
          <div style="display: flex; align-items: center; gap: 6px;">
            <button
              type="button"
              class="btn tonal tiny bob-organize-header-btn"
              :title="t('organizeCurrentInfoTooltip')"
              @click="handleOrganizeCurrentInfo"
            >
              <svg class="inline-svg-xs" viewBox="0 0 24 24"><path d="m12 3 1.912 5.886a2 2 0 0 0 1.272 1.272L21 12l-5.886 1.912a2 2 0 0 0-1.272 1.272L12 21l-1.912-5.886a2 2 0 0 0-1.272-1.272L3 12l5.886-1.912a2 2 0 0 0 1.272-1.272L12 3z"/></svg>
              <span>{{ t('organizeCurrentInfoBtn') }}</span>
            </button>
            <button type="button" style="border:0;background:none;cursor:pointer;font-size:16px;padding:0 4px;color:var(--text-secondary);" @click="quickNoteOpen = false">×</button>
          </div>
        </div>
        <form class="quicknote-input-row" @submit.prevent="submitQuickNote">
          <textarea ref="quickNoteInputRef" v-model="quickNoteText" class="quicknote-input" rows="2"
            :disabled="quickNoteBusy" :aria-label="t('quickNotePlaceholder')" :placeholder="t('quickNotePlaceholder')"
            @keydown.enter.exact.prevent="!$event.isComposing && submitQuickNote()"></textarea>
          <span v-if="quickNoteSaved" class="quicknote-saved-badge">
            {{ t('quickNoteSavedHint') }}
          </span>
        </form>
        <p v-if="quickNoteError" role="alert">{{ t('quickNoteSaveError') }}</p>

        <div class="quicknote-actions-row">
          <input ref="quickNoteFileRef" class="capture-file-input" type="file" accept="image/png,image/jpeg,image/webp" @change="selectCaptureImage" />
          <input ref="quickNoteCameraRef" class="capture-file-input" type="file" accept="image/png,image/jpeg,image/webp" capture="environment" @change="selectCaptureImage" />
          <button class="quicknote-action-pill" type="button" :disabled="quickNoteBusy || quickNoteImageBusy || quickNoteRecognizing" @click="quickNoteCameraRef?.click()">
            <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 6h4l2-3h4l2 3h4v15H4z"/><circle cx="12" cy="13" r="4"/></svg>{{ t('captureCamera') }}
          </button>
          <button class="quicknote-action-pill" type="button" :disabled="quickNoteBusy || quickNoteImageBusy || quickNoteRecognizing" @click="quickNoteFileRef?.click()">
            <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="2"/><path d="m3 17 6-6 4 4 3-3 5 5"/><circle cx="16" cy="7" r="1"/></svg>{{ t('captureChooseImage') }}
          </button>
          <span v-if="quickNoteImageBusy" role="status">{{ t('saving') }}</span>
          <span style="flex: 1;"></span>
          <button class="btn primary tiny" type="button" :disabled="quickNoteBusy || (!quickNoteText.trim() && !quickNoteMediaId)" @click="submitQuickNote">
            {{ t(quickNoteBusy ? 'saving' : 'quickNoteSave') }}
          </button>
        </div>
        <div v-if="quickNoteMediaId" class="capture-photo-panel">
          <img v-if="quickNoteImage" :src="quickNoteImage" :alt="t('captureOriginal')" />
          <p>{{ t('captureImageStored') }}</p>
          <button type="button" :disabled="quickNoteBusy || quickNoteRecognizing" @click="removeCaptureImage">{{ t('captureRemove') }}</button>
          <template v-if="quickNoteVisionTarget">
            <p>{{ t('captureRecognitionDestination', { model: quickNoteVisionTarget.model_ref, endpoint: quickNoteVisionTarget.base_url }) }}</p>
            <div style="display:flex;gap:8px;flex-wrap:wrap;">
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
        <p v-if="quickNoteImageError" role="alert">{{ t(quickNoteImageError) }}</p>
      </div>
    </div>
</template>
