<script setup>
import { inject, onMounted, onUnmounted, ref } from 'vue';
import {
  acquireFramelessClass,
  isDesktopTauriWindow,
  isInteractiveDragTarget,
  releaseFramelessClass,
} from '../desktop-window-controls.mjs';

const { t } = inject('bobAppShell');

const isDesktop = ref(isDesktopTauriWindow());
const isMaximized = ref(false);
const rootEl = ref(null);

let appWindow = null;
let dragBarEl = null;
let unlistenResize = null;
let mountedFrameless = false;

function handleDragMouseDown(event) {
  if (!appWindow || event.button !== 0 || isInteractiveDragTarget(event.target)) {
    return;
  }
  if (event.detail === 2) {
    void appWindow.toggleMaximize?.().catch(() => {});
  } else {
    void appWindow.startDragging?.().catch(() => {});
  }
}

onMounted(async () => {
  if (!isDesktop.value) return;
  if (typeof document !== 'undefined') {
    mountedFrameless = true;
    acquireFramelessClass(document);
  }
  try {
    const mod = await import('@tauri-apps/api/window');
    appWindow = mod.getCurrentWindow?.() || null;
    if (!appWindow) return;
    isMaximized.value = await appWindow.isMaximized?.().catch(() => false);
    if (typeof appWindow.onResized === 'function') {
      unlistenResize = await appWindow
        .onResized(async () => {
          if (!appWindow) return;
          isMaximized.value = await appWindow.isMaximized?.().catch(() => false);
        })
        .catch(() => null);
    }
    dragBarEl = rootEl.value?.closest('[data-window-drag-bar], header.topbar') || null;
    dragBarEl?.addEventListener('mousedown', handleDragMouseDown);
  } catch {
    // Non-Tauri browser preview safely ignores window APIs
  }
});

onUnmounted(() => {
  dragBarEl?.removeEventListener('mousedown', handleDragMouseDown);
  dragBarEl = null;
  if (typeof unlistenResize === 'function') {
    unlistenResize();
    unlistenResize = null;
  }
  if (mountedFrameless && typeof document !== 'undefined') {
    releaseFramelessClass(document);
    mountedFrameless = false;
  }
});

function handleMinimize() {
  void appWindow?.minimize?.().catch(() => {});
}

function handleToggleMaximize() {
  void appWindow?.toggleMaximize?.().catch(() => {});
}

function handleClose() {
  void appWindow?.close?.().catch(() => {});
}
</script>

<template>
  <div v-if="isDesktop" ref="rootEl" class="ux2-window-controls" data-no-drag>
    <button
      type="button"
      class="ux2-win-btn"
      :aria-label="t('ux2WindowMinimize')"
      :title="t('ux2WindowMinimize')"
      @click="handleMinimize"
    >
      <svg viewBox="0 0 12 12" aria-hidden="true">
        <path d="M2 6h8" />
      </svg>
    </button>
    <button
      type="button"
      class="ux2-win-btn"
      :aria-label="t(isMaximized ? 'ux2WindowRestore' : 'ux2WindowMaximize')"
      :title="t(isMaximized ? 'ux2WindowRestore' : 'ux2WindowMaximize')"
      @click="handleToggleMaximize"
    >
      <svg v-if="isMaximized" viewBox="0 0 12 12" aria-hidden="true">
        <rect x="2.5" y="3.5" width="6" height="6" rx="0.8" />
        <path d="M4.5 3.5V2.5h5v5h-1" />
      </svg>
      <svg v-else viewBox="0 0 12 12" aria-hidden="true">
        <rect x="2.5" y="2.5" width="7" height="7" rx="0.8" />
      </svg>
    </button>
    <button
      type="button"
      class="ux2-win-btn ux2-win-close"
      :aria-label="t('ux2WindowClose')"
      :title="t('ux2WindowClose')"
      @click="handleClose"
    >
      <svg viewBox="0 0 12 12" aria-hidden="true">
        <path d="M2.5 2.5 9.5 9.5M9.5 2.5 2.5 9.5" />
      </svg>
    </button>
  </div>
</template>

<style scoped>
.ux2-window-controls {
  display: inline-flex;
  align-items: center;
  gap: 0.15rem;
  margin-left: 0.25rem;
  flex-shrink: 0;
}

.ux2-win-btn {
  width: 2rem;
  height: 1.75rem;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  transition: background-color 0.15s ease, color 0.15s ease;
}

.ux2-win-btn svg {
  width: 0.72rem;
  height: 0.72rem;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.35;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.ux2-win-btn:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.ux2-win-close:hover {
  background: var(--color-error);
  color: var(--text-on-accent);
}
</style>
