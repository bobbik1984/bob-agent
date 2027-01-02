<script setup>
import { computed, inject, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import QRCode from 'qrcode';
import CaptureImage from './CaptureImage.vue';
import CustomSelect from './CustomSelect.vue';
import QrScanModal from './QrScanModal.vue';
import {
  buildTicketDraftFromScan,
  hasExplicitClockTime,
  mergeScannedFlightTicket,
  normalizeCapturedPhotoPayload,
  parseLocalDateTimeMs,
} from '../ticket-barcode.mjs';

const props = defineProps({
  notes: {
    type: Array,
    default: () => [],
  },
  busy: {
    type: Boolean,
    default: false,
  },
  recognizing: {
    type: Boolean,
    default: false,
  },
});

const emit = defineEmits(['save-ticket', 'delete-ticket', 'recognize-ticket-file']);

const { t, locale } = useI18n();
const shell = inject('bobAppShell', null);
const fileInputRef = ref(null);
const cameraInputRef = ref(null);
const showManualForm = ref(false);
const activeModalId = ref(null);
const copiedField = ref('');
const desktopLayout = ref('grid');
const modalQrCanvas = ref(null);
const archiveExpanded = ref(false);
const fabSheetOpen = ref(false);
const scanModalOpen = ref(false);
const scanBusy = ref(false);
const cameraBusy = ref(false);
const ticketNotice = ref('');
const ticketNoticeTone = ref('info');
let copyTimer = null;
let noticeTimer = null;

const categoryOptions = computed(() => [
  { value: 'flight', label: t('ticketCategoryFlight') },
  { value: 'train', label: t('ticketCategoryTrain') },
  { value: 'movie', label: t('ticketCategoryMovie') },
  { value: 'exhibition', label: t('ticketCategoryExhibition') },
  { value: 'concert', label: t('ticketCategoryConcert') },
  { value: 'general', label: t('ticketCategoryGeneral') },
]);

const form = reactive({
  id: '',
  category: 'train',
  title: '',
  number: '',
  origin: '',
  destination: '',
  venue: '',
  startTime: '',
  endTime: '',
  seat: '',
  coach: '',
  gate: '',
  passenger: '',
  pickupCode: '',
  bookingId: '',
  qrPayload: '',
  mediaId: '',
});

function extractTerminalBadge(meta) {
  if (meta.gate) return meta.gate;
  const origin = String(meta.origin || '');
  const m = origin.match(/\b(T\d+)\b/i);
  if (m) return m[1].toUpperCase();
  if (meta.coach && (meta.category === 'movie' || meta.category === 'exhibition' || meta.category === 'concert')) {
    return meta.coach;
  }
  return '';
}

function parseTicketNote(note) {
  if (!note) return null;
  const tags = Array.isArray(note.tags) ? note.tags : [];
  const isTagged = tags.some(tag => tag === 'ticket' || String(tag).startsWith('ticket:'));
  const rawBody = note.body_markdown || note.body || '';
  let parsed = null;
  try {
    parsed = JSON.parse(rawBody);
  } catch {
    parsed = null;
  }
  if (!isTagged && (!parsed || parsed.kind !== 'ticket')) {
    return null;
  }
  const meta = parsed?.ticket && typeof parsed.ticket === 'object' ? parsed.ticket : parsed || {};
  const tagCat = tags
    .find(tag => String(tag).startsWith('ticket:'))
    ?.slice('ticket:'.length);
  const category = meta.category || parsed?.category || tagCat || 'general';
  const rawDate = String(meta.date || meta.flight_date || meta.travel_date || '').trim();
  const combineDateTime = (fullVal, timeVal) => {
    const f = String(fullVal || '').trim();
    if (f) {
      if (/^\d{1,2}:\d{2}/.test(f) && rawDate) return `${rawDate} ${f}`;
      return f;
    }
    const tv = String(timeVal || '').trim();
    if (!tv) return '';
    if (/^\d{4}-\d{2}-\d{2}/.test(tv)) return tv;
    if (rawDate && /^\d{1,2}:\d{2}/.test(tv)) return `${rawDate} ${tv}`;
    return tv;
  };
  const resolvedStartTime = combineDateTime(meta.start_time, meta.departure_time || meta.depart_time);
  const resolvedEndTime = combineDateTime(meta.end_time, meta.arrival_time || meta.arrive_time);
  const hasStartClock = Boolean(
    hasExplicitClockTime(resolvedStartTime) ||
      (Number(parsed?.start_at_ms || 0) > 0 && !resolvedStartTime),
  );
  const hasEndClock = Boolean(
    hasExplicitClockTime(resolvedEndTime) ||
      (Number(parsed?.end_at_ms || 0) > 0 && !resolvedEndTime),
  );
  const startAtMs =
    Number(parsed?.start_at_ms || 0) ||
    parseLocalDateTimeMs(resolvedStartTime) ||
    (rawDate ? parseLocalDateTimeMs(rawDate) : 0);
  const endAtMs = Number(parsed?.end_at_ms || 0) || parseLocalDateTimeMs(resolvedEndTime) || 0;

  const airline = meta.airline || meta.carrier || '';
  const aircraft = meta.aircraft || '';
  const duration = meta.duration || '';
  const bookingId =
    meta.booking_id || meta.ticket_no || meta.ticket_number || meta.order_no || meta.flight_info?.pnr || '';
  const explicitQrPayload =
    meta.qr_payload || meta.qrPayload || meta.barcode_data || meta.qr_code || meta.barcode || '';
  const pickupCode = meta.pickup_code || '';
  const frequentFlyer = meta.frequent_flyer || '';
  const price = meta.price || meta.amount || '';
  const meal = meta.meal || '';
  const checkinAdvice = meta.checkin_advice || meta.notes || parsed?.notes || '';
  const perks = Array.isArray(meta.perks) ? meta.perks.filter(Boolean).join(' · ') : meta.perks || '';

  const normalizedMeta = {
    category,
    date: rawDate || (/^\d{4}-\d{2}-\d{2}/.test(resolvedStartTime) ? resolvedStartTime.slice(0, 10) : ''),
    origin:
      meta.origin ||
      meta.departure_airport ||
      meta.departure_station ||
      meta.departure ||
      meta.from ||
      meta.flight_info?.origin ||
      '',
    destination:
      meta.destination ||
      meta.arrival_airport ||
      meta.arrival_station ||
      meta.arrival ||
      meta.to ||
      meta.flight_info?.destination ||
      '',
    venue: meta.venue || '',
    number:
      meta.number ||
      meta.flight_no ||
      meta.flight_number ||
      meta.train_no ||
      meta.flight_info?.flight_number ||
      '',
    start_time: resolvedStartTime,
    end_time: resolvedEndTime,
    seat: meta.seat || meta.seat_info || '',
    coach: meta.coach || meta.cabin || meta.cabin_class || meta.hall || meta.flight_info?.cabin || '',
    gate: meta.gate || meta.platform || '',
    passenger: meta.passenger || meta.passenger_name || meta.holder || '',
    pickup_code: pickupCode,
    qr_payload: explicitQrPayload,
    booking_id: bookingId,
    airline,
    aircraft,
    duration,
    price: price ? String(price) : '',
    meal,
    frequent_flyer: frequentFlyer,
    perks,
    checkin_advice: checkinAdvice,
    media_id: meta.media_id || '',
  };

  const extraDetails = [];
  if (airline || aircraft || meal) {
    extraDetails.push({
      key: 'ticketAirlineLabel',
      value: [airline, aircraft, meal].filter(Boolean).join(' · '),
      mono: false,
      copyable: false,
    });
  }
  if (pickupCode) {
    extraDetails.push({
      key: 'ticketPickupCodeLabel',
      value: String(pickupCode),
      mono: true,
      copyable: true,
    });
  }
  if (bookingId) {
    extraDetails.push({
      key: 'ticketBookingIdLabel',
      value: String(bookingId),
      mono: true,
      copyable: true,
    });
  }
  if (frequentFlyer) {
    extraDetails.push({
      key: 'ticketFrequentFlyerLabel',
      value: String(frequentFlyer),
      mono: true,
      copyable: true,
    });
  }
  if (price) {
    extraDetails.push({
      key: 'ticketPriceLabel',
      value: String(price),
      mono: false,
      copyable: false,
    });
  }
  if (perks) {
    extraDetails.push({
      key: 'ticketPerksLabel',
      value: perks,
      mono: false,
      copyable: false,
    });
  }
  if (checkinAdvice) {
    extraDetails.push({
      key: 'ticketCheckinLabel',
      value: checkinAdvice,
      mono: false,
      copyable: false,
    });
  }

  const qrPayload = String(explicitQrPayload || pickupCode || bookingId || '').trim();

  return {
    id: note.id,
    title: note.title || meta.title || 'Ticket',
    category,
    startAtMs: Number.isFinite(startAtMs) ? startAtMs : 0,
    endAtMs: Number.isFinite(endAtMs) ? endAtMs : 0,
    hasStartClock,
    hasEndClock,
    updatedAt: note.updated_at || 0,
    meta: normalizedMeta,
    terminalBadge: extractTerminalBadge(normalizedMeta),
    qrPayload,
    extraDetails,
    rawNote: note,
  };
}

const tickets = computed(() =>
  (props.notes || [])
    .map(parseTicketNote)
    .filter(Boolean)
    .sort((a, b) => (b.startAtMs || b.updatedAt) - (a.startAtMs || a.updatedAt)),
);

function isTicketExpired(item, now = Date.now()) {
  if (!item || !item.startAtMs) return false;
  if (!item.hasStartClock) {
    // Date-only passes stay upcoming for the full local calendar day.
    return item.startAtMs + 24 * 3600 * 1000 < now;
  }
  return item.startAtMs < now - 4 * 3600 * 1000;
}

const walletGroups = computed(() => {
  const now = Date.now();
  const upcoming = [];
  const undated = [];
  const expired = [];
  for (const item of tickets.value) {
    if (!item.startAtMs) {
      undated.push(item);
    } else if (!isTicketExpired(item, now)) {
      upcoming.push(item);
    } else {
      expired.push(item);
    }
  }
  upcoming.sort((a, b) => a.startAtMs - b.startAtMs);
  return { upcoming, undated, expired };
});

const activeTicket = computed(() => {
  if (!activeModalId.value) return null;
  return tickets.value.find(item => item.id === activeModalId.value) || null;
});

const activeTicketExpired = computed(() => isTicketExpired(activeTicket.value));

function normalizeCategory(cat) {
  switch (cat) {
    case 'flight':
      return 'flight';
    case 'train':
    case 'rail':
      return 'train';
    case 'movie':
    case 'film':
      return 'movie';
    case 'exhibition':
    case 'museum':
      return 'exhibition';
    case 'concert':
      return 'concert';
    default:
      return 'general';
  }
}

function categoryLabel(cat) {
  switch (normalizeCategory(cat)) {
    case 'flight':
      return t('ticketCategoryFlight');
    case 'train':
      return t('ticketCategoryTrain');
    case 'movie':
      return t('ticketCategoryMovie');
    case 'exhibition':
      return t('ticketCategoryExhibition');
    case 'concert':
      return t('ticketCategoryConcert');
    default:
      return t('ticketCategoryGeneral');
  }
}

function passSubText(item) {
  const parts = [];
  if (item.meta.airline) parts.push(item.meta.airline);
  else parts.push(categoryLabel(item.category));
  if (item.meta.number) parts.push(item.meta.number);
  if (item.meta.coach) parts.push(item.meta.coach);
  return parts.join(' · ');
}

function formatCountdownText(item, expired) {
  if (expired) return t('ticketCountdownArchived');
  if (!item.startAtMs) return t('ticketCountdownUndated');
  if (!item.hasStartClock) {
    const now = new Date();
    const todayMid = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    const target = new Date(item.startAtMs);
    const targetMid = new Date(target.getFullYear(), target.getMonth(), target.getDate()).getTime();
    const dayDiff = Math.round((targetMid - todayMid) / 86400000);
    if (dayDiff < 0) return t('ticketCountdownArchived');
    if (dayDiff === 0) return t('ticketCountdownToday');
    if (dayDiff === 1) return t('ticketCountdownTomorrow');
    return t('ticketCountdownDays', { count: dayDiff });
  }
  const diffMs = item.startAtMs - Date.now();
  if (diffMs <= 0) return t('ticketCountdownSoon');
  const hours = Math.ceil(diffMs / 3600000);
  if (hours < 24) return t('ticketCountdownHours', { count: Math.max(1, hours) });
  const days = Math.ceil(diffMs / 86400000);
  return t('ticketCountdownDays', { count: days });
}

function formatStatusChip(item, expired) {
  if (expired) return t('ticketStatusExpired');
  if (!item.startAtMs) return t('ticketStatusUndated');
  if (!item.hasStartClock) {
    return formatCountdownText(item, false);
  }
  const diffMs = item.startAtMs - Date.now();
  if (diffMs > 0 && diffMs < 14 * 86400000) {
    return formatCountdownText(item, false);
  }
  return t('ticketStatusUpcoming');
}

function bayHeadline(item, expired) {
  if (expired) return t('ticketBayArchivedTitle');
  if (!item.startAtMs) return t('ticketBayUndatedTitle');
  const cat = normalizeCategory(item.category);
  if (cat === 'movie' || cat === 'exhibition' || cat === 'concert') {
    return t('ticketBayMovieTitle');
  }
  return t('ticketBayReadyTitle');
}

function formatTicketTime(ms, rawStr) {
  if (rawStr) return rawStr;
  if (!ms) return '';
  try {
    const d = new Date(ms);
    const yyyy = d.getFullYear();
    const mm = String(d.getMonth() + 1).padStart(2, '0');
    const dd = String(d.getDate()).padStart(2, '0');
    const hh = String(d.getHours()).padStart(2, '0');
    const mi = String(d.getMinutes()).padStart(2, '0');
    return `${yyyy}-${mm}-${dd} ${hh}:${mi}`;
  } catch {
    return '';
  }
}

function formatClockOnly(ms, rawStr, hasClock = true) {
  if (!hasClock) return '--:--';
  const raw = String(rawStr || '').trim();
  if (raw) {
    const m = /(?:^|[ T])(\d{1,2}:\d{2})/.exec(raw);
    if (m) return m[1].padStart(5, '0');
    return '--:--';
  }
  if (!ms) return '--:--';
  try {
    return new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });
  } catch {
    return '--:--';
  }
}

function formatDateOnly(ms, rawStr) {
  let targetMs = ms;
  if (!targetMs && rawStr) {
    const parsed = parseLocalDateTimeMs(rawStr);
    if (parsed > 0) targetMs = parsed;
  }
  if (!targetMs) {
    if (rawStr && rawStr.includes(' ')) return rawStr.split(' ')[0];
    return t('ticketStatusUndated');
  }
  try {
    const d = new Date(targetMs);
    const isEn = String(locale?.value || '').toLowerCase().startsWith('en');
    if (isEn) {
      return d.toLocaleDateString('en-US', { month: 'short', day: 'numeric', weekday: 'short' });
    }
    const weekdays = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'];
    return `${d.getMonth() + 1}月${d.getDate()}日 ${weekdays[d.getDay()]}`;
  } catch {
    return rawStr ? rawStr.split(' ')[0] : '';
  }
}

function splitStationCode(raw) {
  const s = String(raw || '').trim();
  if (!s) return { code: '', name: '--' };
  const paren = /^(.+?)\s*[（(]([A-Z]{3})[)）]$/.exec(s);
  if (paren) {
    return { code: paren[2], name: paren[1].trim() };
  }
  const suffix = /^(.+?)\s+([A-Z]{3})$/.exec(s);
  if (suffix) {
    return { code: suffix[2], name: suffix[1].trim() };
  }
  return { code: '', name: s };
}

function passHeroTitle(item) {
  if (!item) return '';
  if (item.meta?.origin || item.meta?.destination) {
    const brand = [item.meta?.airline, item.meta?.number].filter(Boolean).join(' · ');
    if (brand) return brand;
  }
  return item.title || '';
}

function boardingGateOrTerminal(item) {
  const gate = String(item?.meta?.gate || '').trim();
  const term = String(item?.terminalBadge || '').trim();
  if (term && gate) return `${term} · ${gate}`;
  return gate || term || '--';
}

async function renderQrCanvas(canvasRef, payload, width) {
  await nextTick();
  if (!canvasRef.value || !payload) return;
  try {
    // QR's default black/white modules with generous quiet zone guarantee instant gate scanability.
    await QRCode.toCanvas(canvasRef.value, payload, {
      width,
      margin: 3,
      errorCorrectionLevel: 'M',
    });
  } catch {
    // Keep canvas empty if QR encoding fails for malformed input.
  }
}

watch(
  () => [activeTicket.value?.id, activeTicket.value?.qrPayload, modalQrCanvas.value],
  ([, payload, canvasEl]) => {
    if (payload && canvasEl) renderQrCanvas(modalQrCanvas, payload, 400);
  },
  { immediate: true },
);

function openPassModal(item) {
  activeModalId.value = item.id;
}

function closePassModal() {
  activeModalId.value = null;
}

function copyCode(key, value) {
  if (!value) return;
  try {
    navigator.clipboard?.writeText(String(value));
  } catch {
    // Clipboard unavailable in restricted contexts.
  }
  copiedField.value = key;
  if (copyTimer) clearTimeout(copyTimer);
  copyTimer = setTimeout(() => {
    copiedField.value = '';
  }, 1500);
}

function openCreateForm(prefill = null) {
  Object.assign(form, {
    id: `ticket-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    category: prefill?.category || 'train',
    title: prefill?.title || '',
    number: prefill?.number || '',
    origin: prefill?.origin || '',
    destination: prefill?.destination || '',
    venue: prefill?.venue || '',
    startTime: prefill?.startTime || '',
    endTime: prefill?.endTime || '',
    seat: prefill?.seat || '',
    coach: prefill?.coach || '',
    gate: prefill?.gate || '',
    passenger: prefill?.passenger || '',
    pickupCode: prefill?.pickupCode || '',
    bookingId: prefill?.bookingId || '',
    qrPayload: prefill?.qrPayload || '',
    mediaId: prefill?.mediaId || '',
  });
  showManualForm.value = true;
}

function showTicketNotice(message, tone = 'info', ttlMs = 6000) {
  ticketNotice.value = message;
  ticketNoticeTone.value = tone;
  if (noticeTimer) clearTimeout(noticeTimer);
  if (message && ttlMs > 0) {
    noticeTimer = setTimeout(() => {
      ticketNotice.value = '';
      noticeTimer = null;
    }, ttlMs);
  }
}

function openEditForm(item) {
  const toLocalInput = (ms, raw, hasClock) => {
    if (!hasClock) return '';
    if (raw && raw.includes(' ')) return raw.replace(' ', 'T').slice(0, 16);
    if (!ms) return '';
    const d = new Date(ms);
    return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  };
  Object.assign(form, {
    id: item.id,
    category: item.category || 'general',
    title: item.title || '',
    number: item.meta.number || '',
    origin: item.meta.origin || '',
    destination: item.meta.destination || '',
    venue: item.meta.venue || '',
    startTime: toLocalInput(item.startAtMs, item.meta.start_time, item.hasStartClock),
    endTime: toLocalInput(item.endAtMs, item.meta.end_time, item.hasEndClock),
    seat: item.meta.seat || '',
    coach: item.meta.coach || '',
    gate: item.meta.gate || '',
    passenger: item.meta.passenger || '',
    pickupCode: item.meta.pickup_code || '',
    bookingId: item.meta.booking_id || '',
    qrPayload: item.meta.qr_payload || '',
    mediaId: item.meta.media_id || '',
  });
  closePassModal();
  showManualForm.value = true;
}

function handleDeleteFromModal(item) {
  closePassModal();
  emit('delete-ticket', item);
}

function submitTicketForm() {
  const autoTitle =
    form.title.trim() ||
    (form.origin.trim() && form.destination.trim()
      ? `${form.origin.trim()} - ${form.destination.trim()}`
      : form.venue.trim() || form.number.trim());
  if (!autoTitle) return;

  const normalizeDt = v => (v ? v.replace('T', ' ') : '');
  const startStr = normalizeDt(form.startTime);
  const endStr = normalizeDt(form.endTime);
  const startAt = form.startTime ? parseLocalDateTimeMs(form.startTime) : 0;
  const endAt = form.endTime ? parseLocalDateTimeMs(form.endTime) : 0;

  const existing = tickets.value.find(item => item.id === form.id);
  const preservedDateOnly = !startStr && existing && !existing.hasStartClock
    ? (existing.meta.start_time || existing.meta.date || null)
    : null;
  const preservedExtra = existing
    ? {
        date: existing.meta.date || null,
        airline: existing.meta.airline || null,
        aircraft: existing.meta.aircraft || null,
        duration: existing.meta.duration || null,
        price: existing.meta.price || null,
        meal: existing.meta.meal || null,
        frequent_flyer: existing.meta.frequent_flyer || null,
        perks: existing.meta.perks || null,
        checkin_advice: existing.meta.checkin_advice || null,
        qr_payload: existing.meta.qr_payload || null,
      }
    : {};

  const summaryParts = [];
  if (form.number.trim()) summaryParts.push(form.number.trim());
  if (form.seat.trim()) summaryParts.push(`${t('ticketSeatLabel')}: ${form.seat.trim()}`);
  if (form.gate.trim()) summaryParts.push(`${t('ticketGateLabel')}: ${form.gate.trim()}`);

  emit('save-ticket', {
    id: form.id || `ticket-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    title: autoTitle,
    category: form.category || 'general',
    startAt: startAt > 0 ? startAt : null,
    endAt: endAt > 0 ? endAt : null,
    notesSummary: summaryParts.join(' · '),
    ticketMeta: {
      ...preservedExtra,
      category: form.category || 'general',
      date: startStr ? startStr.slice(0, 10) : preservedExtra.date || null,
      origin: form.origin.trim() || null,
      destination: form.destination.trim() || null,
      venue: form.venue.trim() || null,
      number: form.number.trim() || null,
      start_time: startStr || preservedDateOnly,
      end_time: endStr || null,
      seat: form.seat.trim() || null,
      coach: form.coach.trim() || null,
      gate: form.gate.trim() || null,
      passenger: form.passenger.trim() || null,
      pickup_code: form.pickupCode.trim() || null,
      booking_id: form.bookingId.trim() || null,
      qr_payload: form.qrPayload.trim() || preservedExtra.qr_payload || null,
      media_id: form.mediaId || null,
    },
  });
  showManualForm.value = false;
}

function handleTicketCodeScanned(raw) {
  scanModalOpen.value = false;
  const draft = buildTicketDraftFromScan(raw);
  if (!draft) {
    showTicketNotice(t('quickScanDecodeFailed'), 'error');
    return;
  }
  if (draft.autoSaveable && draft.payload) {
    const { payload, merged } = mergeScannedFlightTicket(tickets.value, draft.payload);
    emit('save-ticket', payload);
    showTicketNotice(
      t(merged ? 'ticketScanMergedBanner' : 'ticketScanSavedBanner', {
        title: payload.ticketMeta?.number || payload.title,
      }),
      'info',
      7000,
    );
    return;
  }
  openCreateForm(draft.formPrefill);
  showTicketNotice(t('ticketScanPrefilledBanner'), 'info', 7000);
}

async function triggerScanTicket() {
  fabSheetOpen.value = false;
  if (props.busy || props.recognizing || scanBusy.value) return;
  ticketNotice.value = '';
  const bridge = shell?.kernelBridge;
  if (typeof bridge?.scanCode === 'function') {
    scanBusy.value = true;
    try {
      const res = await bridge.scanCode();
      const raw = typeof res === 'string' ? res : res?.code;
      if (raw) handleTicketCodeScanned(raw);
      return;
    } catch (err) {
      const msg = String(err?.message || err || '');
      if (msg.includes('SCAN_CANCELLED')) return;
      if (msg.includes('SCAN_PERMISSION_DENIED')) {
        showTicketNotice(t('qrCameraDenied'), 'error');
        return;
      }
      if (msg.includes('SCAN_BUSY')) {
        showTicketNotice(t('qrCameraBusy'), 'error');
        return;
      }
      if (msg.includes('SCAN_UNAVAILABLE') || msg.includes('SCAN_LAUNCH_FAILED')) {
        showTicketNotice(t('qrCameraUnavailable'), 'error');
        return;
      }
      // SCAN_UNSUPPORTED / web runtime falls through to Web QR modal.
    } finally {
      scanBusy.value = false;
    }
  }
  scanModalOpen.value = true;
}

async function triggerCameraRecognize() {
  fabSheetOpen.value = false;
  if (props.busy || props.recognizing || cameraBusy.value) return;
  ticketNotice.value = '';
  const bridge = shell?.kernelBridge;
  if (typeof bridge?.takePhoto === 'function') {
    cameraBusy.value = true;
    let fallbackToHtmlCapture = false;
    try {
      const res = await bridge.takePhoto();
      const photo = normalizeCapturedPhotoPayload(res);
      if (!photo) {
        showTicketNotice(t('captureImageSaveFailed'), 'error');
        return;
      }
      emit('recognize-ticket-file', photo);
      return;
    } catch (err) {
      const msg = String(err?.message || err || '');
      if (msg.includes('CAMERA_CANCELLED')) return;
      if (msg.includes('CAMERA_PERMISSION_DENIED')) {
        showTicketNotice(t('cameraPermissionDenied'), 'error');
        return;
      }
      if (msg.includes('CAMERA_BUSY')) {
        showTicketNotice(t('cameraBusy'), 'error');
        return;
      }
      if (
        msg.includes('CAMERA_UNAVAILABLE') ||
        msg.includes('CAMERA_CAPTURE_FAILED') ||
        msg.includes('CAMERA_FILE_ERROR') ||
        msg.includes('CAMERA_ENCODE_FAILED') ||
        msg.includes('CAMERA_LAUNCH_FAILED')
      ) {
        showTicketNotice(t('cameraUnavailable'), 'error');
        return;
      }
      fallbackToHtmlCapture = true;
    } finally {
      cameraBusy.value = false;
    }
    if (fallbackToHtmlCapture) {
      cameraInputRef.value?.click();
    }
    return;
  }
  cameraInputRef.value?.click();
}

function triggerFileRecognize() {
  fabSheetOpen.value = false;
  fileInputRef.value?.click();
}

function triggerManualCreate() {
  fabSheetOpen.value = false;
  if (showManualForm.value) {
    showManualForm.value = false;
  } else {
    openCreateForm();
  }
}

function handleFileSelect(event) {
  const file = event.target?.files?.[0];
  if (event.target) event.target.value = '';
  if (!file) return;
  emit('recognize-ticket-file', file);
}

function handleKeydown(event) {
  if (event.key !== 'Escape') return;
  if (fabSheetOpen.value) {
    fabSheetOpen.value = false;
    return;
  }
  if (activeModalId.value) {
    closePassModal();
  }
}

onMounted(() => {
  window.addEventListener('keydown', handleKeydown);
});

onUnmounted(() => {
  window.removeEventListener('keydown', handleKeydown);
  if (copyTimer) clearTimeout(copyTimer);
  if (noticeTimer) clearTimeout(noticeTimer);
});
</script>

<template>
  <div class="ticket-wallet-panel">
    <input
      ref="fileInputRef"
      type="file"
      class="capture-file-input"
      accept="image/png,image/jpeg,image/webp"
      @change="handleFileSelect"
    />
    <input
      ref="cameraInputRef"
      type="file"
      class="capture-file-input"
      accept="image/png,image/jpeg,image/webp"
      capture="environment"
      @change="handleFileSelect"
    />

    <div v-if="recognizing" class="ticket-recognizing-banner" role="status" aria-live="polite">
      <span class="ticket-recognizing-dot" aria-hidden="true"></span>
      <span>{{ t('ticketRecognizingBtn') }}</span>
    </div>

    <div
      v-if="ticketNotice"
      class="ticket-feedback-banner"
      :class="{ 'is-error': ticketNoticeTone === 'error' }"
      role="status"
      aria-live="polite"
    >
      <span>{{ ticketNotice }}</span>
      <button type="button" class="ticket-feedback-close" :aria-label="t('close')" @click="ticketNotice = ''">
        ×
      </button>
    </div>

    <div class="ticket-wallet-toolbar hub-card">
      <div class="toolbar-primary-actions">
        <button
          type="button"
          class="primary-action-btn"
          :disabled="busy || recognizing || scanBusy"
          @click="triggerScanTicket()"
        >
          <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3" />
            <line x1="6" y1="12" x2="18" y2="12" />
          </svg>
          <span>{{ t('ticketScanQrBtn') }}</span>
        </button>
        <button
          type="button"
          class="mini-ghost-btn"
          :disabled="busy || recognizing || cameraBusy"
          @click="triggerCameraRecognize()"
        >
          {{ t('ticketCameraRecognizeBtn') }}
        </button>
        <button
          type="button"
          class="mini-ghost-btn"
          :disabled="busy || recognizing"
          @click="triggerFileRecognize()"
        >
          {{ t(recognizing ? 'ticketRecognizingBtn' : 'ticketGalleryRecognizeBtn') }}
        </button>
        <button
          type="button"
          class="mini-ghost-btn"
          :disabled="busy || recognizing"
          @click="triggerManualCreate()"
        >
          + {{ t('ticketManualCreateBtn') }}
        </button>
      </div>

      <div v-if="tickets.length > 1" class="layout-switch-group" role="group">
        <button
          type="button"
          class="layout-switch-btn"
          :class="{ active: desktopLayout === 'grid' }"
          @click="desktopLayout = 'grid'"
        >
          {{ t('ticketLayoutGrid') }}
        </button>
        <button
          type="button"
          class="layout-switch-btn"
          :class="{ active: desktopLayout === 'stack' }"
          @click="desktopLayout = 'stack'"
        >
          {{ t('ticketLayoutStack') }}
        </button>
      </div>
    </div>

    <form
      v-if="showManualForm"
      class="ticket-manual-form hub-card"
      @submit.prevent="submitTicketForm"
    >
      <div class="ticket-form-grid">
        <CustomSelect
          v-model="form.category"
          :options="categoryOptions"
          class="ticket-category-select"
        />
        <input
          v-model="form.title"
          type="text"
          :placeholder="t('ticketTitlePlaceholder')"
          required
        />
        <input
          v-model="form.number"
          type="text"
          :placeholder="t('ticketNumberLabel')"
        />
        <input
          v-model="form.origin"
          type="text"
          :placeholder="t('ticketOriginLabel')"
        />
        <input
          v-model="form.destination"
          type="text"
          :placeholder="t('ticketDestinationLabel')"
        />
        <input
          v-model="form.venue"
          type="text"
          :placeholder="t('ticketVenueLabel')"
        />
        <input
          v-model="form.startTime"
          type="datetime-local"
          :aria-label="t('ticketStartTimeLabel')"
        />
        <input
          v-model="form.endTime"
          type="datetime-local"
          :aria-label="t('ticketEndTimeLabel')"
        />
        <input
          v-model="form.seat"
          type="text"
          :placeholder="t('ticketSeatLabel')"
        />
        <input
          v-model="form.coach"
          type="text"
          :placeholder="t('ticketCoachLabel')"
        />
        <input
          v-model="form.gate"
          type="text"
          :placeholder="t('ticketGateLabel')"
        />
        <input
          v-model="form.passenger"
          type="text"
          :placeholder="t('ticketPassengerLabel')"
        />
        <input
          v-model="form.pickupCode"
          type="text"
          :placeholder="t('ticketPickupCodeLabel')"
        />
        <input
          v-model="form.bookingId"
          type="text"
          :placeholder="t('ticketBookingIdLabel')"
        />
        <input
          v-model="form.qrPayload"
          type="text"
          :placeholder="t('ticketQrPayloadLabel')"
        />
      </div>
      <div class="ticket-form-actions">
        <button type="button" class="mini-ghost-btn" @click="showManualForm = false">
          {{ t('scheduleClose') }}
        </button>
        <button type="submit" class="primary-action-btn" :disabled="busy">
          {{ t('ticketSaveBtn') }}
        </button>
      </div>
    </form>

    <div v-if="!tickets.length" class="view-empty-card hub-card">
      <p>{{ t('ticketEmptyHint') }}</p>
    </div>

    <div v-else class="ticket-groups-container">
      <section
        v-for="group in [
          { key: 'upcoming', label: t('ticketGroupUpcoming'), list: walletGroups.upcoming, expired: false },
          { key: 'undated', label: t('ticketGroupUndated'), list: walletGroups.undated, expired: false },
          { key: 'expired', label: t('ticketGroupExpired'), list: walletGroups.expired, expired: true },
        ].filter(g => g.list.length > 0)"
        :key="group.key"
        class="ticket-group-section"
      >
        <button
          v-if="group.expired"
          type="button"
          class="ticket-archive-toggle"
          :aria-expanded="archiveExpanded"
          @click="archiveExpanded = !archiveExpanded"
        >
          <span class="ticket-archive-toggle-left">
            <strong>{{ group.label }}</strong>
            <span class="subtab-count">{{ group.list.length }}</span>
          </span>
          <span class="ticket-archive-toggle-right">
            <span>{{ t(archiveExpanded ? 'ticketArchiveCollapse' : 'ticketArchiveExpand') }}</span>
            <svg
              class="ticket-archive-chevron"
              :class="{ expanded: archiveExpanded }"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path d="m6 9 6 6 6-6" />
            </svg>
          </span>
        </button>
        <header v-else class="ticket-group-header">
          <strong>{{ group.label }}</strong>
          <span class="subtab-count">{{ group.list.length }}</span>
        </header>

        <div v-if="group.expired && archiveExpanded" class="ticket-archive-list">
          <button
            v-for="item in group.list"
            :key="item.id"
            type="button"
            class="ticket-archive-row"
            @click="openPassModal(item)"
          >
            <span class="ticket-archive-icon" aria-hidden="true">
              <svg v-if="normalizeCategory(item.category) === 'flight'" viewBox="0 0 24 24" class="pass-svg-fill">
                <path d="M12 2c.55 0 1 .45 1 1v7l7.5 4v2L13 14v5l2 1.5V22l-3-1-3 1v-1.5l2-1.5v-5l-7.5 2v-2L11 10V3c0-.55.45-1 1-1Z" />
              </svg>
              <svg v-else-if="normalizeCategory(item.category) === 'train'" viewBox="0 0 24 24" class="pass-svg-stroke">
                <rect x="5" y="3" width="14" height="16" rx="3" />
                <path d="M5 10h14M8 22l2-3m6 0 2 3M9 6h1m4 0h1" />
              </svg>
              <svg v-else-if="normalizeCategory(item.category) === 'movie'" viewBox="0 0 24 24" class="pass-svg-stroke">
                <rect x="3" y="5" width="18" height="15" rx="2" />
                <path d="M3 10h18M8 5l3 5m3-5 3 5" />
              </svg>
              <svg v-else viewBox="0 0 24 24" class="pass-svg-stroke">
                <path d="M4 7a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3a2 2 0 0 0 0 4v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-3a2 2 0 0 0 0-4V7z" />
              </svg>
            </span>
            <span class="ticket-archive-main">
              <strong class="ticket-archive-title">{{ item.title }}</strong>
              <small class="ticket-archive-sub">
                {{ [formatDateOnly(item.startAtMs, item.meta.start_time), item.meta.number, item.meta.seat ? `${t('ticketSeatLabel')} ${item.meta.seat}` : ''].filter(Boolean).join(' · ') }}
              </small>
            </span>
            <svg class="ticket-archive-arrow" viewBox="0 0 24 24" aria-hidden="true">
              <path d="m9 6 6 6-6 6" />
            </svg>
          </button>
        </div>

        <div
          v-else-if="!group.expired"
          class="ticket-cards-grid"
          :class="{ 'is-stack-mode': desktopLayout === 'stack' }"
        >
          <button
            v-for="(item, idx) in group.list"
            :key="item.id"
            type="button"
            class="boarding-pass-card"
            :class="[normalizeCategory(item.category), { expired: group.expired }]"
            :style="{ zIndex: idx + 1 }"
            @click="openPassModal(item)"
          >
            <div class="pass-upper">
              <div class="pass-head">
                <div class="pass-head-row1">
                  <div class="pass-id-group">
                    <span class="pass-icon-badge" :class="normalizeCategory(item.category)" aria-hidden="true">
                      <svg v-if="normalizeCategory(item.category) === 'flight'" viewBox="0 0 24 24" class="pass-svg-fill">
                        <path d="M12 2c.55 0 1 .45 1 1v7l7.5 4v2L13 14v5l2 1.5V22l-3-1-3 1v-1.5l2-1.5v-5l-7.5 2v-2L11 10V3c0-.55.45-1 1-1Z" />
                      </svg>
                      <svg v-else-if="normalizeCategory(item.category) === 'train'" viewBox="0 0 24 24" class="pass-svg-stroke">
                        <rect x="5" y="3" width="14" height="16" rx="3" />
                        <path d="M5 10h14M8 22l2-3m6 0 2 3M9 6h1m4 0h1" />
                      </svg>
                      <svg v-else-if="normalizeCategory(item.category) === 'movie'" viewBox="0 0 24 24" class="pass-svg-stroke">
                        <rect x="3" y="5" width="18" height="15" rx="2" />
                        <path d="M3 10h18M8 5l3 5m3-5 3 5" />
                      </svg>
                      <svg v-else-if="normalizeCategory(item.category) === 'exhibition'" viewBox="0 0 24 24" class="pass-svg-stroke">
                        <path d="M3 9l9-5 9 5M4 10h16M6 10v9m4-9v9m4-9v9m4-9v9M3 20h18" />
                      </svg>
                      <svg v-else viewBox="0 0 24 24" class="pass-svg-stroke">
                        <path d="M4 7a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3a2 2 0 0 0 0 4v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-3a2 2 0 0 0 0-4V7z" />
                        <path d="M13 5v2m0 4v2m0 4v2" />
                      </svg>
                    </span>
                    <strong class="pass-title" :title="item.title">{{ item.title }}</strong>
                  </div>
                  <span class="pass-date">{{ formatDateOnly(item.startAtMs, item.meta.start_time) }}</span>
                </div>
                <div class="pass-head-row2">
                  <span class="pass-sub">{{ passSubText(item) }}</span>
                  <span
                    class="pass-status-tag"
                    :class="{
                      'is-expired': group.expired,
                      'is-undated': !group.expired && !item.startAtMs,
                    }"
                  >
                    <span class="pass-status-dot" aria-hidden="true"></span>
                    <span>{{ formatStatusChip(item, group.expired) }}</span>
                  </span>
                </div>
              </div>

              <div class="pass-body">
                <template v-if="item.meta.origin || item.meta.destination">
                  <div class="pass-stations-row">
                    <span class="pass-station-name">{{ item.meta.origin || '--' }}</span>
                    <span class="pass-station-name align-end">{{ item.meta.destination || '--' }}</span>
                  </div>
                  <div class="pass-times-row">
                    <strong class="pass-clock" :class="{ 'is-empty': !item.hasStartClock }">
                      {{ formatClockOnly(item.startAtMs, item.meta.start_time, item.hasStartClock) }}
                    </strong>
                    <div class="pass-track">
                      <span class="pass-track-dot"></span>
                      <span class="pass-track-line"></span>
                      <span v-if="item.meta.duration || item.meta.number" class="pass-track-pill">
                        {{ [item.meta.number, item.meta.duration].filter(Boolean).join(' · ') }}
                      </span>
                      <span class="pass-track-line"></span>
                      <span class="pass-track-dot"></span>
                    </div>
                    <strong class="pass-clock" :class="{ 'is-empty': !item.hasEndClock }">
                      {{ formatClockOnly(item.endAtMs, item.meta.end_time, item.hasEndClock) }}
                    </strong>
                  </div>
                </template>

                <div v-else-if="item.meta.venue" class="pass-venue-row">
                  <span class="pass-venue-name">{{ item.meta.venue }}</span>
                  <span v-if="item.startAtMs || item.meta.start_time" class="pass-venue-time">
                    {{ formatTicketTime(item.startAtMs, item.meta.start_time) }}
                  </span>
                </div>
              </div>
            </div>

            <div class="pass-bay">
              <div class="pass-meta-strip">
                <span v-if="item.terminalBadge" class="pass-terminal-pill">{{ item.terminalBadge }}</span>
                <span v-if="item.meta.seat">
                  {{ t('ticketSeatLabel') }} <strong>{{ item.meta.seat }}</strong>
                </span>
                <span v-if="item.meta.passenger">
                  <strong>{{ item.meta.passenger }}</strong>
                </span>
                <span v-if="item.meta.coach">
                  {{ item.meta.coach }}
                </span>
                <span v-if="item.meta.price">
                  <strong>{{ item.meta.price }}</strong>
                </span>
              </div>
              <span class="pass-bay-cue">
                <svg v-if="item.qrPayload || item.meta.media_id" class="pass-qr-mini-icon" viewBox="0 0 24 24" aria-hidden="true">
                  <rect x="3" y="3" width="7" height="7" rx="1" />
                  <rect x="14" y="3" width="7" height="7" rx="1" />
                  <rect x="3" y="14" width="7" height="7" rx="1" />
                  <path d="M14 14h3v3h-3zM19 14h2v2h-2zM14 19h2v2h-2zM18 18h3v3h-3z" />
                </svg>
                <span>{{ t(item.qrPayload ? 'ticketBayQrHint' : 'ticketBayDetailHint') }}</span>
              </span>
            </div>
          </button>
        </div>
      </section>
    </div>

    <!-- Mobile Thumb-Zone FAB & Action Bottom Sheet -->
    <button
      type="button"
      class="mobile-view-fab ticket-mobile-fab"
      :disabled="busy || recognizing"
      :aria-label="t('ticketFabAddAria')"
      :title="t('ticketFabAddAria')"
      @click="fabSheetOpen = true"
    >
      <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true">
        <path d="M12 5v14M5 12h14" />
      </svg>
    </button>

    <Teleport to="body">
      <div
        v-if="fabSheetOpen"
        class="ticket-action-sheet-backdrop"
        role="dialog"
        aria-modal="true"
        :aria-label="t('ticketSheetTitle')"
        @click.self="fabSheetOpen = false"
      >
        <div class="ticket-action-sheet">
          <div class="ticket-sheet-handle" aria-hidden="true"></div>
          <div class="ticket-sheet-head">
            <strong>{{ t('ticketSheetTitle') }}</strong>
            <button type="button" class="ticket-sheet-close" @click="fabSheetOpen = false">
              {{ t('close') }}
            </button>
          </div>
          <div class="ticket-sheet-actions">
            <button
              type="button"
              class="ticket-sheet-row primary"
              :disabled="busy || recognizing || scanBusy"
              @click="triggerScanTicket()"
            >
              <span class="ticket-sheet-icon accent" aria-hidden="true">
                <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3" />
                  <line x1="6" y1="12" x2="18" y2="12" />
                </svg>
              </span>
              <span class="ticket-sheet-copy">
                <strong>{{ t('ticketScanQrBtn') }}</strong>
                <small>{{ t('ticketScanQrDesc') }}</small>
              </span>
            </button>
            <button
              type="button"
              class="ticket-sheet-row"
              :disabled="busy || recognizing || cameraBusy"
              @click="triggerCameraRecognize()"
            >
              <span class="ticket-sheet-icon" aria-hidden="true">
                <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M4 6h4l2-3h4l2 3h4v15H4z" />
                  <circle cx="12" cy="13" r="4" />
                </svg>
              </span>
              <span class="ticket-sheet-copy">
                <strong>{{ t('ticketCameraRecognizeBtn') }}</strong>
                <small>{{ t('ticketCameraRecognizeDesc') }}</small>
              </span>
            </button>
            <button
              type="button"
              class="ticket-sheet-row"
              :disabled="busy || recognizing"
              @click="triggerFileRecognize()"
            >
              <span class="ticket-sheet-icon" aria-hidden="true">
                <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                  <rect x="3" y="3" width="18" height="18" rx="2" />
                  <path d="m3 17 6-6 4 4 3-3 5 5" />
                  <circle cx="16" cy="7" r="1" />
                </svg>
              </span>
              <span class="ticket-sheet-copy">
                <strong>{{ t(recognizing ? 'ticketRecognizingBtn' : 'ticketGalleryRecognizeBtn') }}</strong>
                <small>{{ t('ticketGalleryRecognizeDesc') }}</small>
              </span>
            </button>
            <button
              type="button"
              class="ticket-sheet-row"
              :disabled="busy || recognizing"
              @click="triggerManualCreate()"
            >
              <span class="ticket-sheet-icon" aria-hidden="true">
                <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                  <path d="M12 5v14M5 12h14" />
                </svg>
              </span>
              <span class="ticket-sheet-copy">
                <strong>{{ t('ticketManualCreateBtn') }}</strong>
                <small>{{ t('ticketManualCreateDesc') }}</small>
              </span>
            </button>
          </div>
        </div>
      </div>
    </Teleport>

    <Teleport to="body">
      <QrScanModal
        v-if="scanModalOpen"
        mode="ticket"
        :auto-start="true"
        @detected="handleTicketCodeScanned"
        @close="scanModalOpen = false"
      />
    </Teleport>

    <!-- Boarding Pass Detail Modal -->
    <Teleport to="body">
      <div
        v-if="activeTicket"
        class="pass-modal-backdrop"
        role="dialog"
        aria-modal="true"
        :aria-label="activeTicket.title"
        @click.self="closePassModal"
      >
        <div class="pass-modal-shell">
          <div
            class="pass-modal-card"
            :class="[normalizeCategory(activeTicket.category), { expired: activeTicketExpired }]"
          >
            <!-- Zone 1: Upper Journey Surface -->
            <div class="modal-upper">
              <div class="modal-head">
                <div class="modal-head-left">
                  <span class="pass-icon-badge modal-badge" :class="normalizeCategory(activeTicket.category)" aria-hidden="true">
                    <svg v-if="normalizeCategory(activeTicket.category) === 'flight'" viewBox="0 0 24 24" class="pass-svg-fill">
                      <path d="M12 2c.55 0 1 .45 1 1v7l7.5 4v2L13 14v5l2 1.5V22l-3-1-3 1v-1.5l2-1.5v-5l-7.5 2v-2L11 10V3c0-.55.45-1 1-1Z" />
                    </svg>
                    <svg v-else-if="normalizeCategory(activeTicket.category) === 'train'" viewBox="0 0 24 24" class="pass-svg-stroke">
                      <rect x="5" y="3" width="14" height="16" rx="3" />
                      <path d="M5 10h14M8 22l2-3m6 0 2 3M9 6h1m4 0h1" />
                    </svg>
                    <svg v-else-if="normalizeCategory(activeTicket.category) === 'movie'" viewBox="0 0 24 24" class="pass-svg-stroke">
                      <rect x="3" y="5" width="18" height="15" rx="2" />
                      <path d="M3 10h18M8 5l3 5m3-5 3 5" />
                    </svg>
                    <svg v-else-if="normalizeCategory(activeTicket.category) === 'exhibition'" viewBox="0 0 24 24" class="pass-svg-stroke">
                      <path d="M3 9l9-5 9 5M4 10h16M6 10v9m4-9v9m4-9v9m4-9v9M3 20h18" />
                    </svg>
                    <svg v-else viewBox="0 0 24 24" class="pass-svg-stroke">
                      <path d="M4 7a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v3a2 2 0 0 0 0 4v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-3a2 2 0 0 0 0-4V7z" />
                      <path d="M13 5v2m0 4v2m0 4v2" />
                    </svg>
                  </span>
                  <div class="modal-head-text">
                    <h3 class="modal-title">{{ passHeroTitle(activeTicket) }}</h3>
                    <p v-if="activeTicket.meta.aircraft || activeTicket.meta.coach" class="modal-sub">
                      {{ [activeTicket.meta.aircraft, activeTicket.meta.coach].filter(Boolean).join(' · ') }}
                    </p>
                  </div>
                </div>
                <div class="modal-head-right">
                  <div class="pass-date">{{ formatDateOnly(activeTicket.startAtMs, activeTicket.meta.start_time) }}</div>
                  <span
                    class="pass-status-tag"
                    :class="{
                      'is-expired': activeTicketExpired,
                      'is-undated': !activeTicketExpired && !activeTicket.startAtMs,
                    }"
                  >
                    <span class="pass-status-dot" aria-hidden="true"></span>
                    <span>{{ formatStatusChip(activeTicket, activeTicketExpired) }}</span>
                  </span>
                </div>
              </div>

              <div v-if="activeTicket.meta.origin || activeTicket.meta.destination" class="modal-route">
                <div
                  v-if="splitStationCode(activeTicket.meta.origin).code || splitStationCode(activeTicket.meta.destination).code"
                  class="wallet-iata-row"
                >
                  <div class="wallet-iata-col">
                    <strong class="wallet-iata-code">{{ splitStationCode(activeTicket.meta.origin).code || '--' }}</strong>
                    <span class="wallet-iata-name">{{ splitStationCode(activeTicket.meta.origin).name }}</span>
                  </div>
                  <div class="wallet-iata-mid">
                    <span v-if="activeTicket.meta.duration" class="wallet-duration-tag">{{ activeTicket.meta.duration }}</span>
                    <div class="wallet-arc">
                      <span class="pass-track-dot"></span>
                      <span class="pass-track-line"></span>
                      <svg viewBox="0 0 24 24" class="wallet-plane-icon" aria-hidden="true">
                        <path d="M21 16v-2l-8-5V3.5a1.5 1.5 0 0 0-3 0V9l-8 5v2l8-2.5V19l-2 1.5V22l3.5-1 3.5 1v-1.5L13 19v-5.5l8 2.5Z" />
                      </svg>
                      <span class="pass-track-line"></span>
                      <span class="pass-track-dot"></span>
                    </div>
                  </div>
                  <div class="wallet-iata-col align-end">
                    <strong class="wallet-iata-code">{{ splitStationCode(activeTicket.meta.destination).code || '--' }}</strong>
                    <span class="wallet-iata-name">{{ splitStationCode(activeTicket.meta.destination).name }}</span>
                  </div>
                </div>
                <div v-else class="pass-stations-row">
                  <span class="pass-station-name">{{ activeTicket.meta.origin || '--' }}</span>
                  <span class="pass-station-name align-end">{{ activeTicket.meta.destination || '--' }}</span>
                </div>
                <div class="pass-times-row modal-times-row">
                  <strong class="pass-clock modal-clock" :class="{ 'is-empty': !activeTicket.hasStartClock }">
                    {{ formatClockOnly(activeTicket.startAtMs, activeTicket.meta.start_time, activeTicket.hasStartClock) }}
                  </strong>
                  <div
                    v-if="!(splitStationCode(activeTicket.meta.origin).code || splitStationCode(activeTicket.meta.destination).code)"
                    class="pass-track"
                  >
                    <span class="pass-track-dot"></span>
                    <span class="pass-track-line"></span>
                    <span v-if="activeTicket.meta.duration || activeTicket.meta.number" class="pass-track-pill">
                      {{ [activeTicket.meta.number, activeTicket.meta.duration].filter(Boolean).join(' · ') }}
                    </span>
                    <span class="pass-track-line"></span>
                    <span class="pass-track-dot"></span>
                  </div>
                  <strong class="pass-clock modal-clock" :class="{ 'is-empty': !activeTicket.hasEndClock }">
                    {{ formatClockOnly(activeTicket.endAtMs, activeTicket.meta.end_time, activeTicket.hasEndClock) }}
                  </strong>
                </div>
              </div>

              <div v-else-if="activeTicket.meta.venue" class="modal-venue-block">
                <strong class="pass-venue-name">{{ activeTicket.meta.venue }}</strong>
                <span v-if="activeTicket.startAtMs || activeTicket.meta.start_time" class="pass-venue-time">
                  {{ formatTicketTime(activeTicket.startAtMs, activeTicket.meta.start_time) }}
                </span>
              </div>

              <div class="modal-meta-grid">
                <div class="modal-meta-cell">
                  <small>{{ t('ticketPassengerLabel') }}</small>
                  <strong>{{ activeTicket.meta.passenger || '--' }}</strong>
                </div>
                <div class="modal-meta-cell">
                  <small>{{ t('ticketTerminalGateShort') }}</small>
                  <strong>{{ boardingGateOrTerminal(activeTicket) }}</strong>
                </div>
                <div class="modal-meta-cell align-end">
                  <small>{{ t('ticketSeatLabel') }}</small>
                  <strong>{{ activeTicket.meta.seat || '--' }}</strong>
                </div>
                <div class="modal-meta-cell align-end">
                  <small>{{ t('ticketCoachShort') }}</small>
                  <strong>{{ activeTicket.meta.coach || '--' }}</strong>
                </div>
              </div>
            </div>

            <!-- Perforated Wallet Tear-Line -->
            <div class="wallet-tear-divider" aria-hidden="true">
              <span class="wallet-notch left"></span>
              <span class="wallet-tear-line"></span>
              <span class="wallet-notch right"></span>
            </div>

            <!-- Zone 2: Directly Scannable Centered QR Stage (Apple / Google Wallet Style, Zero Extra Click) -->
            <div class="wallet-qr-stage">
              <div v-if="activeTicket.qrPayload" class="wallet-qr-box">
                <canvas ref="modalQrCanvas" class="wallet-qr-canvas" />
              </div>
              <button
                v-else
                type="button"
                class="wallet-qr-box is-placeholder"
                @click="openEditForm(activeTicket)"
              >
                <svg class="modal-qr-empty-svg" viewBox="0 0 24 24" aria-hidden="true">
                  <rect x="3" y="3" width="7" height="7" rx="1" />
                  <rect x="14" y="3" width="7" height="7" rx="1" />
                  <rect x="3" y="14" width="7" height="7" rx="1" />
                  <path d="M14 14h3v3h-3zM19 14h2v2h-2zM14 19h2v2h-2zM18 18h3v3h-3z" />
                </svg>
                <span class="modal-qr-empty-cta">{{ t('ticketQrEmptyAction') }}</span>
              </button>

              <div v-if="activeTicket.meta.booking_id || activeTicket.meta.pickup_code" class="wallet-code-row">
                <span class="wallet-code-mono">{{ activeTicket.meta.booking_id || activeTicket.meta.pickup_code }}</span>
                <button
                  type="button"
                  class="copy-inline-btn"
                  @click.stop="copyCode('hero-ref', activeTicket.meta.booking_id || activeTicket.meta.pickup_code)"
                >
                  {{ t(copiedField === 'hero-ref' ? 'ticketCopiedBtn' : 'ticketCopyBtn') }}
                </button>
              </div>
              <div class="wallet-qr-caption">
                {{ bayHeadline(activeTicket, activeTicketExpired) }}
              </div>
            </div>

            <!-- Zone 3: Collapsible Secondary Details & Actions (Keeps Main Pass Pure & Single-Screen) -->
            <details class="modal-more-details">
              <summary class="modal-more-summary">
                <span>{{ t('ticketMoreDetailsToggle') }}</span>
                <svg class="modal-more-chevron" viewBox="0 0 24 24" aria-hidden="true">
                  <path d="m6 9 6 6 6-6" />
                </svg>
              </summary>

              <div v-if="activeTicket.extraDetails.length" class="modal-ledger">
                <div v-for="row in activeTicket.extraDetails" :key="row.key" class="modal-ledger-row">
                  <span class="modal-ledger-label">{{ t(row.key) }}</span>
                  <span class="modal-ledger-val" :class="{ 'is-mono': row.mono }">
                    <span>{{ row.value }}</span>
                    <button
                      v-if="row.copyable"
                      type="button"
                      class="copy-inline-btn"
                      @click.stop="copyCode(row.key, row.value)"
                    >
                      {{ t(copiedField === row.key ? 'ticketCopiedBtn' : 'ticketCopyBtn') }}
                    </button>
                  </span>
                </div>
              </div>

              <div v-if="activeTicket.meta.media_id" class="modal-photo-section">
                <span class="modal-photo-label">{{ t('ticketOriginalPhotoLabel') }}</span>
                <CaptureImage :media-id="activeTicket.meta.media_id" />
              </div>

              <div class="modal-footer-actions">
                <button type="button" class="mini-ghost-btn" @click="openEditForm(activeTicket)">
                  {{ t('ticketEditBtn') }}
                </button>
                <button
                  type="button"
                  class="mini-ghost-btn danger-ghost-btn"
                  @click="handleDeleteFromModal(activeTicket)"
                >
                  {{ t('ticketDeleteBtn') }}
                </button>
              </div>
            </details>
          </div>

          <button type="button" class="modal-close-pill" @click="closePassModal">
            {{ t('ticketModalCloseBtn') }}
          </button>
        </div>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.ticket-wallet-panel {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-width: 0;
  max-width: 100%;
  box-sizing: border-box;
}
.ticket-recognizing-banner {
  display: none;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  border-radius: 12px;
  background: var(--accent-soft);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 30%, var(--line));
  color: var(--accent-primary);
  font-size: var(--text-xs);
  font-weight: 600;
}
.ticket-recognizing-dot {
  width: 7px;
  height: 7px;
  border-radius: 999px;
  background: var(--accent-primary);
  flex: none;
}
.ticket-feedback-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
  border-radius: 12px;
  background: var(--accent-soft);
  border: 1px solid color-mix(in srgb, var(--accent-primary) 30%, var(--line));
  color: var(--text-primary);
  font-size: var(--text-xs);
  font-weight: 500;
}
.ticket-feedback-banner.is-error {
  background: var(--error-soft);
  border-color: color-mix(in srgb, var(--color-error) 34%, var(--line));
  color: var(--error-text);
}
.ticket-feedback-close {
  border: 0;
  background: transparent;
  color: inherit;
  font-size: 1rem;
  line-height: 1;
  padding: 0 4px;
  cursor: pointer;
}
.ticket-wallet-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 14px;
}
.toolbar-primary-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}
.layout-switch-group {
  display: inline-flex;
  background: var(--bg-track, var(--bg-secondary));
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  padding: 2px;
  gap: 2px;
}
.layout-switch-btn {
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--text-xs);
  font-weight: 600;
  padding: 4px 10px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background 0.15s ease, color 0.15s ease;
}
.layout-switch-btn.active {
  background: var(--bg-pill-active, var(--bg-primary));
  color: var(--text-primary);
  box-shadow: var(--shadow-sm);
}
.ticket-manual-form {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 14px;
}
.ticket-form-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
  gap: 8px;
}
.ticket-form-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.ticket-groups-container {
  display: flex;
  flex-direction: column;
  gap: 18px;
  min-width: 0;
  max-width: 100%;
}
.ticket-group-section {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
  max-width: 100%;
}
.ticket-group-header {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-secondary);
  padding: 0 2px;
}

/* ── Collapsible Archive Toggle & Inset Grouped List ── */
.ticket-archive-toggle {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 12px 14px;
  border-radius: 14px;
  border: 1px solid var(--line);
  background: var(--bg-primary);
  box-shadow: var(--shadow);
  color: var(--text-secondary);
  font: inherit;
  cursor: pointer;
  transition: border-color 0.15s ease, background 0.15s ease;
}
.ticket-archive-toggle:hover {
  border-color: color-mix(in srgb, var(--text-primary) 18%, var(--line));
}
.ticket-archive-toggle-left {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: var(--text-sm);
  color: var(--text-primary);
}
.ticket-archive-toggle-right {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text-secondary);
  flex: none;
}
.ticket-archive-chevron {
  width: 15px;
  height: 15px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
  transition: transform 0.18s ease;
}
.ticket-archive-chevron.expanded {
  transform: rotate(180deg);
}
.ticket-archive-list {
  display: flex;
  flex-direction: column;
  border-radius: 14px;
  border: 1px solid var(--line);
  background: var(--bg-primary);
  box-shadow: var(--shadow);
  overflow: hidden;
  min-width: 0;
  max-width: 100%;
}
.ticket-archive-row {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 11px;
  padding: 12px 14px;
  border: 0;
  border-bottom: 1px solid var(--line);
  background: transparent;
  color: inherit;
  text-align: left;
  font: inherit;
  cursor: pointer;
  min-width: 0;
}
.ticket-archive-row:last-child {
  border-bottom: 0;
}
.ticket-archive-row:hover {
  background: var(--bg-subtle);
}
.ticket-archive-icon {
  width: 30px;
  height: 30px;
  border-radius: 8px;
  background: var(--bg-secondary);
  color: var(--text-tertiary);
  display: grid;
  place-items: center;
  flex: none;
}
.ticket-archive-icon svg {
  width: 15px;
  height: 15px;
}
.ticket-archive-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.ticket-archive-title {
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.ticket-archive-sub {
  font-size: var(--text-xs);
  color: var(--text-tertiary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.ticket-archive-arrow {
  width: 15px;
  height: 15px;
  fill: none;
  stroke: var(--text-tertiary);
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
  flex: none;
}

/* ── Desktop Grid & Optional Apple Wallet Stack ── */
.ticket-cards-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(320px, 100%), 1fr));
  gap: 14px;
  min-width: 0;
  max-width: 100%;
}
.ticket-cards-grid.is-stack-mode {
  display: flex;
  flex-direction: column;
  gap: 0;
  max-width: 420px;
}
.ticket-cards-grid.is-stack-mode > .boarding-pass-card:not(:first-child) {
  margin-top: -138px;
}
.ticket-cards-grid.is-stack-mode > .boarding-pass-card:hover {
  transform: translateY(-6px);
  z-index: 40 !important;
}

/* Mobile Action Sheet */
.ticket-action-sheet-backdrop {
  position: fixed;
  inset: 0;
  z-index: 96;
  display: flex;
  align-items: flex-end;
  justify-content: center;
  background: color-mix(in srgb, var(--bg-root) 62%, transparent);
  backdrop-filter: blur(8px);
  -webkit-backdrop-filter: blur(8px);
}
.ticket-action-sheet {
  width: min(460px, 100%);
  max-height: 82dvh;
  overflow-y: auto;
  border-radius: 1.25rem 1.25rem 0 0;
  border-top: 1px solid var(--line);
  background: var(--bg-primary);
  box-shadow: var(--shadow-lg);
  padding: 0.65rem 1rem calc(1.1rem + env(safe-area-inset-bottom, 0px));
  display: flex;
  flex-direction: column;
  gap: 0.75rem;
}
.ticket-sheet-handle {
  width: 2.5rem;
  height: 0.25rem;
  border-radius: 999px;
  background: color-mix(in srgb, var(--text-secondary) 35%, transparent);
  margin: 0 auto;
}
.ticket-sheet-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 0.75rem;
}
.ticket-sheet-head strong {
  font-size: var(--text-md);
  color: var(--text-primary);
}
.ticket-sheet-close {
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font: inherit;
  font-size: var(--text-xs);
  font-weight: 600;
  padding: 0.25rem 0.45rem;
  cursor: pointer;
}
.ticket-sheet-actions {
  display: flex;
  flex-direction: column;
  border-radius: 0.9rem;
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  overflow: hidden;
}
.ticket-sheet-row {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 0.8rem;
  padding: 0.85rem 0.95rem;
  border: 0;
  border-bottom: 1px solid var(--line);
  background: transparent;
  color: var(--text-primary);
  text-align: left;
  font: inherit;
  cursor: pointer;
}
.ticket-sheet-row:last-child {
  border-bottom: 0;
}
.ticket-sheet-icon {
  width: 2.3rem;
  height: 2.3rem;
  border-radius: 0.7rem;
  background: var(--bg-primary);
  border: 1px solid var(--line);
  color: var(--text-secondary);
  display: grid;
  place-items: center;
  flex: none;
}
.ticket-sheet-icon.accent {
  background: var(--accent-soft);
  border-color: color-mix(in srgb, var(--accent-primary) 30%, var(--line));
  color: var(--accent-primary);
}
.ticket-sheet-copy {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 0.15rem;
}
.ticket-sheet-copy strong {
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--text-primary);
}
.ticket-sheet-copy small {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  line-height: 1.35;
}

/* Mobile uses spacious non-overlapping Wallet hero cards + thumb-zone FAB */
@media (max-width: 768px) {
  .ticket-wallet-toolbar {
    display: none;
  }
  .ticket-groups-container {
    padding-bottom: 4.5rem;
  }
  .ticket-recognizing-banner {
    display: flex;
  }
  .layout-switch-group {
    display: none;
  }
  .ticket-cards-grid,
  .ticket-cards-grid.is-stack-mode {
    display: flex;
    flex-direction: column;
    gap: 14px;
    max-width: 100%;
  }
  .ticket-cards-grid > .boarding-pass-card:not(:first-child),
  .ticket-cards-grid.is-stack-mode > .boarding-pass-card:not(:first-child) {
    margin-top: 0;
  }
  .pass-clock {
    font-size: 1.32rem;
  }
  .pass-track {
    min-width: 24px;
  }
  .pass-track-pill {
    max-width: 112px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
}

/* ── Segmented Boarding Pass Card (Zero Button Noise) ── */
.boarding-pass-card {
  position: relative;
  width: 100%;
  min-width: 0;
  max-width: 100%;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  padding: 0;
  text-align: left;
  font: inherit;
  color: inherit;
  border-radius: 16px;
  background: var(--bg-primary);
  border: 1px solid var(--line);
  box-shadow: var(--shadow);
  overflow: hidden;
  cursor: pointer;
  transition: transform 0.18s ease, box-shadow 0.18s ease, border-color 0.18s ease;
}
.boarding-pass-card:hover {
  transform: translateY(-3px);
  border-color: color-mix(in srgb, var(--text-primary) 20%, transparent);
  box-shadow: var(--shadow-lg);
}
.boarding-pass-card:focus-visible {
  outline: 2px solid var(--accent-primary);
  outline-offset: 2px;
}
.boarding-pass-card.expired .pass-upper,
.boarding-pass-card.expired .pass-bay {
  opacity: 0.5;
  filter: grayscale(0.88);
  transition: opacity 0.15s ease, filter 0.15s ease;
}
.boarding-pass-card.expired:hover .pass-upper,
.boarding-pass-card.expired:hover .pass-bay {
  opacity: 0.82;
  filter: grayscale(0.35);
}
.boarding-pass-card.expired .pass-icon-badge {
  background: var(--bg-secondary);
  color: var(--text-tertiary);
}
.boarding-pass-card.flight:not(.expired) {
  background-image: linear-gradient(180deg, color-mix(in srgb, var(--accent-primary) 11%, transparent) 0%, transparent 52%);
}
.boarding-pass-card.train:not(.expired) {
  background-image: linear-gradient(180deg, color-mix(in srgb, var(--color-success) 11%, transparent) 0%, transparent 52%);
}
.boarding-pass-card.movie:not(.expired) {
  background-image: linear-gradient(180deg, color-mix(in srgb, var(--orb-core-magenta) 11%, transparent) 0%, transparent 52%);
}
.boarding-pass-card.exhibition:not(.expired),
.boarding-pass-card.concert:not(.expired) {
  background-image: linear-gradient(180deg, color-mix(in srgb, var(--color-warning) 11%, transparent) 0%, transparent 52%);
}
.boarding-pass-card:not(.expired) .pass-upper {
  background: transparent;
}
.pass-upper {
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
  min-width: 0;
}
.pass-head {
  padding: 12px 15px 10px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-height: 70px;
  min-width: 0;
  border-bottom: 1px solid var(--line);
}
.pass-head-row1 {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  min-width: 0;
}
.pass-id-group {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  flex: 1;
}
.pass-icon-badge {
  width: 32px;
  height: 32px;
  border-radius: 9px;
  display: grid;
  place-items: center;
  flex: none;
  background: var(--bg-secondary);
  color: var(--text-secondary);
}
.pass-icon-badge.modal-badge {
  width: 40px;
  height: 40px;
  border-radius: 11px;
}
.pass-icon-badge.flight {
  background: var(--accent-soft);
  color: var(--accent-primary);
}
.pass-icon-badge.train {
  background: var(--success-soft);
  color: var(--success-text);
}
.pass-icon-badge.movie {
  background: color-mix(in srgb, var(--orb-core-magenta) 13%, var(--bg-primary));
  color: var(--orb-core-magenta);
}
.pass-icon-badge.exhibition,
.pass-icon-badge.concert {
  background: var(--warning-soft);
  color: var(--warning-text);
}
.pass-icon-badge svg {
  width: 17px;
  height: 17px;
}
.pass-icon-badge.modal-badge svg {
  width: 20px;
  height: 20px;
}
.pass-svg-fill {
  fill: currentColor;
  stroke: none;
}
.pass-svg-stroke {
  fill: none;
  stroke: currentColor;
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.pass-title {
  font-size: var(--text-base);
  font-weight: 700;
  color: var(--text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;
}
.pass-date {
  font-size: var(--text-xs);
  font-weight: 700;
  color: var(--text-primary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  flex: none;
}
.pass-head-row2 {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-left: 42px;
}
.pass-sub {
  font-size: var(--text-xs);
  font-weight: 500;
  color: var(--text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;
}
.pass-status-tag {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: var(--text-2xs);
  font-weight: 700;
  color: var(--success-text);
  white-space: nowrap;
  flex: none;
}
.pass-status-dot {
  width: 6px;
  height: 6px;
  border-radius: var(--radius-pill);
  background: var(--color-success);
  flex: none;
}
.pass-status-tag.is-undated {
  color: var(--accent-primary);
}
.pass-status-tag.is-undated .pass-status-dot {
  background: var(--accent-primary);
}
.pass-status-tag.is-expired {
  color: var(--text-tertiary);
}
.pass-status-tag.is-expired .pass-status-dot {
  background: var(--text-tertiary);
}
.pass-body {
  padding: 14px 16px 13px;
  min-width: 0;
}
.pass-stations-row {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  min-width: 0;
}
.pass-station-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pass-station-name.align-end {
  text-align: right;
}
.pass-times-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-top: 4px;
}
.pass-clock {
  font-size: 1.55rem;
  font-weight: 750;
  line-height: 1.08;
  letter-spacing: -0.03em;
  font-variant-numeric: tabular-nums;
  color: var(--text-primary);
  white-space: nowrap;
}
.pass-clock.is-empty {
  color: var(--text-tertiary);
}
.pass-track {
  display: flex;
  align-items: center;
  flex: 1;
  gap: 4px;
  min-width: 48px;
}
.pass-track-dot {
  width: 5px;
  height: 5px;
  border-radius: var(--radius-pill);
  background: var(--text-tertiary);
  flex: none;
}
.pass-track-line {
  flex: 1;
  height: 1px;
  border-bottom: 1.5px dashed var(--line);
}
.pass-track-pill {
  padding: 2px 8px;
  border-radius: var(--radius-pill);
  background: var(--bg-track, var(--bg-secondary));
  color: var(--text-secondary);
  font-size: var(--text-2xs);
  font-weight: 600;
  white-space: nowrap;
}
.pass-venue-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  font-size: var(--text-base);
  color: var(--text-primary);
}
.pass-venue-name {
  font-weight: 700;
}
.pass-venue-time {
  font-size: var(--text-xs);
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

/* ── Lower Boarding Bay on Card Face ── */
.pass-bay {
  background: var(--bg-secondary);
  border-top: 1px solid var(--line);
  padding: 10px 15px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  min-width: 0;
}
.pass-meta-strip {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  flex: 1;
  min-width: 0;
}
.pass-meta-strip strong {
  color: var(--text-primary);
  font-weight: 600;
}
.pass-terminal-pill {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border-radius: var(--radius-sm);
  background: var(--accent-soft);
  color: var(--accent-primary);
  font-size: var(--text-2xs);
  font-weight: 700;
  white-space: nowrap;
}
.pass-bay-cue {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
  white-space: nowrap;
  flex: none;
}
.pass-qr-mini-icon {
  width: 13px;
  height: 13px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}

/* ── Boarding Pass Detail Modal ── */
.pass-modal-backdrop {
  position: fixed;
  inset: 0;
  z-index: 95;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 1rem;
  background: color-mix(in srgb, var(--bg-root) 66%, transparent);
  backdrop-filter: blur(14px);
  -webkit-backdrop-filter: blur(14px);
  overflow-y: auto;
}
.pass-modal-shell {
  width: min(410px, 100%);
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  margin: auto;
}
.pass-modal-card {
  width: 100%;
  border-radius: 18px;
  background: var(--bg-primary);
  border: 1px solid var(--line);
  box-shadow: var(--shadow-lg);
  overflow: hidden;
  display: flex;
  flex-direction: column;
}
.modal-upper {
  padding: 18px 18px 14px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.modal-head {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--line);
}
.modal-head-left {
  display: flex;
  align-items: flex-start;
  gap: 11px;
  min-width: 0;
  flex: 1;
}
.modal-head-text {
  min-width: 0;
}
.modal-title {
  margin: 0;
  font-size: var(--text-md);
  font-weight: 700;
  line-height: 1.3;
  color: var(--text-primary);
  word-break: break-word;
}
.modal-sub {
  margin: 2px 0 0;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}
.modal-head-right {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 3px;
  flex: none;
}
.modal-route {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.wallet-iata-row {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
  align-items: center;
  gap: 10px;
}
.wallet-iata-col {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}
.wallet-iata-col.align-end {
  align-items: flex-end;
  text-align: right;
}
.wallet-iata-code {
  font-size: 1.9rem;
  font-weight: 800;
  letter-spacing: 0.04em;
  line-height: 1.05;
  color: var(--text-primary);
}
.wallet-iata-name {
  font-size: var(--text-2xs);
  color: var(--text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 100%;
}
.wallet-iata-mid {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  min-width: 78px;
}
.wallet-duration-tag {
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
  font-weight: 600;
}
.wallet-arc {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 4px;
}
.wallet-plane-icon {
  width: 16px;
  height: 16px;
  fill: var(--accent-primary);
  transform: rotate(90deg);
  flex: none;
}
.modal-times-row {
  margin-top: 0;
  justify-content: space-between;
}
.modal-clock {
  font-size: 1.4rem;
  font-variant-numeric: tabular-nums;
}
.modal-venue-block {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.modal-meta-grid {
  display: grid;
  grid-template-columns: minmax(0, 0.9fr) minmax(0, 0.95fr) minmax(0, 0.75fr) minmax(0, 1.15fr);
  gap: 8px;
  padding-top: 12px;
  border-top: 1px solid var(--line);
}
.modal-meta-cell small {
  display: block;
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
  white-space: nowrap;
}
.modal-meta-cell strong {
  display: block;
  margin-top: 2px;
  font-size: var(--text-sm);
  font-weight: 700;
  color: var(--text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.modal-meta-cell.align-end {
  text-align: right;
}

/* Perforated Apple / Google Wallet Tear-Line */
.wallet-tear-divider {
  position: relative;
  height: 20px;
  display: flex;
  align-items: center;
  background: var(--bg-primary);
}
.wallet-tear-line {
  width: 100%;
  margin: 0 18px;
  border-top: 1.5px dashed var(--line-strong, var(--line));
}
.wallet-notch {
  position: absolute;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  background: color-mix(in srgb, var(--bg-root) 82%, transparent);
  border: 1px solid var(--line);
  top: 0;
}
.wallet-notch.left {
  left: -11px;
}
.wallet-notch.right {
  right: -11px;
}

/* Centered Scan-Ready QR Stage */
.wallet-qr-stage {
  padding: 12px 20px 18px;
  background: var(--bg-primary);
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
}
.wallet-qr-box {
  width: 220px;
  height: 220px;
  padding: 6px;
  border-radius: 14px;
  border: 1px solid var(--line);
  background: var(--bg-secondary);
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  overflow: hidden;
}
.wallet-qr-box.is-placeholder {
  border-style: dashed;
  color: var(--text-tertiary);
  cursor: pointer;
}
.wallet-qr-canvas {
  display: block;
  width: 100% !important;
  height: 100% !important;
  image-rendering: pixelated;
  border-radius: 10px;
}
.wallet-code-row {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}
.wallet-code-mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: var(--text-xs);
  font-weight: 700;
  letter-spacing: 0.04em;
  color: var(--text-primary);
}
.wallet-qr-caption {
  font-size: var(--text-2xs);
  color: var(--text-tertiary);
}

/* Collapsible Secondary Details Drawer */
.modal-more-details {
  border-top: 1px solid var(--line);
  background: var(--bg-secondary);
}
.modal-more-summary {
  list-style: none;
  padding: 11px 20px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-secondary);
  cursor: pointer;
  user-select: none;
}
.modal-more-summary::-webkit-details-marker {
  display: none;
}
.modal-more-summary:hover {
  color: var(--text-primary);
}
.modal-more-chevron {
  width: 15px;
  height: 15px;
  fill: none;
  stroke: currentColor;
  stroke-width: 2;
  stroke-linecap: round;
  stroke-linejoin: round;
  transition: transform 0.18s ease;
}
.modal-more-details[open] .modal-more-chevron {
  transform: rotate(180deg);
}

/* Middle Ticket Ledger */
.modal-ledger {
  padding: 12px 20px;
  border-top: 1px solid var(--line);
  background: var(--bg-subtle);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.modal-ledger-row {
  display: grid;
  grid-template-columns: 74px minmax(0, 1fr);
  gap: 10px;
  align-items: baseline;
  font-size: var(--text-xs);
  line-height: 1.45;
}
.modal-ledger-label {
  color: var(--text-tertiary);
  white-space: nowrap;
}
.modal-ledger-val {
  color: var(--text-primary);
  word-break: break-word;
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.modal-ledger-val.is-mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
.copy-inline-btn {
  border: 1px solid var(--line);
  background: var(--bg-primary);
  color: var(--text-secondary);
  border-radius: var(--radius-sm);
  padding: 1px 7px;
  font-size: var(--text-2xs);
  font-weight: 600;
  cursor: pointer;
}
.copy-inline-btn:hover {
  color: var(--text-primary);
  background: var(--bg-tertiary);
}

.modal-qr-empty-svg {
  width: 28px;
  height: 28px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.6;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.modal-qr-empty-cta {
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--accent-primary);
}

.modal-photo-section {
  padding: 12px 20px;
  background: var(--bg-secondary);
  border-top: 1px solid var(--line);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.modal-photo-label {
  font-size: var(--text-2xs);
  font-weight: 600;
  color: var(--text-tertiary);
}

.modal-footer-actions {
  padding: 10px 20px 14px;
  background: var(--bg-secondary);
  border-top: 1px solid var(--line);
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.danger-ghost-btn {
  color: var(--error-text);
  border-color: color-mix(in srgb, var(--color-error) 35%, var(--line));
  background: var(--error-soft);
}
.modal-close-pill {
  border: 1px solid var(--line);
  background: var(--bg-primary);
  color: var(--text-primary);
  border-radius: var(--radius-pill);
  padding: 8px 24px;
  font-size: var(--text-sm);
  font-weight: 600;
  box-shadow: var(--shadow-lg);
  cursor: pointer;
}
.modal-close-pill:hover {
  background: var(--bg-tertiary);
}
</style>
