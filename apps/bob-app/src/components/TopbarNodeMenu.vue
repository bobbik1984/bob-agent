<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { checkPath, pathState } from '../path-health.mjs';
import { nodeLabel } from '../conversation-directory.mjs';
import { kernelBridge } from '../native-bridge.mjs';

const props = defineProps({
  devicePaired: { type: Boolean, default: false },
  deviceOnline: { type: Boolean, default: false },
  deviceSyncPhase: { type: String, default: '' },
  homeFault: { type: [String, Object, Boolean], default: null },
  remoteConversation: { type: Object, default: null },
  connectionTarget: { type: Object, default: () => ({ kind: 'local' }) },
  connectionLabel: { type: String, default: '' },
  nodes: { type: Array, default: () => [] },
  activeRuns: { type: Array, default: () => [] },
  contextKey: { type: String, default: '' },
});

const emit = defineEmits(['refresh', 'manage-nodes']);

const { t } = useI18n();
const open = ref(false);
const triggerRef = ref(null);
const popoverRef = ref(null);
const probing = ref(false);

const isPrimaryOnline = computed(
  () => (props.deviceOnline || Boolean(props.remoteConversation)) && props.deviceSyncPhase !== 'offline',
);
const isPrimaryChecking = computed(
  () => props.deviceSyncPhase === 'checking' || props.deviceSyncPhase === 'syncing',
);
const primaryStatusText = computed(() => {
  if (isPrimaryChecking.value) return t('nodeStatusSyncing');
  if (isPrimaryOnline.value) return t('nodeStatusConnected');
  return t('nodeStatusOffline');
});
const primaryDotClass = computed(() => {
  if (isPrimaryChecking.value) return 'checking';
  if (isPrimaryOnline.value) return 'online';
  return 'offline';
});

const enabledNodes = computed(() => (props.nodes || []).filter(n => n && n.enabled !== false));

function nodeStatusKey(node) {
  if (!node || node.enabled === false) return 'disabled';
  const st = pathState(node);
  if (st === 'readable') return 'online';
  if (st === 'checking') return 'checking';
  if (st === 'failed') return 'offline';
  return 'unverified';
}

function nodeStatusLabel(node) {
  const key = nodeStatusKey(node);
  if (key === 'online') return t('nodeStatusOnline');
  if (key === 'checking') return t('nodeStatusChecking');
  if (key === 'offline') return t('nodeStatusOffline');
  if (key === 'disabled') return t('nodeStatusDisabled');
  return t('nodeStatusUnverified');
}

function nodeDotClass(node) {
  const key = nodeStatusKey(node);
  if (key === 'online') return 'online';
  if (key === 'checking') return 'checking';
  if (key === 'offline' || key === 'disabled') return 'offline';
  return 'unknown';
}

function nodeRunningCount(node) {
  if (!node?.id) return 0;
  return (props.activeRuns || []).filter(r => r && r.connection_id === node.id).length;
}

function cleanNodeUrl(node) {
  const raw = String(node?.baseUrl || node?.url || '').trim();
  if (!raw) return '';
  return raw.replace(/^https?:\/\//i, '').replace(/\/+$/, '');
}

const onlineCount = computed(() => enabledNodes.value.filter(n => pathState(n) === 'readable').length);

async function probeNodes({ force = false } = {}) {
  const targets = enabledNodes.value.filter(n => force || pathState(n) === 'unverified');
  if (!targets.length || typeof kernelBridge?.dshList !== 'function') return;
  probing.value = true;
  try {
    await Promise.allSettled(targets.map(n => checkPath(n, kernelBridge)));
  } finally {
    probing.value = false;
  }
}

function toggle() {
  open.value = !open.value;
  if (open.value) {
    void probeNodes({ force: false });
  }
}

function handleRefresh() {
  emit('refresh');
  void probeNodes({ force: true });
}

function handleManageNodes() {
  open.value = false;
  emit('manage-nodes');
}

watch(() => props.contextKey, () => {
  open.value = false;
});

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
  <div class="topbar-node-menu">
    <button
      ref="triggerRef"
      type="button"
      class="device-indicator"
      :class="{
        paired: devicePaired || Boolean(remoteConversation),
        online: isPrimaryOnline,
        checking: deviceSyncPhase === 'checking',
        syncing: deviceSyncPhase === 'syncing',
        synced: deviceSyncPhase === 'synced',
        unconfirmed: deviceSyncPhase === 'offline' || (!remoteConversation && (Boolean(homeFault) || (devicePaired && !deviceOnline && deviceSyncPhase !== 'checking'))),
      }"
      :aria-label="t('nodeMenuAria')"
      :aria-expanded="open"
      :title="connectionLabel"
      @click="toggle"
    >
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <template v-if="connectionTarget.kind === 'server'">
          <rect x="3" y="3" width="18" height="7" rx="2" /><rect x="3" y="14" width="18" height="7" rx="2" /><path d="M6 6.5h2M6 17.5h2" />
        </template>
        <template v-else-if="connectionTarget.kind === 'home'">
          <path d="m3 10 9-7 9 7M5 9v12h14V9M9 21v-7h6v7" />
        </template>
        <template v-else><circle cx="12" cy="12" r="8" /><path d="M8 12h8M12 8v8" /></template>
      </svg>
      <span class="device-dot" aria-hidden="true"></span>
    </button>
    <div v-if="open" ref="popoverRef" class="node-status-popover" role="dialog" :aria-label="t('nodeMenuAria')">
      <div class="node-pop-section">
        <div class="node-pop-head">
          <span>{{ t('nodeMenuPrimaryTitle') }}</span>
          <button type="button" class="node-pop-refresh-btn" :disabled="probing" @click="handleRefresh">
            {{ t('nodeMenuRefreshNow') }}
          </button>
        </div>
        <div class="node-pop-row">
          <span class="node-pop-dot" :class="primaryDotClass" aria-hidden="true"></span>
          <div class="node-pop-main">
            <strong>{{ connectionLabel || t('defaultAssistant') }}</strong>
          </div>
          <span class="node-pop-tag" :class="primaryDotClass">{{ primaryStatusText }}</span>
        </div>
      </div>
      <div class="node-pop-section">
        <div class="node-pop-head">
          <span>{{ t('nodeMenuBoundTitle') }}</span>
          <span v-if="enabledNodes.length">{{ t('nodeMenuSummary', { online: onlineCount, total: enabledNodes.length }) }}</span>
        </div>
        <p v-if="!(nodes || []).length" class="node-pop-empty">{{ t('nodeMenuEmptyBound') }}</p>
        <div v-for="node in nodes" :key="node.id" class="node-pop-row">
          <span class="node-pop-dot" :class="nodeDotClass(node)" aria-hidden="true"></span>
          <div class="node-pop-main">
            <strong>{{ nodeLabel(node) }}</strong>
            <small v-if="nodeRunningCount(node) > 0" class="node-pop-running">{{ t('nodeRunningCount', { count: nodeRunningCount(node) }) }}</small>
            <small v-else-if="cleanNodeUrl(node)">{{ cleanNodeUrl(node) }}</small>
          </div>
          <span class="node-pop-tag" :class="nodeDotClass(node)">{{ nodeStatusLabel(node) }}</span>
        </div>
      </div>
      <button type="button" class="node-pop-manage-btn" @click="handleManageNodes">{{ t('nodeMenuManageAction') }}</button>
    </div>
  </div>
</template>
