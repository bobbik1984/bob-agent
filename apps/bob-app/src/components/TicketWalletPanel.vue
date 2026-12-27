<script setup>
import { computed, reactive, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import CaptureImage from './CaptureImage.vue';
import CustomSelect from './CustomSelect.vue';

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
const fileInputRef = ref(null);
const showManualForm = ref(false);
const activeDetailId = ref(null);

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
  mediaId: '',
});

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
  const parseLocalMs = (str) => {
    if (!str) return 0;
    const ms = Date.parse(String(str).replace(' ', 'T'));
    return Number.isFinite(ms) ? ms : 0;
  };
  const startAtMs = Number(parsed?.start_at_ms || 0) || parseLocalMs(resolvedStartTime) || (rawDate ? parseLocalMs(`${rawDate} 00:00`) : 0);
  const endAtMs = Number(parsed?.end_at_ms || 0) || parseLocalMs(resolvedEndTime) || 0;

  const airline = meta.airline || meta.carrier || '';
  const aircraft = meta.aircraft || '';
  const duration = meta.duration || '';
  const bookingId = meta.booking_id || meta.ticket_no || meta.ticket_number || meta.order_no || meta.flight_info?.pnr || '';
  const frequentFlyer = meta.frequent_flyer || '';
  const price = meta.price || meta.amount || '';
  const meal = meta.meal || '';
  const checkinAdvice = meta.checkin_advice || meta.notes || parsed?.notes || '';
  const perks = Array.isArray(meta.perks) ? meta.perks.filter(Boolean).join(' · ') : (meta.perks || '');

  const extraDetails = [];
  if (airline || aircraft) {
    extraDetails.push({ key: 'ticketAirlineLabel', value: [airline, aircraft, meal].filter(Boolean).join(' · ') });
  }
  if (bookingId) extraDetails.push({ key: 'ticketBookingIdLabel', value: bookingId });
  if (frequentFlyer) extraDetails.push({ key: 'ticketFrequentFlyerLabel', value: frequentFlyer });
  if (price) extraDetails.push({ key: 'ticketPriceLabel', value: String(price) });
  if (perks) extraDetails.push({ key: 'ticketPerksLabel', value: perks });
  if (checkinAdvice) extraDetails.push({ key: 'ticketCheckinLabel', value: checkinAdvice });

  return {
    id: note.id,
    title: note.title || meta.title || 'Ticket',
    category,
    startAtMs: Number.isFinite(startAtMs) ? startAtMs : 0,
    endAtMs: Number.isFinite(endAtMs) ? endAtMs : 0,
    updatedAt: note.updated_at || 0,
    meta: {
      origin: meta.origin || meta.departure_airport || meta.departure_station || meta.departure || meta.from || meta.flight_info?.origin || '',
      destination: meta.destination || meta.arrival_airport || meta.arrival_station || meta.arrival || meta.to || meta.flight_info?.destination || '',
      venue: meta.venue || '',
      number: meta.number || meta.flight_no || meta.flight_number || meta.train_no || meta.flight_info?.flight_number || '',
      start_time: resolvedStartTime,
      end_time: resolvedEndTime,
      seat: meta.seat || meta.seat_info || '',
      coach: meta.coach || meta.cabin || meta.cabin_class || meta.hall || meta.flight_info?.cabin || '',
      gate: meta.gate || meta.platform || '',
      passenger: meta.passenger || meta.passenger_name || meta.holder || '',
      pickup_code: meta.pickup_code || '',
      booking_id: bookingId,
      duration,
      price: price ? String(price) : '',
      media_id: meta.media_id || '',
    },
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

const walletGroups = computed(() => {
  const now = Date.now();
  const expiryCutoff = now - 4 * 3600 * 1000;
  const upcoming = [];
  const undated = [];
  const expired = [];
  for (const item of tickets.value) {
    if (!item.startAtMs) {
      undated.push(item);
    } else if (item.startAtMs >= expiryCutoff) {
      upcoming.push(item);
    } else {
      expired.push(item);
    }
  }
  upcoming.sort((a, b) => a.startAtMs - b.startAtMs);
  return { upcoming, undated, expired };
});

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
  const parts = [categoryLabel(item.category)];
  if (item.meta.number) parts.push(item.meta.number);
  if (item.meta.coach) parts.push(item.meta.coach);
  return parts.join(' · ');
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

function formatClockOnly(ms, rawStr) {
  if (rawStr && rawStr.includes(' ')) {
    return rawStr.split(' ')[1].slice(0, 5);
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
    const parsed = Date.parse(rawStr.replace(' ', 'T'));
    if (Number.isFinite(parsed)) targetMs = parsed;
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

function openCreateForm() {
  Object.assign(form, {
    id: `ticket-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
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
    mediaId: '',
  });
  showManualForm.value = true;
}

function openEditForm(item) {
  const toLocalInput = (ms, raw) => {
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
    startTime: toLocalInput(item.startAtMs, item.meta.start_time),
    endTime: toLocalInput(item.endAtMs, item.meta.end_time),
    seat: item.meta.seat || '',
    coach: item.meta.coach || '',
    gate: item.meta.gate || '',
    passenger: item.meta.passenger || '',
    pickupCode: item.meta.pickup_code || '',
    bookingId: item.meta.booking_id || '',
    mediaId: item.meta.media_id || '',
  });
  showManualForm.value = true;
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
  const startAt = form.startTime ? Date.parse(form.startTime) : null;
  const endAt = form.endTime ? Date.parse(form.endTime) : null;

  const summaryParts = [];
  if (form.number.trim()) summaryParts.push(form.number.trim());
  if (form.seat.trim()) summaryParts.push(`${t('ticketSeatLabel')}: ${form.seat.trim()}`);
  if (form.gate.trim()) summaryParts.push(`${t('ticketGateLabel')}: ${form.gate.trim()}`);

  emit('save-ticket', {
    id: form.id || `ticket-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    title: autoTitle,
    category: form.category || 'general',
    startAt: Number.isFinite(startAt) ? startAt : null,
    endAt: Number.isFinite(endAt) ? endAt : null,
    notesSummary: summaryParts.join(' · '),
    ticketMeta: {
      category: form.category || 'general',
      origin: form.origin.trim() || null,
      destination: form.destination.trim() || null,
      venue: form.venue.trim() || null,
      number: form.number.trim() || null,
      start_time: startStr || null,
      end_time: endStr || null,
      seat: form.seat.trim() || null,
      coach: form.coach.trim() || null,
      gate: form.gate.trim() || null,
      passenger: form.passenger.trim() || null,
      pickup_code: form.pickupCode.trim() || null,
      booking_id: form.bookingId.trim() || null,
      media_id: form.mediaId || null,
    },
  });
  showManualForm.value = false;
}

function handleFileSelect(event) {
  const file = event.target?.files?.[0];
  if (event.target) event.target.value = '';
  if (!file) return;
  emit('recognize-ticket-file', file);
}

function toggleDetail(id) {
  activeDetailId.value = activeDetailId.value === id ? null : id;
}
</script>

<template>
  <div class="ticket-wallet-panel">
    <div class="ticket-wallet-toolbar hub-card">
      <input
        ref="fileInputRef"
        type="file"
        class="capture-file-input"
        accept="image/png,image/jpeg,image/webp"
        @change="handleFileSelect"
      />
      <button
        type="button"
        class="primary-action-btn"
        :disabled="busy || recognizing"
        @click="fileInputRef?.click()"
      >
        <svg class="inline-svg-xs" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M4 6h4l2-3h4l2 3h4v15H4z" />
          <circle cx="12" cy="13" r="4" />
        </svg>
        <span>{{ t(recognizing ? 'ticketRecognizingBtn' : 'ticketUploadAndRecognizeBtn') }}</span>
      </button>
      <button
        type="button"
        class="mini-ghost-btn"
        :disabled="busy || recognizing"
        @click="showManualForm ? (showManualForm = false) : openCreateForm()"
      >
        + {{ t('ticketManualCreateBtn') }}
      </button>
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
        <header class="ticket-group-header">
          <strong>{{ group.label }}</strong>
          <span class="subtab-count">{{ group.list.length }}</span>
        </header>

        <div class="ticket-cards-grid">
          <article
            v-for="item in group.list"
            :key="item.id"
            class="boarding-pass-card"
            :class="[normalizeCategory(item.category), { expired: group.expired }]"
          >
            <div class="pass-head" @click="toggleDetail(item.id)">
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
                  <span>{{ group.expired ? t('ticketStatusExpired') : item.startAtMs ? t('ticketStatusUpcoming') : t('ticketStatusUndated') }}</span>
                </span>
              </div>
            </div>

            <div class="pass-body" @click="toggleDetail(item.id)">
              <template v-if="item.meta.origin || item.meta.destination">
                <div class="pass-stations-row">
                  <span class="pass-station-name">{{ item.meta.origin || '--' }}</span>
                  <span class="pass-station-name align-end">{{ item.meta.destination || '--' }}</span>
                </div>
                <div class="pass-times-row">
                  <strong class="pass-clock">{{ formatClockOnly(item.startAtMs, item.meta.start_time) }}</strong>
                  <div class="pass-track">
                    <span class="pass-track-dot"></span>
                    <span class="pass-track-line"></span>
                    <span v-if="item.meta.number || item.meta.duration" class="pass-track-pill">
                      {{ [item.meta.number, item.meta.duration].filter(Boolean).join(' · ') }}
                    </span>
                    <span class="pass-track-line"></span>
                    <span class="pass-track-dot"></span>
                  </div>
                  <strong class="pass-clock">{{ (item.endAtMs || item.meta.end_time) ? formatClockOnly(item.endAtMs, item.meta.end_time) : '--:--' }}</strong>
                </div>
              </template>

              <div v-else-if="item.meta.venue" class="pass-venue-row">
                <span class="pass-venue-name">{{ item.meta.venue }}</span>
                <span v-if="item.startAtMs || item.meta.start_time" class="pass-venue-time">
                  {{ formatTicketTime(item.startAtMs, item.meta.start_time) }}
                </span>
              </div>
            </div>

            <div v-if="activeDetailId === item.id && item.extraDetails?.length" class="pass-extra-details">
              <div v-for="row in item.extraDetails" :key="row.key" class="pass-extra-row">
                <span class="pass-extra-label">{{ t(row.key) }}</span>
                <span class="pass-extra-val">{{ row.value }}</span>
              </div>
            </div>

            <div v-if="activeDetailId === item.id && item.meta.media_id" class="pass-media-preview">
              <CaptureImage :media-id="item.meta.media_id" />
            </div>

            <div class="pass-foot">
              <div class="pass-meta-strip">
                <span v-if="item.meta.seat">
                  {{ t('ticketSeatLabel') }} <strong>{{ item.meta.seat }}</strong>
                </span>
                <span v-if="item.meta.coach">
                  <strong>{{ item.meta.coach }}</strong>
                </span>
                <span v-if="item.meta.gate">
                  {{ t('ticketGateLabel') }} <strong>{{ item.meta.gate }}</strong>
                </span>
                <span v-if="item.meta.passenger">
                  {{ t('ticketPassengerLabel') }} <strong>{{ item.meta.passenger }}</strong>
                </span>
                <span v-if="item.meta.price">
                  <strong>{{ item.meta.price }}</strong>
                </span>
                <span v-if="item.meta.pickup_code">
                  {{ t('ticketPickupCodeLabel') }} <strong>{{ item.meta.pickup_code }}</strong>
                </span>
              </div>
              <div class="pass-actions-row">
                <button
                  v-if="item.extraDetails?.length || item.meta.media_id"
                  type="button"
                  class="mini-ghost-btn"
                  @click="toggleDetail(item.id)"
                >
                  {{ t(activeDetailId === item.id ? 'ticketCloseBtn' : 'ticketExpandBtn') }}
                </button>
                <button type="button" class="mini-ghost-btn" @click="openEditForm(item)">
                  {{ t('ticketEditBtn') }}
                </button>
                <button type="button" class="mini-ghost-btn" @click="emit('delete-ticket', item)">
                  {{ t('ticketDeleteBtn') }}
                </button>
              </div>
            </div>
          </article>
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.ticket-wallet-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.ticket-wallet-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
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
  gap: 16px;
}
.ticket-group-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.ticket-group-header {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 0.85rem;
  color: var(--text-secondary);
}
.ticket-cards-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
  gap: 12px;
}
.boarding-pass-card {
  display: flex;
  flex-direction: column;
  padding: 0;
  border-radius: 14px;
  background: var(--bg-primary);
  border: 1px solid var(--line);
  box-shadow: var(--shadow);
  overflow: hidden;
  transition: transform 0.18s ease, box-shadow 0.18s ease, border-color 0.18s ease;
}
.boarding-pass-card:hover {
  transform: translateY(-2px);
  box-shadow: var(--shadow-lg);
}
.boarding-pass-card.expired .pass-head,
.boarding-pass-card.expired .pass-body,
.boarding-pass-card.expired .pass-meta-strip {
  opacity: 0.56;
  filter: grayscale(0.85);
  transition: opacity 0.15s ease, filter 0.15s ease;
}
.boarding-pass-card.expired:hover .pass-head,
.boarding-pass-card.expired:hover .pass-body,
.boarding-pass-card.expired:hover .pass-meta-strip {
  opacity: 0.85;
  filter: grayscale(0.3);
}
.boarding-pass-card.expired .pass-icon-badge {
  background: var(--bg-secondary);
  color: var(--text-tertiary);
}
.pass-head {
  padding: 12px 14px 10px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  border-bottom: 1px solid var(--line);
  background: var(--bg-primary);
  cursor: pointer;
}
.pass-head-row1 {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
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
.pass-icon-badge.flight {
  background: color-mix(in srgb, var(--accent-primary) 12%, var(--bg-primary));
  color: var(--accent-primary);
}
.pass-icon-badge.train {
  background: var(--success-soft);
  color: var(--success-text);
}
.pass-icon-badge.movie {
  background: color-mix(in srgb, var(--orb-core-magenta) 12%, var(--bg-primary));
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
  font-size: 0.92rem;
  font-weight: 700;
  color: var(--text-primary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;
}
.pass-date {
  font-size: 0.78rem;
  font-weight: 700;
  color: var(--text-primary);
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
  font-size: 0.74rem;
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
  font-size: 0.72rem;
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
  padding: 14px 16px 12px;
  background: var(--bg-primary);
  cursor: pointer;
}
.pass-stations-row {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  font-size: 0.78rem;
  color: var(--text-secondary);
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
  font-size: 1.45rem;
  font-weight: 800;
  line-height: 1.1;
  letter-spacing: -0.02em;
  font-variant-numeric: tabular-nums;
  color: var(--text-primary);
  white-space: nowrap;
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
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: 0.72rem;
  font-weight: 700;
  white-space: nowrap;
}
.pass-venue-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  font-size: 0.86rem;
  color: var(--text-primary);
}
.pass-venue-name {
  font-weight: 700;
}
.pass-venue-time {
  font-size: 0.78rem;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.pass-extra-details {
  padding: 10px 16px;
  border-top: 1px solid var(--line);
  background: var(--bg-secondary);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.pass-extra-row {
  display: grid;
  grid-template-columns: 76px minmax(0, 1fr);
  gap: 10px;
  align-items: baseline;
  font-size: 0.78rem;
  line-height: 1.5;
}
.pass-extra-label {
  color: var(--text-tertiary);
  white-space: nowrap;
}
.pass-extra-val {
  color: var(--text-primary);
  word-break: break-word;
}
.pass-media-preview {
  padding: 0 14px 12px;
  background: var(--bg-primary);
}
.pass-foot {
  background: var(--bg-secondary);
  border-top: 1px dashed var(--line);
  padding: 10px 14px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.pass-meta-strip {
  display: flex;
  flex-wrap: wrap;
  gap: 6px 14px;
  font-size: 0.78rem;
  color: var(--text-secondary);
}
.pass-meta-strip strong {
  color: var(--text-primary);
  font-weight: 700;
}
.pass-actions-row {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
