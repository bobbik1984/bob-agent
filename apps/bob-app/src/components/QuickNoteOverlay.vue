<script setup>
import { inject, nextTick, onUnmounted, ref, watch } from 'vue';
import QRCode from 'qrcode';
import JarvisOrb from './JarvisOrb.vue';
import QrScanModal from './QrScanModal.vue';

const {
  t,
  layoutState,
  activeDrawer,
  settingsOpen,
  navigationOpen,
  projectDetailOpen,
  isDraggingFab,
  fabPos,
  quickNoteVoiceListening,
  quickNoteVoiceNotice,
  toggleQuickNoteVoice,
  onFabPointerDown,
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
  quickNoteFileRef,
  quickNoteCameraRef,
  quickNoteScanning,
  quickNoteScanModalOpen,
  quickNoteScanResult,
  quickNoteScanSaving,
  quickNoteScanPairing,
  triggerQuickScan,
  applyQuickScanCode,
  saveQuickScanAsTicket,
  openQuickScanUrl,
  connectQuickScanPairing,
  sendQuickScanToBob,
  insertQuickScanToDraft,
  copyQuickScanResult,
  clearQuickScanResult,
  triggerQuickCamera,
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
  captureQuickTodo,
  switchPrimaryDrawer,
} = inject('bobAppShell');

const quickNoteCardRef = ref(null);
const scanBpQrCanvasRef = ref(null);

watch(
  () => [quickNoteScanResult?.value?.kind, quickNoteScanResult?.value?.raw, scanBpQrCanvasRef.value],
  async ([kind, raw, canvasEl]) => {
    if (kind !== 'boarding_pass' || !raw || !canvasEl) return;
    await nextTick();
    if (!scanBpQrCanvasRef.value) return;
    try {
      await QRCode.toCanvas(scanBpQrCanvasRef.value, raw, {
        width: 176,
        margin: 2,
        errorCorrectionLevel: 'M',
      });
    } catch {}
  },
  { immediate: true },
);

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

async function handleQuickTodoAction() {
  const text = quickNoteText.value.trim();
  if (text && typeof captureQuickTodo === 'function') {
    const ok = await captureQuickTodo(text);
    if (ok !== false) {
      quickNoteText.value = '';
      quickNoteSaved.value = true;
    }
    return;
  }
  quickNoteOpen.value = false;
  if (typeof switchPrimaryDrawer === 'function') {
    await switchPrimaryDrawer('schedule');
  }
}
</script>

<template>
    <!-- Draggable Safe-Margin Bob Floating Orb (compact unobstructed Chat only) -->
    <button
      v-if="layoutState?.isCompact && activeDrawer === 'chat' && !settingsOpen && !navigationOpen && !projectDetailOpen"
      type="button"
      class="mobile-fab pocket-orb-fab"
      :class="{
        dragging: isDraggingFab,
        listening: quickNoteVoiceListening,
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
      @click="onFabClick"
      @contextmenu.prevent
    >
      <JarvisOrb
        size="compact"
        :mood="quickNoteVoiceListening ? 'speaking' : 'idle'"
        :interactive="false"
        class="pocket-orb-visual"
      />
    </button>

    <!-- Direct Quick Action Bottom Sheet (compact) / Modal (desktop) -->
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
            <JarvisOrb
              size="compact"
              :mood="quickNoteVoiceListening ? 'speaking' : 'idle'"
              :interactive="false"
              class="pocket-header-orb"
            />
            <strong class="pocket-sheet-title">{{ t('pocketSheetTitle') }}</strong>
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

        <input ref="quickNoteFileRef" class="capture-file-input" type="file" accept="image/png,image/jpeg,image/webp" @change="selectCaptureImage" />
        <input ref="quickNoteCameraRef" class="capture-file-input" type="file" accept="image/png,image/jpeg,image/webp" capture="environment" @change="selectCaptureImage" />

        <!-- 5 Direct One-Tap Actions: Voice, Scan, Camera, Gallery, Todo -->
        <div class="pocket-quick-grid">
          <button
            type="button"
            class="pocket-quick-tile"
            :class="{ recording: quickNoteVoiceListening }"
            :disabled="quickNoteBusy"
            @click="toggleQuickNoteVoice"
          >
            <svg class="pocket-tile-svg" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z" />
              <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
              <line x1="12" y1="19" x2="12" y2="22" />
            </svg>
            <span>{{ t(quickNoteVoiceListening ? 'voiceInputListening' : 'quickActionVoice') }}</span>
          </button>

          <button
            type="button"
            class="pocket-quick-tile"
            :disabled="quickNoteBusy || quickNoteScanning"
            @click="triggerQuickScan"
          >
            <svg class="pocket-tile-svg" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3" />
              <line x1="6" y1="12" x2="18" y2="12" />
            </svg>
            <span>{{ t(quickNoteScanning ? 'quickActionScanning' : 'quickActionScan') }}</span>
          </button>

          <button
            type="button"
            class="pocket-quick-tile"
            :disabled="quickNoteBusy || quickNoteImageBusy || quickNoteRecognizing"
            @click="triggerQuickCamera"
          >
            <svg class="pocket-tile-svg" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M4 6h4l2-3h4l2 3h4v15H4z" />
              <circle cx="12" cy="13" r="4" />
            </svg>
            <span>{{ t('captureCamera') }}</span>
          </button>

          <button
            type="button"
            class="pocket-quick-tile"
            :disabled="quickNoteBusy || quickNoteImageBusy || quickNoteRecognizing"
            @click="quickNoteFileRef?.click()"
          >
            <svg class="pocket-tile-svg" viewBox="0 0 24 24" aria-hidden="true">
              <rect x="3" y="3" width="18" height="18" rx="2" />
              <path d="m3 17 6-6 4 4 3-3 5 5" />
              <circle cx="16" cy="7" r="1" />
            </svg>
            <span>{{ t('captureChooseImage') }}</span>
          </button>

          <button
            type="button"
            class="pocket-quick-tile"
            :disabled="quickNoteBusy"
            @click="handleQuickTodoAction"
          >
            <svg class="pocket-tile-svg" viewBox="0 0 24 24" aria-hidden="true">
              <rect x="3" y="3" width="18" height="18" rx="3" />
              <path d="m9 12 2 2 4-4" />
            </svg>
            <span>{{ t(quickNoteText.trim() ? 'quickActionSaveTodo' : 'quickActionOpenTodo') }}</span>
          </button>
        </div>

        <!-- Scanned QR / Barcode Result Card (Zero Image Saved) -->
        <div v-if="quickNoteScanResult" class="pocket-scan-result" role="status">
          <div class="pocket-scan-result-head">
            <span class="pocket-scan-kind-badge">
              {{
                t(
                  quickNoteScanResult.kind === 'boarding_pass'
                    ? 'quickScanKindBoardingPass'
                    : quickNoteScanResult.kind === 'url'
                      ? 'quickScanKindUrl'
                      : quickNoteScanResult.kind === 'pairing'
                        ? 'quickScanKindPairing'
                        : 'quickScanKindText',
                )
              }}
            </span>
            <span class="pocket-scan-no-image">{{ t('quickScanNoImageStored') }}</span>
            <button
              type="button"
              class="pocket-scan-dismiss"
              :aria-label="t('close')"
              @click="clearQuickScanResult"
            >
              {{ t('close') }}
            </button>
          </div>

          <div v-if="quickNoteScanResult.kind === 'boarding_pass' && quickNoteScanResult.bcbp" class="pocket-scan-bp-row">
            <div class="pocket-scan-bp-summary">
              <strong>
                {{ [quickNoteScanResult.bcbp.flightCode, `${quickNoteScanResult.bcbp.origin} → ${quickNoteScanResult.bcbp.destination}`].filter(Boolean).join(' · ') }}
              </strong>
              <small>
                {{
                  [
                    quickNoteScanResult.bcbp.dateStr,
                    quickNoteScanResult.bcbp.seat ? `${t('ticketSeatLabel')} ${quickNoteScanResult.bcbp.seat}` : '',
                    quickNoteScanResult.bcbp.passengerName,
                    quickNoteScanResult.bcbp.pnr,
                  ].filter(Boolean).join(' · ')
                }}
              </small>
            </div>
            <div class="pocket-scan-bp-qr">
              <canvas ref="scanBpQrCanvasRef" class="pocket-scan-bp-qr-canvas" />
            </div>
          </div>
          <p v-else class="pocket-scan-raw">{{ quickNoteScanResult.raw }}</p>

          <div class="pocket-scan-actions">
            <button
              v-if="quickNoteScanResult.kind === 'boarding_pass'"
              type="button"
              class="btn primary tiny"
              :disabled="quickNoteScanSaving || quickNoteScanResult.savedTicket"
              @click="saveQuickScanAsTicket"
            >
              {{ t(quickNoteScanResult.savedTicket ? 'quickScanSavedToWallet' : 'quickScanSaveToWallet') }}
            </button>
            <button
              v-if="quickNoteScanResult.kind === 'pairing'"
              type="button"
              class="btn primary tiny"
              :disabled="quickNoteScanPairing || quickNoteScanResult.paired"
              @click="connectQuickScanPairing"
            >
              {{ t(quickNoteScanResult.paired ? 'quickScanPairedBtn' : quickNoteScanPairing ? 'quickScanPairingBusy' : 'quickScanPairNowBtn') }}
            </button>
            <button
              v-if="quickNoteScanResult.kind === 'url'"
              type="button"
              class="btn primary tiny"
              @click="openQuickScanUrl"
            >
              {{ t('quickScanOpenUrl') }}
            </button>
            <button
              v-if="quickNoteScanResult.kind === 'url'"
              type="button"
              class="mini-ghost-btn"
              @click="sendQuickScanToBob"
            >
              {{ t('quickScanAskBobUrlBtn') }}
            </button>
            <button
              v-if="quickNoteScanResult.kind === 'text'"
              type="button"
              class="btn primary tiny"
              @click="sendQuickScanToBob"
            >
              {{ t('quickScanAskBobTicketBtn') }}
            </button>
            <button
              v-if="quickNoteScanResult.kind !== 'pairing'"
              type="button"
              class="mini-ghost-btn"
              @click="insertQuickScanToDraft"
            >
              {{ t('quickScanInsertDraft') }}
            </button>
            <button type="button" class="mini-ghost-btn" @click="copyQuickScanResult">
              {{ t(quickNoteScanResult.copied ? 'ticketCopiedBtn' : 'ticketCopyBtn') }}
            </button>
          </div>
        </div>

        <p v-if="quickNoteVoiceNotice" class="pocket-inline-status" role="status">{{ quickNoteVoiceNotice }}</p>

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
      </div>
    </div>

    <Teleport to="body">
      <QrScanModal
        v-if="quickNoteScanModalOpen"
        mode="general"
        :auto-start="true"
        @detected="applyQuickScanCode"
        @close="quickNoteScanModalOpen = false"
      />
    </Teleport>
</template>
