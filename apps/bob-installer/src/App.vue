<template>
  <div class="installer-root" @mousedown="startDrag">
    <button
      v-show="!showCancelDialog"
      type="button"
      class="close-btn"
      :aria-label="copy.close"
      @mousedown.stop
      @click="handleClose"
    >
      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <line x1="18" y1="6" x2="6" y2="18" />
        <line x1="6" y1="6" x2="18" y2="18" />
      </svg>
    </button>

    <div class="installer-card">
      <!-- 4-Layer Progressive Brand Logo Reveal -->
      <div class="wizard-logo" aria-hidden="true">
        <div class="logo-layer visible" style="-webkit-mask-image: url(/bob_.svg); mask-image: url(/bob_.svg)" />
        <div class="logo-layer" :class="{ visible: step >= 1 }" style="-webkit-mask-image: url(/bob_b.svg); mask-image: url(/bob_b.svg)" />
        <div class="logo-layer" :class="{ visible: step >= 2 }" style="-webkit-mask-image: url(/bob_bo.svg); mask-image: url(/bob_bo.svg)" />
        <div class="logo-layer" :class="{ visible: step >= 3 }" style="-webkit-mask-image: url(/bob_bob.svg); mask-image: url(/bob_bob.svg)" />
      </div>

      <div class="wizard-body">
        <!-- Step 1: Install Mode & Directory -->
        <div v-if="step === 1" class="page page-center animate-fade-in">
          <div class="version-tag">{{ versionTag }}</div>
          <div class="mode-toggle" role="radiogroup">
            <button
              type="button"
              class="mode-pill"
              :class="{ active: !portableMode }"
              @click="setMode(false)"
            >
              {{ copy.modeStandard }}
            </button>
            <button
              type="button"
              class="mode-pill"
              :class="{ active: portableMode }"
              @click="setMode(true)"
            >
              {{ copy.modePortable }}
            </button>
          </div>
          <div class="workspace-row">
            <div class="workspace-input" :class="{ filled: installDir }" :title="installDir" @click="selectDir">
              {{ installDir || copy.chooseDir }}
            </div>
            <button type="button" class="workspace-btn" @click="selectDir">...</button>
          </div>
          <div class="mode-hint">
            {{ portableMode ? copy.hintPortable : copy.hintStandard }}
          </div>
        </div>

        <!-- Step 2: Installing -->
        <div v-if="step === 2" class="page page-center animate-fade-in">
          <div class="progress-text">{{ statusText }}</div>
          <div class="progress-bar-track">
            <div class="progress-bar-fill" :style="{ width: progress + '%' }" />
          </div>
          <div class="progress-percent">{{ progress }}%</div>
          <div v-if="errorMsg" class="error-text">{{ errorMsg }}</div>
        </div>

        <!-- Step 3: Done -->
        <div v-if="step === 3" class="page page-center animate-fade-in">
          <div class="done-text">{{ portableMode ? copy.donePortable : copy.doneStandard }}</div>
          <div class="mode-hint">{{ installDir }}</div>
        </div>
      </div>

      <!-- Navigation -->
      <div class="wizard-nav">
        <button v-if="step === 2 && errorMsg" type="button" class="nav-arrow" :aria-label="copy.back" @click="resetToStep1">
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="15 18 9 12 15 6" />
          </svg>
        </button>
        <div class="nav-spacer" />
        <button
          v-if="step === 1"
          type="button"
          class="nav-arrow nav-launch"
          :disabled="!installDir"
          :aria-label="copy.startInstall"
          @click="startInstall"
        >
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="9 18 15 12 9 6" />
          </svg>
        </button>
        <button
          v-if="step === 3"
          type="button"
          class="nav-arrow nav-launch nav-rocket"
          :aria-label="copy.launchBob"
          @click="launchBob"
        >
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09z" />
            <path d="m12 15-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2z" />
            <path d="M9 12H4s.55-3.03 2-4c1.62-1.08 5 0 5 0" />
            <path d="M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5" />
          </svg>
        </button>
      </div>
    </div>

    <Transition name="fade">
      <div v-if="showCancelDialog" class="cancel-overlay" @mousedown.stop>
        <div class="cancel-dialog">
          <p class="cancel-text">{{ copy.cancelTitle }}</p>
          <p class="cancel-hint">{{ copy.cancelHint }}</p>
          <div class="cancel-actions">
            <button type="button" class="cancel-btn cancel-btn-continue" @click="showCancelDialog = false">
              {{ copy.continueInstall }}
            </button>
            <button type="button" class="cancel-btn cancel-btn-quit" @click="closeWindow">
              {{ copy.quitInstall }}
            </button>
          </div>
        </div>
      </div>
    </Transition>
  </div>
</template>

<script setup>
import { computed, onMounted, ref } from 'vue';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';

const isEn = String(navigator.language || '').toLowerCase().startsWith('en');
const copy = computed(() =>
  isEn
    ? {
        close: 'Close',
        modeStandard: 'Standard Install',
        modePortable: 'Portable Folder',
        chooseDir: 'Choose install folder...',
        hintStandard: 'Creates shortcuts & uninstall entry; no admin rights needed',
        hintPortable: 'Zero registry writes; data & cache stay inside ./bob-data',
        extracting: 'Extracting files...',
        creatingShortcuts: 'Creating shortcuts...',
        finishingPortable: 'Configuring portable data folder...',
        doneStep: 'Completed!',
        doneStandard: 'Installation Complete',
        donePortable: 'Portable Folder Ready',
        startInstall: 'Start Install',
        launchBob: 'Launch Bob',
        back: 'Back',
        cancelTitle: 'Installation is in progress. Quit anyway?',
        cancelHint: 'Already extracted files will remain on disk',
        continueInstall: 'Continue',
        quitInstall: 'Quit',
      }
    : {
        close: '关闭',
        modeStandard: '标准安装',
        modePortable: '绿色便携',
        chooseDir: '选择安装目录...',
        hintStandard: '创建快捷方式与卸载入口，无需管理员权限',
        hintPortable: '不写注册表，全部数据与缓存随程序存于 ./bob-data',
        extracting: '正在解压文件...',
        creatingShortcuts: '正在创建快捷方式...',
        finishingPortable: '正在初始化便携数据目录...',
        doneStep: '完成！',
        doneStandard: '安装完成',
        donePortable: '绿色便携目录已就绪',
        startInstall: '开始安装',
        launchBob: '启动 Bob',
        back: '返回',
        cancelTitle: '安装正在进行中，确定要退出吗？',
        cancelHint: '已解压的文件不会被清理',
        continueInstall: '继续安装',
        quitInstall: '退出安装',
      },
);

const step = ref(1);
const versionTag = ref('v1.0.2');
const portableMode = ref(false);
const installDir = ref('');
const progress = ref(0);
const statusText = ref(copy.value.extracting);
const errorMsg = ref('');
const showCancelDialog = ref(false);

onMounted(async () => {
  try {
    versionTag.value = await invoke('get_app_version');
  } catch {
    // Keep default version tag.
  }
  installDir.value = await invoke('get_default_install_dir', { portable: false });

  await listen('install-progress', event => {
    progress.value = Number(event.payload) || 0;
    if (progress.value >= 100) {
      statusText.value = portableMode.value ? copy.value.finishingPortable : copy.value.creatingShortcuts;
    }
  });
});

async function setMode(isPortable) {
  portableMode.value = isPortable;
  installDir.value = await invoke('get_default_install_dir', { portable: isPortable });
}

async function selectDir() {
  const dir = await invoke('select_install_dir', { portable: portableMode.value });
  if (dir) installDir.value = dir;
}

async function startInstall() {
  errorMsg.value = '';
  progress.value = 0;
  statusText.value = copy.value.extracting;
  step.value = 2;
  try {
    await invoke('install', { installDir: installDir.value, portable: portableMode.value });
    progress.value = 100;
    statusText.value = copy.value.doneStep;
    setTimeout(() => {
      step.value = 3;
    }, 500);
  } catch (e) {
    errorMsg.value = String(e);
  }
}

function resetToStep1() {
  errorMsg.value = '';
  progress.value = 0;
  step.value = 1;
}

async function launchBob() {
  try {
    await invoke('launch_bob', { installDir: installDir.value });
  } catch (e) {
    errorMsg.value = String(e);
  }
  await closeWindow();
}

function handleClose() {
  if (step.value === 2 && !errorMsg.value) {
    showCancelDialog.value = true;
  } else {
    closeWindow();
  }
}

async function closeWindow() {
  const win = getCurrentWindow();
  await win.close();
}

async function startDrag(e) {
  if (e.target.closest('button') || e.target.closest('.workspace-input')) return;
  const win = getCurrentWindow();
  await win.startDragging();
}
</script>

<style>
*,
*::before,
*::after {
  margin: 0;
  padding: 0;
  box-sizing: border-box;
}

:root {
  color-scheme: dark;
  --bg-root: #0c0c0c;
  --bg-secondary: #1c1c1c;
  --bg-hover: #2c2c2c;
  --border-color: rgba(255, 255, 255, 0.12);
  --text-primary: #e8e8e8;
  --text-secondary: #a0a0a0;
  --text-tertiary: #6a6a6a;
  --user-accent: #2776bb;
  --user-accent-soft: rgba(39, 118, 187, 0.16);
  --user-accent-glow: rgba(39, 118, 187, 0.45);
  --color-error: #ef4444;
  --color-error-soft: rgba(239, 68, 68, 0.14);
  --color-error-border: rgba(239, 68, 68, 0.35);
  --overlay-scrim: rgba(0, 0, 0, 0.58);
  --shimmer-glint: rgba(255, 255, 255, 0.28);
  --font-sans: 'Inter', 'PingFang SC', 'Noto Sans SC', -apple-system, BlinkMacSystemFont, sans-serif;
}

html, body {
  height: 100%;
  margin: 0;
  background: transparent;
  font-family: var(--font-sans);
  -webkit-font-smoothing: antialiased;
  overflow: hidden;
  user-select: none;
}

#app {
  height: 100%;
}

.installer-root {
  height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  position: relative;
}

.installer-card {
  width: 100%;
  height: 100%;
  padding: 44px 44px 28px;
  background: var(--bg-root);
  border: 1px solid var(--border-color);
  border-radius: 16px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
}

.wizard-logo {
  position: relative;
  width: 120px;
  height: 76px;
  margin: 0 auto 28px;
  flex-shrink: 0;
}

.logo-layer {
  position: absolute;
  inset: 0;
  background-color: var(--text-primary);
  -webkit-mask-size: contain;
  mask-size: contain;
  -webkit-mask-repeat: no-repeat;
  mask-repeat: no-repeat;
  -webkit-mask-position: center;
  mask-position: center;
  opacity: 0;
  transition: opacity 0.8s ease;
}

.logo-layer.visible {
  opacity: 1;
}

.wizard-body {
  width: 100%;
  min-height: 152px;
  display: flex;
  flex-direction: column;
  justify-content: center;
}

.page {
  width: 100%;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.page-center {
  justify-content: center;
  align-items: center;
}

.version-tag {
  font-size: 12.5px;
  color: var(--text-tertiary);
  letter-spacing: 1px;
}

.mode-toggle {
  display: inline-flex;
  padding: 3px;
  border-radius: 999px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-color);
  gap: 2px;
}

.mode-pill {
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font: inherit;
  font-size: 12px;
  font-weight: 500;
  padding: 4px 12px;
  border-radius: 999px;
  cursor: pointer;
  transition: all 0.18s ease;
}

.mode-pill.active {
  background: var(--user-accent-soft);
  color: var(--text-primary);
}

.workspace-row {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
}

.workspace-input {
  flex: 1;
  padding: 11px 14px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-color);
  border-radius: 8px;
  color: var(--text-tertiary);
  font-size: 12.5px;
  cursor: pointer;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: border-color 0.2s;
}

.workspace-input.filled { color: var(--text-primary); }
.workspace-input:hover { border-color: var(--user-accent); }

.workspace-btn {
  padding: 10px 14px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-color);
  border-radius: 8px;
  color: var(--text-secondary);
  font-size: 15px;
  font-weight: 700;
  letter-spacing: 2px;
  cursor: pointer;
  transition: all 0.2s;
}

.workspace-btn:hover {
  background: var(--bg-hover);
  border-color: var(--user-accent);
  color: var(--user-accent);
}

.mode-hint {
  font-size: 11.5px;
  color: var(--text-tertiary);
  text-align: center;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.progress-text {
  font-size: 14px;
  color: var(--text-secondary);
}

.progress-bar-track {
  width: 100%;
  height: 6px;
  background: var(--bg-secondary);
  border-radius: 3px;
  overflow: hidden;
  position: relative;
}

.progress-bar-fill {
  height: 100%;
  background: var(--user-accent);
  border-radius: 3px;
  transition: width 0.3s ease;
  box-shadow: 0 0 12px var(--user-accent-glow);
  position: relative;
}

.progress-bar-fill::after {
  content: '';
  position: absolute;
  inset: 0;
  background: linear-gradient(90deg, transparent, var(--shimmer-glint), transparent);
  animation: shimmer 1.5s infinite;
}

@keyframes shimmer {
  0%   { transform: translateX(-100%); }
  100% { transform: translateX(100%); }
}

.progress-percent {
  font-size: 12px;
  color: var(--text-tertiary);
}

.error-text {
  font-size: 12px;
  color: var(--color-error);
  text-align: center;
  word-break: break-word;
}

.done-text {
  font-size: 18px;
  font-weight: 500;
  color: var(--text-primary);
  letter-spacing: 1px;
}

.wizard-nav {
  width: 100%;
  display: flex;
  align-items: center;
  margin-top: 28px;
  min-height: 40px;
}

.nav-spacer { flex: 1; }

.nav-arrow {
  width: 40px;
  height: 40px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  border: 1px solid var(--border-color);
  border-radius: 50%;
  color: var(--text-secondary);
  cursor: pointer;
  transition: all 0.2s;
}

.nav-arrow:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
  border-color: var(--user-accent);
}

.nav-launch {
  color: var(--user-accent);
  border-color: var(--user-accent);
}

.nav-launch:hover {
  background: var(--user-accent-soft);
}

.nav-rocket {
  animation: rocketGlow 2s ease-in-out infinite;
}

@keyframes rocketGlow {
  0%, 100% { box-shadow: 0 0 8px var(--user-accent-soft); }
  50%      { box-shadow: 0 0 20px var(--user-accent-glow); }
}

.animate-fade-in {
  animation: fadeIn 0.3s ease;
}

@keyframes fadeIn {
  from { opacity: 0; transform: translateY(8px); }
  to   { opacity: 1; transform: translateY(0); }
}

.close-btn {
  position: absolute;
  top: 10px;
  right: 10px;
  z-index: 100;
  width: 28px;
  height: 28px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  border: none;
  border-radius: 4px;
  color: var(--text-tertiary);
  cursor: pointer;
  opacity: 0;
  transition: all 0.25s ease;
}

.installer-root:hover .close-btn {
  opacity: 0.38;
}

.close-btn:hover {
  opacity: 1 !important;
  background: var(--color-error-soft);
  color: var(--color-error);
}

.cancel-overlay {
  position: absolute;
  inset: 0;
  z-index: 200;
  border-radius: 16px;
  background: var(--overlay-scrim);
  backdrop-filter: blur(6px);
  display: flex;
  align-items: center;
  justify-content: center;
}

.cancel-dialog {
  padding: 26px 30px;
  background: var(--bg-secondary);
  border: 1px solid var(--border-color);
  border-radius: 10px;
  text-align: center;
}

.cancel-text {
  font-size: 14px;
  color: var(--text-primary);
  margin-bottom: 6px;
}

.cancel-hint {
  font-size: 12px;
  color: var(--text-tertiary);
  margin-bottom: 18px;
}

.cancel-actions {
  display: flex;
  gap: 12px;
  justify-content: center;
}

.cancel-btn {
  padding: 8px 20px;
  border-radius: 6px;
  font-size: 13px;
  font-family: var(--font-sans);
  cursor: pointer;
  border: 1px solid var(--border-color);
  transition: all 0.2s;
}

.cancel-btn-continue {
  background: transparent;
  color: var(--text-secondary);
}

.cancel-btn-continue:hover {
  background: var(--bg-hover);
  color: var(--text-primary);
  border-color: var(--user-accent);
}

.cancel-btn-quit {
  background: var(--color-error-soft);
  color: var(--color-error);
  border-color: var(--color-error-border);
}

.fade-enter-active,
.fade-leave-active {
  transition: opacity 0.2s ease;
}

.fade-enter-from,
.fade-leave-to {
  opacity: 0;
}
</style>
