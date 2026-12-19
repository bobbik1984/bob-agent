<script setup>
import { useI18n } from 'vue-i18n';

defineProps({
  items: { type: Array, default: () => [] },
  checkpoint: { type: Object, default: null },
});

const { t } = useI18n();
</script>

<template>
  <div class="quota-sub-section" :aria-label="t('quotaSubscription')">
    <div v-for="item in items" :key="item.id" class="quota-sub-row"
      :title="[item.label, item.compact?.id, item.source && t('quotaSource', {node:item.source}), item.updated && t('quotaUpdatedAt', {time:item.updated}), item.status === 'stale' && t('quotaStale'), !item.compact && t('quotaAwaitingSource')].filter(Boolean).join(' · ')">
      <span class="quota-brand-badge"><img :src="item.logo" :alt="item.label" class="quota-brand-logo" /></span>
      <div class="quota-dual-bars">
        <div class="quota-bar-line">
          <div class="quota-bar-track" role="meter" :aria-label="item.label + ' ' + t('quotaSubscription')" :aria-valuenow="item.compact && !item.compact.expired ? item.compact.remaining_percent : undefined" :aria-valuetext="!item.compact ? t('quotaAwaitingSource') : item.compact.expired ? t('quotaWindowExpired') : item.status === 'stale' ? t('quotaStale') : undefined" aria-valuemin="0" aria-valuemax="100">
            <div class="quota-bar-fill quota-remaining-fill" :style="{'--remaining': item.compact && !item.compact.expired ? item.compact.remaining_percent + '%' : '0%'}"></div>
          </div>
          <span class="quota-bar-pct">{{ item.compact && !item.compact.expired ? Math.round(item.compact.remaining_percent) + '%' : '—' }}<span v-if="item.status === 'stale'" :aria-label="t('quotaStale')">*</span></span>
        </div>
        <div class="quota-bar-line">
          <div class="quota-bar-track" role="meter" :aria-label="item.label + ' ' + t('quotaResetTime')" :aria-valuenow="item.compact?.timePercent ?? undefined" :aria-valuetext="item.compact?.timeText || t('quotaAwaitingSource')" aria-valuemin="0" aria-valuemax="100">
            <div class="quota-bar-fill quota-time-fill" :style="{width: (item.compact?.timePercent ?? 0) + '%'}"></div>
          </div>
          <span class="quota-bar-pct quota-time-text">{{ item.compact?.timeText || '—' }}</span>
        </div>
      </div>
    </div>
    <div v-if="checkpoint?.configured" class="quota-checkpoint-status" role="status">
      <span class="quota-checkpoint-dot" :class="{ synced: Boolean(checkpoint.lastSyncedAt && !checkpoint.lastError), error: Boolean(checkpoint.lastError) }" aria-hidden="true"></span>
      <span>{{ t(checkpoint.lastSyncedAt && !checkpoint.lastError ? 'quotaAutoCheckpointSynced' : 'quotaAutoCheckpointPending') }}</span>
    </div>
  </div>
</template>
