<script setup>
import { onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import TopbarQuotaList from './TopbarQuotaList.vue';

const props = defineProps({
  isCompact: { type: Boolean, default: false },
  immersive: { type: Boolean, default: false },
  canPromoteToWork: { type: Boolean, default: false },
  canCustomizeWidgets: { type: Boolean, default: false },
  widgetSheetOpen: { type: Boolean, default: false },
  subscriptionQuotas: { type: Array, default: () => [] },
  quotaCheckpoint: { type: Object, default: null },
  contextKey: { type: String, default: '' },
});

const emit = defineEmits([
  'open',
  'toggle-immersive',
  'open-settings',
  'promote-to-work',
  'toggle-widgets',
]);

const { t } = useI18n();
const open = ref(false);
const rootRef = ref(null);
const triggerRef = ref(null);
const panelRef = ref(null);

function close({ restoreFocus = false } = {}) {
  if (!open.value) return;
  open.value = false;
  if (restoreFocus) triggerRef.value?.focus?.();
}

function toggle() {
  open.value = !open.value;
  if (open.value) emit('open');
}

function onTriggerKeydown(event) {
  if (event.key === 'Escape' && open.value) {
    event.preventDefault();
    close({ restoreFocus: true });
  }
}

function onGlobalPointerDown(event) {
  if (!open.value) return;
  const target = event.target;
  if (rootRef.value?.contains(target) || panelRef.value?.contains(target)) return;
  close();
}

function onGlobalKeydown(event) {
  if (event.key === 'Escape' && open.value) {
    event.preventDefault();
    close({ restoreFocus: true });
  }
}

watch(() => props.contextKey, () => close());

onMounted(() => {
  if (typeof document !== 'undefined') {
    document.addEventListener('pointerdown', onGlobalPointerDown, true);
    document.addEventListener('keydown', onGlobalKeydown);
  }
});

onUnmounted(() => {
  if (typeof document !== 'undefined') {
    document.removeEventListener('pointerdown', onGlobalPointerDown, true);
    document.removeEventListener('keydown', onGlobalKeydown);
  }
});
</script>

<template>
  <div ref="rootRef" class="conversation-menu">
    <button
      ref="triggerRef"
      type="button"
      class="icon-button conversation-menu-trigger"
      aria-haspopup="dialog"
      :aria-expanded="open"
      :aria-label="t('conversationMenu')"
      :title="t('conversationMenu')"
      @click="toggle"
      @keydown="onTriggerKeydown"
    >
      <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
        <circle cx="5" cy="12" r="1.5" fill="currentColor" />
        <circle cx="12" cy="12" r="1.5" fill="currentColor" />
        <circle cx="19" cy="12" r="1.5" fill="currentColor" />
      </svg>
    </button>

    <template v-if="open">
      <div
        v-if="isCompact"
        class="more-sheet-backdrop"
        aria-hidden="true"
        @click="close()"
      ></div>
      <div
        ref="panelRef"
        class="conversation-menu-panel"
        :class="{ 'is-bottom-sheet': isCompact }"
        role="dialog"
        :aria-label="isCompact ? t('moreMenuTitle') : t('conversationMenu')"
      >
        <template v-if="isCompact">
          <div class="more-sheet-handle" aria-hidden="true"></div>
          <div class="more-sheet-header">
            <div class="more-sheet-title-group">
              <strong>{{ t('moreMenuTitle') }}</strong>
              <small>{{ t('moreMenuSubtitle') }}</small>
            </div>
            <button
              type="button"
              class="icon-button more-sheet-close"
              :aria-label="t('moreMenuClose')"
              @click="close({ restoreFocus: true })"
            >
              <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true">
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
            </button>
          </div>
          <button
            type="button"
            class="conversation-menu-action"
            @click="emit('open-settings'); close()"
          >
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M4 17h16" /><circle cx="9" cy="7" r="3" /><circle cx="15" cy="17" r="3" /></svg>
            <span>{{ t('settings') }}</span>
          </button>
        </template>

        <button
          type="button"
          class="conversation-menu-action"
          @click="emit('toggle-immersive'); close()"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 3H3v5m13-5h5v5M3 16v5h5m13-5v5h-5" /></svg>
          <span>{{ t(immersive ? 'exitImmersive' : 'enterImmersive') }}</span>
        </button>
        <button
          v-if="canPromoteToWork"
          type="button"
          class="conversation-menu-action"
          @click="emit('promote-to-work'); close()"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" /></svg>
          <span>{{ t('promoteToWorkBtn') }}</span>
        </button>
        <button
          v-if="canCustomizeWidgets"
          type="button"
          class="conversation-menu-action"
          @click="emit('toggle-widgets'); close()"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="3" width="7" height="7" rx="1" /><rect x="14" y="3" width="7" height="7" rx="1" /><rect x="3" y="14" width="7" height="7" rx="1" /><rect x="14" y="14" width="7" height="7" rx="1" /></svg>
          <span>{{ t(widgetSheetOpen ? 'jarvisCloseWidgetsSheet' : 'jarvisCustomizeWidgets') }}</span>
        </button>
        <div class="conversation-menu-divider" role="separator"></div>
        <TopbarQuotaList :items="subscriptionQuotas" :checkpoint="quotaCheckpoint" />
      </div>
    </template>
  </div>
</template>
