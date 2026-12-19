<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import JarvisOrb from './JarvisOrb.vue';
import { nodeLabel } from '../conversation-directory.mjs';

const props = defineProps({
  mood: { type: String, default: 'idle' },
  pendingCount: { type: Number, default: 0 },
  activeTasks: { type: Array, default: () => [] },
  activeRuns: { type: Array, default: () => [] },
  nodes: { type: Array, default: () => [] },
  contextKey: { type: String, default: '' },
});

const emit = defineEmits(['open', 'view-today', 'open-run']);

const { t } = useI18n();
const open = ref(false);
const triggerRef = ref(null);
const popoverRef = ref(null);

const statusLabel = computed(() => {
  if (props.pendingCount > 0) return t('orbStatusNeedsHuman', { count: props.pendingCount });
  if (props.activeRuns.length > 0 && props.activeTasks.length > 0) {
    return t('orbStatusMixedRunning', { local: props.activeTasks.length, remote: props.activeRuns.length });
  }
  if (props.activeRuns.length > 0) {
    return t('orbStatusRemoteRunning', { count: props.activeRuns.length });
  }
  if (props.mood === 'thinking' || props.activeTasks.length > 0) return t('orbStatusThinking');
  return t('orbStatusIdle');
});

const hasActiveWork = computed(() => props.activeTasks.length > 0 || props.activeRuns.length > 0);

function resolveNodeName(connectionId) {
  const match = (props.nodes || []).find(n => n && n.id === connectionId);
  return match ? nodeLabel(match) : (connectionId || '');
}

watch(() => props.contextKey, () => {
  open.value = false;
});

function toggle() {
  open.value = !open.value;
  if (open.value) emit('open');
}

function handleOpenRun(run) {
  open.value = false;
  emit('open-run', run);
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
      <div v-if="hasActiveWork" class="orb-active-list">
        <div class="orb-active-title">{{ t('orbActiveWorkTitle') }}</div>
        <div v-for="task in activeTasks" :key="`t-${task.task_id}`" class="orb-active-item">
          <span class="orb-live-dot" aria-hidden="true"></span>
          <span class="orb-active-item-text">
            <strong>{{ task.title || task.objective }}</strong>
            <small v-if="task.maker_model">{{ task.maker_model }}</small>
          </span>
        </div>
        <button
          v-for="run in activeRuns"
          :key="`r-${run.run_id || run.session_id}`"
          type="button"
          class="orb-active-item orb-active-item-btn"
          @click="handleOpenRun(run)"
        >
          <span class="orb-live-dot" aria-hidden="true"></span>
          <span class="orb-active-item-text">
            <strong>{{ run.title || run.goal || run.session_id }}</strong>
            <small>{{ [resolveNodeName(run.connection_id), run.harness].filter(Boolean).join(' · ') }}</small>
          </span>
        </button>
      </div>
      <div class="orb-status-actions">
        <button type="button" class="orb-status-link" @click="open = false; emit('view-today')">{{ t('orbStatusViewToday') }}</button>
      </div>
    </div>
  </div>
</template>
