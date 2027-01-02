import { getCurrentInstance, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue';
import {
  clampPocketOrbPosition,
  loadPocketOrbPosition,
  resolvePocketOrbDock,
  savePocketOrbPosition,
} from '../mobile-ux-helpers.mjs';
import {
  buildTicketDraftFromScan,
  classifyScannedCode,
  normalizeCapturedPhotoPayload,
} from '../ticket-barcode.mjs';
import { openExternalUrl } from '../external-links.mjs';

export function useQuickNote(ctx) {
  const {
    t,
    available,
    kernelBridge,
    clientState,
    saveClientState,
    loadPersonalOps,
    reload,
  } = ctx;

// Floating QuickNote Bubble (FAB) & QuickNote Overlay (ported from legacy bob-agent)
const quickNoteOpen = ref(false);
const quickNoteText = ref(clientState.quickNote?.text || '');
const quickNoteProject = ref(clientState.quickNote?.project || '');
const quickNoteProjectTitle = ref(clientState.quickNote?.title || '');
const quickNoteBusy = ref(false);
const quickNoteError = ref(false);
let quickNotePending = clientState.quickNote?.pending || null;

const quickNoteMediaId = ref(clientState.quickNote?.mediaId || '');
const quickNoteImage = ref('');
const quickNoteImageBusy = ref(false);
const quickNoteImageError = ref('');
const quickNoteSuggestion = ref(clientState.quickNote?.suggestion || '');
const quickNoteVisionTarget = ref(null);
const quickNoteRecognizing = ref(false);
const quickNoteScanning = ref(false);
const quickNoteScanModalOpen = ref(false);
const quickNoteScanResult = ref(null);
const quickNoteScanSaving = ref(false);
const quickNoteScanPairing = ref(false);
const quickNoteFileRef = ref(null);
const quickNoteCameraRef = ref(null);
let quickNoteImageGeneration = 0;
const quickNoteSaved = ref(false);
const quickNoteInputRef = ref(null);
function persistQuickNote() {
  clientState.quickNote = { text: quickNoteText.value, project: quickNoteProject.value,
    title: quickNoteProjectTitle.value, pending: quickNotePending, mediaId: quickNoteMediaId.value, suggestion: quickNoteSuggestion.value };
  saveClientState(clientState);
}
watch([quickNoteText, quickNoteProject, quickNoteProjectTitle, quickNoteMediaId, quickNoteSuggestion], () => {
  quickNoteSaved.value = false;
  persistQuickNote();
}, { flush: 'sync' });
const initialOrb = loadPocketOrbPosition();
let fabPreferredY = initialOrb.y;
const fabPos = reactive({
  x: -1,
  y: initialOrb.y,
  isRight: initialOrb.isRight,
});
const isDraggingFab = ref(false);
const quickNoteVoiceListening = ref(false);
const quickNoteVoiceNotice = ref('');
let quickNoteSpeechRec = null;
let fabActivePointerId = null;
let fabDragMoved = false;
let fabLongPressTriggered = false;
let fabLongPressTimer = null;
let fabWindowBound = false;
let fabStartX = 0;
let fabStartY = 0;
let fabInitialX = 0;
let fabInitialY = 0;
let fabOrbSize = 46;
let suppressFabClickUntil = 0;

function stopQuickNoteVoice() {
  if (quickNoteSpeechRec) {
    try { quickNoteSpeechRec.stop(); } catch {}
    quickNoteSpeechRec = null;
  }
  quickNoteVoiceListening.value = false;
}

async function startQuickNoteVoice({ silentIfUnsupported = false } = {}) {
  if (quickNoteVoiceListening.value) {
    stopQuickNoteVoice();
    return;
  }
  quickNoteVoiceNotice.value = '';
  const lang = ctx.locale?.value || (typeof document !== 'undefined' ? document.documentElement.lang : '') || 'zh-CN';
  if (typeof kernelBridge?.recognizeSpeech === 'function') {
    quickNoteVoiceListening.value = true;
    let fallbackToWebSpeech = false;
    try {
      const res = await kernelBridge.recognizeSpeech(lang, t('voiceInputListening'));
      const spoken = String(res?.text || '').trim();
      if (spoken) {
        quickNoteText.value = quickNoteText.value.trim()
          ? `${quickNoteText.value.trim()} ${spoken}`
          : spoken;
      }
      return;
    } catch (err) {
      const msg = String(err?.message || err || '');
      if (msg.includes('SPEECH_CANCELLED') || msg.includes('SPEECH_BUSY')) return;
      fallbackToWebSpeech = true;
    } finally {
      quickNoteVoiceListening.value = false;
    }
    if (!fallbackToWebSpeech) return;
  }
  const SR = globalThis?.SpeechRecognition || globalThis?.webkitSpeechRecognition;
  if (!SR) {
    if (!silentIfUnsupported) quickNoteVoiceNotice.value = t('voiceInputUnsupported');
    return;
  }
  try {
    const rec = new SR();
    rec.lang = lang;
    rec.interimResults = false;
    rec.continuous = false;
    rec.onresult = e => {
      const spoken = Array.from(e.results || [])
        .map(r => r?.[0]?.transcript || '')
        .join('')
        .trim();
      if (spoken) {
        quickNoteText.value = quickNoteText.value.trim()
          ? `${quickNoteText.value.trim()} ${spoken}`
          : spoken;
      }
    };
    rec.onerror = e => {
      quickNoteVoiceListening.value = false;
      quickNoteSpeechRec = null;
      if (e?.error && e.error !== 'no-speech' && e.error !== 'aborted') {
        quickNoteVoiceNotice.value = t('voiceInputError');
      }
    };
    rec.onend = () => {
      quickNoteVoiceListening.value = false;
      quickNoteSpeechRec = null;
    };
    quickNoteSpeechRec = rec;
    quickNoteVoiceListening.value = true;
    rec.start();
  } catch {
    quickNoteVoiceListening.value = false;
    quickNoteSpeechRec = null;
    if (!silentIfUnsupported) quickNoteVoiceNotice.value = t('voiceInputUnsupported');
  }
}

function toggleQuickNoteVoice() {
  void startQuickNoteVoice({ silentIfUnsupported: false });
}

function clearFabLongPressTimer() {
  if (fabLongPressTimer) {
    clearTimeout(fabLongPressTimer);
    fabLongPressTimer = null;
  }
}

function unbindFabWindowListeners() {
  if (!fabWindowBound || typeof window === 'undefined') return;
  fabWindowBound = false;
  window.removeEventListener('pointermove', onFabPointerMove);
  window.removeEventListener('pointerup', onFabPointerUp);
  window.removeEventListener('pointercancel', onFabPointerCancel);
  window.removeEventListener('blur', resetFabDragState);
}

function bindFabWindowListeners() {
  if (fabWindowBound || typeof window === 'undefined') return;
  fabWindowBound = true;
  window.addEventListener('pointermove', onFabPointerMove, { passive: true });
  window.addEventListener('pointerup', onFabPointerUp);
  window.addEventListener('pointercancel', onFabPointerCancel);
  window.addEventListener('blur', resetFabDragState);
}

function syncFabBounds() {
  if (typeof window === 'undefined') return;
  const clamped = clampPocketOrbPosition({
    x: fabPos.x === -1 ? 16 : fabPos.x,
    y: fabPreferredY,
    viewportWidth: window.innerWidth,
    viewportHeight: window.innerHeight,
    orbSize: fabOrbSize,
  });
  fabPos.y = clamped.y;
  if (fabPos.x !== -1) fabPos.x = clamped.x;
}

function resetFabDragState() {
  clearFabLongPressTimer();
  unbindFabWindowListeners();
  fabActivePointerId = null;
  fabDragMoved = false;
  fabLongPressTriggered = false;
  isDraggingFab.value = false;
  fabPos.x = -1;
  syncFabBounds();
}

if (getCurrentInstance()) {
  onMounted(() => {
    syncFabBounds();
    if (typeof window !== 'undefined') {
      window.addEventListener('resize', syncFabBounds, { passive: true });
    }
  });
  onUnmounted(() => {
    stopQuickNoteVoice();
    resetFabDragState();
    if (typeof window !== 'undefined') {
      window.removeEventListener('resize', syncFabBounds);
    }
  });
}

function onFabPointerDown(event) {
  if (event.pointerType === 'mouse' && event.button !== 0) return;
  // Always start fresh — never let a stale pointer ID lock out future taps on WebView.
  clearFabLongPressTimer();
  unbindFabWindowListeners();
  fabActivePointerId = event.pointerId;
  isDraggingFab.value = false;
  fabDragMoved = false;
  fabLongPressTriggered = false;
  fabStartX = event.clientX;
  fabStartY = event.clientY;
  const rect = event.currentTarget?.getBoundingClientRect?.() || { left: 16, top: fabPos.y, width: 46 };
  fabInitialX = rect.left;
  fabInitialY = rect.top;
  fabOrbSize = Math.max(40, Math.round(rect.width || 46));
  bindFabWindowListeners();
  fabLongPressTimer = setTimeout(() => {
    fabLongPressTimer = null;
    if (fabActivePointerId === null || fabDragMoved) return;
    fabLongPressTriggered = true;
    suppressFabClickUntil = Date.now() + 600;
    try { globalThis?.navigator?.vibrate?.(18); } catch {}
    void openQuickNoteOverlay({ startVoice: true });
  }, 480);
}

function onFabPointerMove(event) {
  if (fabActivePointerId === null || event.pointerId !== fabActivePointerId) return;
  const dx = event.clientX - fabStartX;
  const dy = event.clientY - fabStartY;
  if (!fabDragMoved && Math.hypot(dx, dy) >= 12) {
    clearFabLongPressTimer();
    fabDragMoved = true;
    isDraggingFab.value = true;
  }
  if (fabDragMoved) {
    const clamped = clampPocketOrbPosition({
      x: fabInitialX + dx,
      y: fabInitialY + dy,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
      orbSize: fabOrbSize,
    });
    fabPos.x = clamped.x;
    fabPos.y = clamped.y;
  }
}

function onFabPointerUp(event) {
  if (fabActivePointerId === null || event.pointerId !== fabActivePointerId) return;
  clearFabLongPressTimer();
  unbindFabWindowListeners();
  fabActivePointerId = null;
  const wasDragged = fabDragMoved;
  const wasLongPress = fabLongPressTriggered;
  fabDragMoved = false;
  fabLongPressTriggered = false;
  isDraggingFab.value = false;
  if (wasDragged) {
    const docked = resolvePocketOrbDock({
      x: fabPos.x === -1 ? fabInitialX : fabPos.x,
      y: fabPos.y,
      viewportWidth: window.innerWidth,
      viewportHeight: window.innerHeight,
      orbSize: fabOrbSize,
    });
    fabPreferredY = docked.y;
    fabPos.isRight = docked.isRight;
    fabPos.y = docked.y;
    fabPos.x = -1;
    savePocketOrbPosition(docked);
    suppressFabClickUntil = Date.now() + 450;
  } else if (wasLongPress) {
    suppressFabClickUntil = Date.now() + 450;
  }
  // For normal taps (!wasDragged && !wasLongPress), native @click opens reliably without pointer-capture loss.
}

function onFabPointerCancel(event) {
  if (fabActivePointerId === null) return;
  if (event?.pointerId !== undefined && event.pointerId !== fabActivePointerId) return;
  resetFabDragState();
}

function onFabClick() {
  if (Date.now() <= suppressFabClickUntil || isDraggingFab.value || fabDragMoved) return;
  void openQuickNoteOverlay();
}

let lastFocusedBeforeQuickNote = null;
watch(quickNoteOpen, (open, prev) => {
  if (prev && !open) {
    stopQuickNoteVoice();
    quickNoteVoiceNotice.value = '';
    quickNoteScanModalOpen.value = false;
    quickNoteScanResult.value = null;
    if (lastFocusedBeforeQuickNote) {
      const target = lastFocusedBeforeQuickNote;
      lastFocusedBeforeQuickNote = null;
      void nextTick(() => {
        try {
          if (target?.isConnected !== false) target?.focus?.();
        } catch {}
      });
    }
  }
});

async function openQuickNoteOverlay({ startVoice = false } = {}) {
  if (!quickNoteOpen.value && typeof document !== 'undefined' && document.activeElement instanceof HTMLElement) {
    lastFocusedBeforeQuickNote = document.activeElement;
  }
  quickNoteOpen.value = true;
  quickNoteSaved.value = false;
  quickNoteVoiceNotice.value = '';
  await nextTick();
  quickNoteInputRef.value?.focus();
  if (startVoice) {
    startQuickNoteVoice({ silentIfUnsupported: true });
  }
  if (quickNoteMediaId.value && !quickNoteImage.value) {
    try {
      const image = await kernelBridge.captureMediaGet(quickNoteMediaId.value);
      quickNoteImage.value = `data:${image.mime};base64,${image.base64}`;
    } catch { quickNoteImageError.value = 'captureImageMissing'; }
  }
  void loadCaptureVisionTarget();
}
async function loadCaptureVisionTarget() {
  try { quickNoteVisionTarget.value = await kernelBridge.captureVisionTarget(); }
  catch { quickNoteVisionTarget.value = null; }
}

function applyQuickScanCode(raw, format = '') {
  quickNoteScanModalOpen.value = false;
  const classified = classifyScannedCode(raw);
  if (!classified) return;
  quickNoteImageError.value = '';
  quickNoteScanResult.value = {
    ...classified,
    format: String(format || ''),
    savedTicket: false,
    paired: false,
    copied: false,
  };
}

async function triggerQuickScan() {
  if (quickNoteBusy.value || quickNoteScanning.value) return;
  quickNoteImageError.value = '';
  quickNoteVoiceNotice.value = '';
  if (typeof kernelBridge?.scanCode === 'function') {
    quickNoteScanning.value = true;
    try {
      const res = await kernelBridge.scanCode();
      const raw = typeof res === 'string' ? res : res?.code;
      const fmt = typeof res === 'object' && res ? res.format : '';
      if (raw) applyQuickScanCode(raw, fmt);
      return;
    } catch (err) {
      const msg = String(err?.message || err || '');
      if (msg.includes('SCAN_CANCELLED')) return;
      if (msg.includes('SCAN_PERMISSION_DENIED')) {
        quickNoteImageError.value = 'qrCameraDenied';
        return;
      }
      if (msg.includes('SCAN_BUSY')) {
        quickNoteImageError.value = 'qrCameraBusy';
        return;
      }
      if (msg.includes('SCAN_UNAVAILABLE') || msg.includes('SCAN_LAUNCH_FAILED')) {
        quickNoteImageError.value = 'qrCameraUnavailable';
        return;
      }
      // SCAN_UNSUPPORTED / non-Android web runtime falls through to Web QR modal.
    } finally {
      quickNoteScanning.value = false;
    }
  }
  quickNoteScanModalOpen.value = true;
}

async function saveQuickScanAsTicket() {
  const item = quickNoteScanResult.value;
  if (!item?.raw || quickNoteScanSaving.value) return;
  const draft = buildTicketDraftFromScan(item.raw);
  if (!draft?.autoSaveable || !draft.payload) return;
  if (typeof ctx.handleSaveTicket !== 'function') return;
  quickNoteScanSaving.value = true;
  quickNoteImageError.value = '';
  try {
    const ok = await ctx.handleSaveTicket(draft.payload);
    if (ok === false) {
      quickNoteImageError.value = 'quickScanSaveTicketFailed';
      return;
    }
    if (quickNoteScanResult.value?.raw === item.raw) {
      quickNoteScanResult.value = { ...quickNoteScanResult.value, savedTicket: true };
    }
    quickNoteSaved.value = true;
  } catch {
    quickNoteImageError.value = 'quickScanSaveTicketFailed';
  } finally {
    quickNoteScanSaving.value = false;
  }
}

function openQuickScanUrl() {
  const url = quickNoteScanResult.value?.url;
  if (!url) return;
  void openExternalUrl(url);
}

async function connectQuickScanPairing() {
  const item = quickNoteScanResult.value;
  const uri = item?.value || item?.raw;
  if (!uri || quickNoteScanPairing.value || item?.paired) return;
  quickNoteScanPairing.value = true;
  quickNoteImageError.value = '';
  try {
    if (uri.startsWith('bob://pair?') && typeof kernelBridge?.nodeConnect === 'function') {
      await kernelBridge.nodeConnect({ qrCode: uri });
    } else if (typeof kernelBridge?.pairingQrPropose === 'function') {
      await kernelBridge.pairingQrPropose(uri);
      if (typeof kernelBridge?.pairingFinish === 'function') {
        await kernelBridge.pairingFinish();
      }
    } else {
      throw new Error('PAIRING_UNAVAILABLE');
    }
    if (quickNoteScanResult.value?.raw === item.raw) {
      quickNoteScanResult.value = { ...quickNoteScanResult.value, paired: true };
    }
    quickNoteSaved.value = true;
    void ctx.loadModelHub?.({ skipAutoDiscover: true });
    void reload?.();
  } catch {
    quickNoteImageError.value = 'quickScanPairFailed';
  } finally {
    quickNoteScanPairing.value = false;
  }
}

async function sendQuickScanToBob() {
  const item = quickNoteScanResult.value;
  if (!item?.raw) return;
  const prompt =
    item.kind === 'url'
      ? t('quickScanAskBobUrlPrompt', { url: item.url || item.raw })
      : t('quickScanAskBobTicketPrompt', { code: item.raw });
  quickNoteScanResult.value = null;
  quickNoteOpen.value = false;
  if (typeof ctx.openAssistant === 'function') {
    await ctx.openAssistant();
  }
  if (typeof ctx.send === 'function') {
    await ctx.send({ directText: prompt });
  } else if (ctx.draft) {
    ctx.draft.value = prompt;
  }
}

function insertQuickScanToDraft() {
  const item = quickNoteScanResult.value;
  if (!item?.raw) return;
  const insertText =
    item.kind === 'boarding_pass' && item.bcbp
      ? [
          [item.bcbp.flightCode, `${item.bcbp.origin}-${item.bcbp.destination}`].filter(Boolean).join(' '),
          item.bcbp.dateStr,
          item.bcbp.seat ? `${t('ticketSeatLabel')} ${item.bcbp.seat}` : '',
          item.bcbp.pnr ? `PNR ${item.bcbp.pnr}` : '',
        ]
          .filter(Boolean)
          .join(' · ')
      : item.raw;
  quickNoteText.value = quickNoteText.value.trim()
    ? `${quickNoteText.value.trim()}\n${insertText}`
    : insertText;
  quickNoteScanResult.value = null;
  void nextTick(() => quickNoteInputRef.value?.focus?.());
}

function copyQuickScanResult() {
  const item = quickNoteScanResult.value;
  if (!item?.raw) return;
  try {
    navigator.clipboard?.writeText(item.raw);
  } catch {}
  quickNoteScanResult.value = { ...item, copied: true };
}

function clearQuickScanResult() {
  quickNoteScanResult.value = null;
}

async function triggerQuickCamera() {
  if (quickNoteBusy.value || quickNoteImageBusy.value || quickNoteRecognizing.value) return;
  quickNoteImageError.value = '';
  if (typeof kernelBridge?.takePhoto === 'function') {
    const generation = ++quickNoteImageGeneration;
    quickNoteImageBusy.value = true;
    let fallbackToHtmlCapture = false;
    try {
      const res = await kernelBridge.takePhoto();
      const photo = normalizeCapturedPhotoPayload(res);
      if (!photo) {
        quickNoteImageError.value = 'captureImageSaveFailed';
        return;
      }
      const stored = await kernelBridge.captureMediaPut(photo.mime, photo.base64);
      if (generation !== quickNoteImageGeneration) return;
      quickNoteMediaId.value = stored.id;
      quickNoteImage.value = `data:${photo.mime};base64,${photo.base64}`;
      quickNoteSuggestion.value = '';
      quickNoteSaved.value = false;
      return;
    } catch (err) {
      const msg = String(err?.message || err || '');
      if (msg.includes('CAMERA_CANCELLED')) return;
      if (msg.includes('CAMERA_PERMISSION_DENIED')) {
        quickNoteImageError.value = 'cameraPermissionDenied';
        return;
      }
      if (msg.includes('CAMERA_BUSY')) {
        quickNoteImageError.value = 'cameraBusy';
        return;
      }
      if (
        msg.includes('CAMERA_UNAVAILABLE') ||
        msg.includes('CAMERA_CAPTURE_FAILED') ||
        msg.includes('CAMERA_FILE_ERROR') ||
        msg.includes('CAMERA_ENCODE_FAILED') ||
        msg.includes('CAMERA_LAUNCH_FAILED')
      ) {
        quickNoteImageError.value = 'cameraUnavailable';
        return;
      }
      fallbackToHtmlCapture = true;
    } finally {
      quickNoteImageBusy.value = false;
    }
    if (fallbackToHtmlCapture) {
      quickNoteCameraRef.value?.click();
    }
    return;
  }
  quickNoteCameraRef.value?.click();
}

async function selectCaptureImage(event) {
  const file = event.target.files?.[0];
  event.target.value = '';
  if (!file || quickNoteBusy.value || quickNoteImageBusy.value || quickNoteRecognizing.value) return;
  quickNoteImageError.value = '';
  if (!['image/png', 'image/jpeg', 'image/webp'].includes(file.type) || file.size > 8 * 1024 * 1024) {
    quickNoteImageError.value = 'captureImageInvalid'; return;
  }
  const generation = ++quickNoteImageGeneration;
  quickNoteImageBusy.value = true;
  try {
    const data = await new Promise((resolve, reject) => {
      const reader = new FileReader(); reader.onload = () => resolve(reader.result);
      reader.onerror = reject; reader.readAsDataURL(file);
    });
    await new Promise((resolve, reject) => {
      const image = new Image(); image.onload = () => image.naturalWidth * image.naturalHeight <= 40000000 ? resolve() : reject();
      image.onerror = reject; image.src = data;
    });
    const stored = await kernelBridge.captureMediaPut(file.type, data.split(',')[1]);
    if (generation !== quickNoteImageGeneration) return;
    quickNoteMediaId.value = stored.id;
    quickNoteImage.value = data;
    quickNoteSuggestion.value = '';
    quickNoteSaved.value = false;
  } catch { quickNoteImageError.value = 'captureImageSaveFailed'; }
  finally { quickNoteImageBusy.value = false; }
}
function removeCaptureImage() {
  if (quickNoteBusy.value || quickNoteImageBusy.value || quickNoteRecognizing.value) return;
  ++quickNoteImageGeneration;
  quickNoteMediaId.value = ''; quickNoteImage.value = ''; quickNoteSuggestion.value = '';
  quickNoteImageError.value = '';
}
async function recognizeCaptureImage() {
  if (!quickNoteMediaId.value || !quickNoteVisionTarget.value || quickNoteRecognizing.value || quickNoteBusy.value) return;
  const id = quickNoteMediaId.value;
  quickNoteRecognizing.value = true; quickNoteImageError.value = '';
  try {
    const result = await kernelBridge.captureRecognize(id, quickNoteVisionTarget.value.model_ref);
    if (id === quickNoteMediaId.value) quickNoteSuggestion.value = result.text;
  } catch { quickNoteImageError.value = 'captureRecognitionFailed'; }
  finally { quickNoteRecognizing.value = false; }
}
async function recognizeCaptureAsTicket() {
  if (!quickNoteMediaId.value || !quickNoteVisionTarget.value || quickNoteRecognizing.value || quickNoteBusy.value) return;
  const id = quickNoteMediaId.value;
  quickNoteRecognizing.value = true; quickNoteImageError.value = '';
  try {
    const result = await kernelBridge.ticketRecognize(id, quickNoteVisionTarget.value.model_ref);
    if (id === quickNoteMediaId.value) {
      quickNoteSuggestion.value = result?.text || t('ticketRecognizedSuccess');
      quickNoteSaved.value = true;
    }
    await loadPersonalOps();
  } catch { quickNoteImageError.value = 'captureRecognitionFailed'; }
  finally { quickNoteRecognizing.value = false; }
}
function applyCaptureSuggestion() {
  quickNoteText.value = [quickNoteText.value.trim(), quickNoteSuggestion.value.trim()].filter(Boolean).join('\n\n');
  quickNoteSuggestion.value = '';
}

async function submitQuickNote() {
  const content = quickNoteText.value.trim() || (quickNoteMediaId.value ? t('capturePhotoOnly') : '');
  if (!content || quickNoteBusy.value || quickNoteImageBusy.value || quickNoteRecognizing.value) return;
  quickNoteBusy.value = true;
  quickNoteError.value = false;
  const signature = JSON.stringify([content, quickNoteMediaId.value]);
  if (!quickNotePending || quickNotePending.signature !== signature) {
    quickNotePending = { signature, id: `cap-${crypto.randomUUID()}` };
  }
  try {
    if (!available) throw new Error('NATIVE_HOST_REQUIRED');
    const pending = quickNotePending;
    persistQuickNote();
    if (kernelBridge.inboxCapture) {
      await kernelBridge.inboxCapture({ id: pending.id, content, mediaId: quickNoteMediaId.value || null });
    } else {
      await kernelBridge.captureCreate({ id: pending.id, content, mediaId: quickNoteMediaId.value || null });
    }
    quickNoteMediaId.value = ''; quickNoteImage.value = ''; quickNoteSuggestion.value = '';
    quickNoteText.value = '';
    quickNoteProject.value = '';
    quickNoteProjectTitle.value = '';
    quickNotePending = null;
    persistQuickNote();
    quickNoteSaved.value = true;
    void loadPersonalOps();
    if (ctx.inbox?.loadInbox) void ctx.inbox.loadInbox();
    void reload();
  } catch {
    quickNoteError.value = true;
  } finally {
    quickNoteBusy.value = false;
  }
}

  return Object.assign(ctx, {
    quickNoteOpen,
    quickNoteText,
    quickNoteProject,
    quickNoteProjectTitle,
    quickNoteBusy,
    quickNoteError,
    quickNoteMediaId,
    quickNoteImage,
    quickNoteImageBusy,
    quickNoteImageError,
    quickNoteSuggestion,
    quickNoteVisionTarget,
    quickNoteRecognizing,
    quickNoteScanning,
    quickNoteScanModalOpen,
    quickNoteScanResult,
    quickNoteScanSaving,
    quickNoteScanPairing,
    quickNoteFileRef,
    quickNoteCameraRef,
    quickNoteSaved,
    quickNoteInputRef,
    persistQuickNote,
    fabPos,
    isDraggingFab,
    quickNoteVoiceListening,
    quickNoteVoiceNotice,
    toggleQuickNoteVoice,
    stopQuickNoteVoice,
    onFabPointerDown,
    onFabPointerMove,
    onFabPointerUp,
    onFabPointerCancel,
    onFabClick,
    resetFabDragState,
    openQuickNoteOverlay,
    loadCaptureVisionTarget,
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
    removeCaptureImage,
    recognizeCaptureImage,
    recognizeCaptureAsTicket,
    applyCaptureSuggestion,
    submitQuickNote,
  });
}
