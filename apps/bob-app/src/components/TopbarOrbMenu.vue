<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import JarvisOrb from './JarvisOrb.vue';

const props = defineProps({
  mood: { type: String, default: 'idle' },
  pendingCount: { type: Number, default: 0 },
  contextKey: { type: String, default: '' },
});

const emit = defineEmits(['open', 'view-today']);

const { t } = useI18n();
const open = ref(false);
const triggerRef = ref(null);
const popoverRef = ref(null);

const statusLabel = computed(() => {
  if (props.pendingCount > 0) return t('orbStatusNeedsHuman', { count: props.pendingCount });
  if (props.mood === 'thinking') return t('orbStatusThinking');
  return t('orbStatusIdle');
});

watch(() => props.contextKey, () => {
  open.value = false;
});

function toggle() {
  open.value = !open.value;
  if (open.value) emit('open');
}

function handlePointerDown(event) {
  if (!open.value) return;
  const target = event.target;
  if (!popoverRef.value?.contains(target) && !triggerRef.value?.contains(target)) {
    open.value = false;
  }
}

function handleKeydown(event) {
  if (event.key === 'Escape' && open.value) {
    event.preventDefault();
    open.value = false;
  }
}

onMounted(() => {
  document.addEventListener('pointerdown', handlePointerDown, true);
  document.addEventListener('keydown', handleKeydown);
});

onUnmounted(() => {
  document.removeEventListener('pointerdown', handlePointerDown, true);
  document.removeEventListener('keydown', handleKeydown);
});
</script>

<template>
  <div class="topbar-orb-center">
    <button
      ref="triggerRef"
      type="button"
      class="topbar-orb-btn"
      :aria-label="t('orbStatusAria')"
      :aria-expanded="open"
      :title="statusLabel"
      @click="toggle"
    >
      <JarvisOrb
        size="compact"
        :mood="mood"
        :badge-count="pendingCount"
        :interactive="false"
        class="topbar-agent-orb"
      />
    </button>
    <div v-if="open" ref="popoverRef" class="orb-status-popover" role="dialog" :aria-label="t('orbStatusAria')">
      <div class="orb-status-head">
        <div class="orb-status-head-left">
          <JarvisOrb size="compact" :mood="mood" :badge-count="pendingCount" :interactive="false" class="orb-status-mini" />
          <div class="orb-status-meta">
            <strong>{{ t('defaultAssistant') }}</strong>
            <span>{{ statusLabel }}</span>
          </div>
        </div>
        <button type="button" class="icon-button" :aria-label="t('orbStatusClose')" @click="open = false">
          <svg class="topbar-svg" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg>
        </button>
      </div>
      <div class="orb-status-actions">
        <button type="button" class="orb-status-link" @click="open = false; emit('view-today')">{{ t('orbStatusViewToday') }}</button>
      </div>
    </div>
  </div>
</template>
