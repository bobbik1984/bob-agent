<script setup>
import { useI18n } from 'vue-i18n';

defineProps({
  items: { type: Array, default: () => [] },
  checkpoint: { type: Object, default: null },
});

const { t } = useI18n();

function clampPct(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return 0;
  return Math.max(0, Math.min(100, n));
}

function remainingPct(item) {
  if (!item?.compact || item.compact.expired) return 0;
  return clampPct(item.compact.remaining_percent);
}

function hasTimeMarker(item) {
  const raw = item?.compact?.timePercent;
  if (!item?.compact || item.compact.expired || raw === null || raw === undefined || raw === '') {
    return false;
  }
  return Number.isFinite(Number(raw));
}

function clampedTimePct(item) {
  return Math.round(clampPct(item?.compact?.timePercent));
}

function quotaTone(item) {
  if (!item?.compact || item.compact.expired) return 'tone-low';
  const rem = remainingPct(item);
  if (rem <= 10) return 'tone-low';
  if (hasTimeMarker(item)) {
    const delta = rem - clampedTimePct(item);
    if (delta < -15) return 'tone-low';
    if (delta < 0 || rem <= 15) return 'tone-mid';
    return 'tone-high';
  }
  return rem <= 15 ? 'tone-mid' : 'tone-high';
}

function rowTitle(item) {
  return [
    item.label,
    item.compact?.id,
    item.compact?.timeText && `${t('quotaResetTime')} ${item.compact.timeText}`,
    item.source && t('quotaSource', { node: item.source }),
    item.updated && t('quotaUpdatedAt', { time: item.updated }),
    item.status === 'stale' && t('quotaStale'),
    !item.compact && t('quotaAwaitingSource'),
  ].filter(Boolean).join(' · ');
}

function meterValueText(item) {
  if (!item?.compact) return t('quotaAwaitingSource');
  if (item.compact.expired) return t('quotaWindowExpired');
  const parts = [`${Math.round(remainingPct(item))}%`];
  if (item.compact.timeText) parts.push(`${t('quotaResetTime')} ${item.compact.timeText}`);
  if (item.status === 'stale') parts.push(t('quotaStale'));
  return parts.join(' · ');
}
</script>

<template>
  <div class="quota-sub-section" :aria-label="t('quotaSubscription')">
    <div v-for="item in items" :key="item.id" class="quota-sub-row" :title="rowTitle(item)">
      <span class="quota-brand-badge"><img :src="item.logo" :alt="item.label" class="quota-brand-logo" /></span>
      <div class="quota-bar-line">
        <div
          class="quota-bar-track"
          role="meter"
          :aria-label="item.label + ' ' + t('quotaSubscription')"
          :aria-valuenow="item.compact && !item.compact.expired ? remainingPct(item) : undefined"
          :aria-valuetext="meterValueText(item)"
          aria-valuemin="0"
          aria-valuemax="100"
        >
          <div
            class="quota-bar-fill quota-remaining-fill"
            :class="quotaTone(item)"
            :style="{ '--remaining': remainingPct(item) + '%' }"
          ></div>
          <span
            v-if="hasTimeMarker(item)"
            class="quota-time-marker"
            :style="{ '--time-pct': clampedTimePct(item) + '%' }"
            aria-hidden="true"
          ></span>
        </div>
        <span class="quota-bar-pct">
          {{ item.compact && !item.compact.expired ? Math.round(remainingPct(item)) + '%' : '—' }}<span v-if="item.status === 'stale'" :aria-label="t('quotaStale')">*</span>
        </span>
      </div>
    </div>
    <div v-if="checkpoint?.configured" class="quota-checkpoint-status" role="status">
      <span class="quota-checkpoint-dot" :class="{ synced: Boolean(checkpoint.lastSyncedAt && !checkpoint.lastError), error: Boolean(checkpoint.lastError) }" aria-hidden="true"></span>
      <span>{{ t(checkpoint.lastSyncedAt && !checkpoint.lastError ? 'quotaAutoCheckpointSynced' : 'quotaAutoCheckpointPending') }}</span>
    </div>
  </div>
</template>
