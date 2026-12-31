import { getCurrentInstance, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue';
import {
  clampPocketOrbPosition,
  loadPocketOrbPosition,
  resolvePocketOrbDock,
  savePocketOrbPosition,
} from '../mobile-ux-helpers.mjs';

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
let fabActivePointerId = null;
let fabDragMoved = false;
let fabStartX = 0;
let fabStartY = 0;
let fabInitialX = 0;
let fabInitialY = 0;
let fabOrbSize = 48;
let suppressFabClickUntil = 0;

function syncFabBounds() {
  if (typeof window === 'undefined') return;
  const clamped = clampPocketOrbPosition({
    x: fabPos.x === -1 ? 14 : fabPos.x,
    y: fabPreferredY,
    viewportWidth: window.innerWidth,
    viewportHeight: window.innerHeight,
    orbSize: fabOrbSize,
  });
  fabPos.y = clamped.y;
  if (fabPos.x !== -1) fabPos.x = clamped.x;
}

function resetFabDragState() {
  fabActivePointerId = null;
  fabDragMoved = false;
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
    resetFabDragState();
    if (typeof window !== 'undefined') {
      window.removeEventListener('resize', syncFabBounds);
    }
  });
}

function onFabPointerDown(event) {
  if (event.pointerType === 'mouse' && event.button !== 0) return;
  if (fabActivePointerId !== null) return;
  fabActivePointerId = event.pointerId;
  isDraggingFab.value = false;
  fabDragMoved = false;
  fabStartX = event.clientX;
  fabStartY = event.clientY;
  const rect = event.currentTarget.getBoundingClientRect();
  fabInitialX = rect.left;
  fabInitialY = rect.top;
  fabOrbSize = Math.max(40, Math.round(rect.width || 48));
  try {
    event.currentTarget.setPointerCapture(event.pointerId);
  } catch {
    // ignore in synthetic pointer events
  }
}

function onFabPointerMove(event) {
  if (fabActivePointerId === null || event.pointerId !== fabActivePointerId) return;
  const dx = event.clientX - fabStartX;
  const dy = event.clientY - fabStartY;
  if (!fabDragMoved && Math.hypot(dx, dy) >= 10) {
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
  fabActivePointerId = null;
  const wasDragged = fabDragMoved;
  fabDragMoved = false;
  isDraggingFab.value = false;
  try {
    event.currentTarget.releasePointerCapture(event.pointerId);
  } catch {
    // ignore
  }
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
    suppressFabClickUntil = Date.now() + 360;
  } else {
    suppressFabClickUntil = Date.now() + 360;
    void openQuickNoteOverlay();
  }
}

function onFabPointerCancel(event) {
  if (fabActivePointerId === null) return;
  if (event?.pointerId !== undefined && event.pointerId !== fabActivePointerId) return;
  resetFabDragState();
  try {
    if (event?.pointerId !== undefined) {
      event.currentTarget?.releasePointerCapture?.(event.pointerId);
    }
  } catch {
    // ignore
  }
}

function onFabClick() {
  if (Date.now() <= suppressFabClickUntil || isDraggingFab.value || fabDragMoved) return;
  void openQuickNoteOverlay();
}

let lastFocusedBeforeQuickNote = null;
watch(quickNoteOpen, (open, prev) => {
  if (prev && !open && lastFocusedBeforeQuickNote) {
    const target = lastFocusedBeforeQuickNote;
    lastFocusedBeforeQuickNote = null;
    void nextTick(() => {
      try {
        if (target?.isConnected !== false) target?.focus?.();
      } catch {}
    });
  }
});

async function openQuickNoteOverlay() {
  if (!quickNoteOpen.value && typeof document !== 'undefined' && document.activeElement instanceof HTMLElement) {
    lastFocusedBeforeQuickNote = document.activeElement;
  }
  quickNoteOpen.value = true;
  quickNoteSaved.value = false;
  await nextTick();
  quickNoteInputRef.value?.focus();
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
    quickNoteFileRef,
    quickNoteCameraRef,
    quickNoteSaved,
    quickNoteInputRef,
    persistQuickNote,
    fabPos,
    isDraggingFab,
    onFabPointerDown,
    onFabPointerMove,
    onFabPointerUp,
    onFabPointerCancel,
    onFabClick,
    resetFabDragState,
    openQuickNoteOverlay,
    loadCaptureVisionTarget,
    selectCaptureImage,
    removeCaptureImage,
    recognizeCaptureImage,
    recognizeCaptureAsTicket,
    applyCaptureSuggestion,
    submitQuickNote,
  });
}
