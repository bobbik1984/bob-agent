<script setup>
import { computed, inject, ref } from 'vue';
import DesktopWindowControls from './DesktopWindowControls.vue';
import JarvisOrb from './JarvisOrb.vue';
import {
  hasAnyConfiguredModelKey,
  isDesktopTauriWindow,
  loadDesktopWelcomeDismissed,
  saveDesktopWelcomeDismissed,
  shouldShowDesktopWelcome,
} from '../desktop-window-controls.mjs';

const FEATURED_PROVIDER_IDS = ['deepseek', 'gemini', 'openai', 'anthropic', 'openrouter'];

const {
  t,
  locale,
  theme,
  getProviderLogo,
  loading,
  homeConfigured,
  modelHub,
  keyInputs,
  providerBusy,
  saveProviderKey,
  selectRoleModel,
  settingsOpen,
  settingsTab,
  settingsView,
  openSettings,
} = inject('bobAppShell');

const isDesktopTauri = isDesktopTauriWindow();
const dismissed = ref(loadDesktopWelcomeDismissed());
const step = ref(1);
const selectedProviderId = ref('deepseek');
const welcomeError = ref(false);

const visible = computed(() =>
  shouldShowDesktopWelcome({
    isDesktopTauri,
    loading: Boolean(loading?.value),
    hasConfiguredProvider: hasAnyConfiguredModelKey(modelHub?.value?.configured_keys),
    homeConfigured: Boolean(homeConfigured?.value),
    dismissed: dismissed.value,
  }),
);

const featuredProviders = computed(() => {
  const catalogProviders = modelHub?.value?.registry?.providers || [];
  return FEATURED_PROVIDER_IDS.map(id => {
    const found = catalogProviders.find(p => p.id === id);
    return found || { id, name: id.toUpperCase(), models: [] };
  });
});

const selectedProvider = computed(
  () =>
    featuredProviders.value.find(p => p.id === selectedProviderId.value) ||
    featuredProviders.value[0],
);

const canSaveSelectedKey = computed(() => {
  const id = selectedProvider.value?.id;
  if (!id || providerBusy?.value) return false;
  return Boolean(String(keyInputs?.[id] || '').trim());
});

function setLocale(next) {
  if (locale) locale.value = next;
}

function setTheme(next) {
  if (theme) theme.value = next;
}

function dismissWelcome() {
  saveDesktopWelcomeDismissed(true);
  dismissed.value = true;
}

async function handleSaveKey() {
  const prov = selectedProvider.value;
  if (!prov || !canSaveSelectedKey.value) return;
  welcomeError.value = false;
  const saved = await saveProviderKey?.(prov.id);
  if (!saved) {
    welcomeError.value = true;
    return;
  }
  const firstModel = (prov.models || []).find(m => m && !m.hidden) || prov.models?.[0];
  if (firstModel && selectRoleModel) {
    const assigned = await selectRoleModel('main', prov, firstModel);
    if (assigned === false) {
      welcomeError.value = true;
      return;
    }
  }
  dismissWelcome();
}

function handleConnectHome() {
  dismissWelcome();
  if (typeof openSettings === 'function') {
    void openSettings({ tab: 'connection' });
    return;
  }
  if (settingsView) settingsView.value = 'home';
  if (settingsTab) settingsTab.value = 'connection';
  if (settingsOpen) settingsOpen.value = true;
}
</script>

<template>
  <section
    v-if="visible"
    class="ux2-welcome-overlay"
    role="dialog"
    aria-modal="true"
    :aria-label="t('ux2WelcomeTitle')"
  >
    <div class="ux2-welcome-dragbar" data-window-drag-bar>
      <span class="ux2-welcome-brand">{{ t('brand') }}</span>
      <DesktopWindowControls />
    </div>

    <div class="ux2-welcome-stage">
      <template v-if="step === 1">
        <div class="ux2-orb-wrap">
          <JarvisOrb size="hero" mood="idle" />
        </div>
        <h1 class="ux2-welcome-title">{{ t('ux2WelcomeTitle') }}</h1>
        <p class="ux2-welcome-subtitle">{{ t('ux2WelcomeSubtitle') }}</p>

        <div class="ux2-pref-row">
          <div class="ux2-pref-group">
            <span class="ux2-pref-label">{{ t('ux2WelcomeLangLabel') }}</span>
            <div class="ux2-seg-control">
              <button
                type="button"
                class="ux2-seg-btn"
                :class="{ active: locale === 'zh-CN' }"
                @click="setLocale('zh-CN')"
              >
                中文
              </button>
              <button
                type="button"
                class="ux2-seg-btn"
                :class="{ active: locale === 'en-US' }"
                @click="setLocale('en-US')"
              >
                English
              </button>
            </div>
          </div>

          <div class="ux2-pref-group">
            <span class="ux2-pref-label">{{ t('ux2WelcomeThemeLabel') }}</span>
            <div class="ux2-seg-control">
              <button
                type="button"
                class="ux2-seg-btn"
                :class="{ active: theme === 'system' }"
                @click="setTheme('system')"
              >
                {{ t('ux2WelcomeThemeSystem') }}
              </button>
              <button
                type="button"
                class="ux2-seg-btn"
                :class="{ active: theme === 'light' }"
                @click="setTheme('light')"
              >
                {{ t('ux2WelcomeThemeLight') }}
              </button>
              <button
                type="button"
                class="ux2-seg-btn"
                :class="{ active: theme === 'dark' }"
                @click="setTheme('dark')"
              >
                {{ t('ux2WelcomeThemeDark') }}
              </button>
            </div>
          </div>
        </div>

        <div class="ux2-cta-stack">
          <button type="button" class="ux2-primary-btn" @click="step = 2">
            {{ t('ux2WelcomeContinueBtn') }}
          </button>
          <button type="button" class="ux2-quiet-btn" @click="dismissWelcome">
            {{ t('ux2WelcomeSkipOfflineBtn') }}
          </button>
        </div>
      </template>

      <template v-else>
        <h2 class="ux2-welcome-title">{{ t('ux2WelcomeStep2Title') }}</h2>
        <p class="ux2-welcome-subtitle">{{ t('ux2WelcomeStep2Subtitle') }}</p>

        <div class="ux2-provider-grid">
          <button
            v-for="prov in featuredProviders"
            :key="prov.id"
            type="button"
            class="ux2-provider-chip"
            :class="{ active: selectedProviderId === prov.id }"
            @click="selectedProviderId = prov.id"
          >
            <img :src="getProviderLogo(prov.id)" alt="" class="ux2-provider-logo" />
            <span>{{ prov.name }}</span>
          </button>
        </div>

        <form v-if="selectedProvider" class="ux2-key-card" @submit.prevent="handleSaveKey">
          <input
            v-model="keyInputs[selectedProvider.id]"
            type="password"
            autocomplete="off"
            class="ux2-key-input"
            :placeholder="t('ux2WelcomeApiKeyPlaceholder', { provider: selectedProvider.name })"
            @input="welcomeError = false"
          />
          <p v-if="welcomeError" class="ux2-welcome-error" role="alert">
            {{ t('ux2WelcomeSaveError') }}
          </p>
          <button
            type="submit"
            class="ux2-primary-btn"
            :disabled="!canSaveSelectedKey"
          >
            {{ t(providerBusy ? 'ux2WelcomeSavingBtn' : 'ux2WelcomeSaveKeyBtn') }}
          </button>
        </form>

        <button type="button" class="ux2-home-link-card" @click="handleConnectHome">
          {{ t('ux2WelcomeConnectHomeBtn') }}
        </button>

        <div class="ux2-footer-links">
          <button type="button" class="ux2-quiet-btn" @click="step = 1">
            {{ t('ux2WelcomeBackBtn') }}
          </button>
          <button type="button" class="ux2-quiet-btn" @click="dismissWelcome">
            {{ t('ux2WelcomeSkipLaterBtn') }}
          </button>
        </div>
      </template>
    </div>
  </section>
</template>

<style scoped>
.ux2-welcome-overlay {
  position: fixed;
  inset: 0;
  z-index: 60;
  display: flex;
  flex-direction: column;
  background: var(--bg-root);
  border: 1px solid var(--line);
}

.ux2-welcome-dragbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  min-height: 2.6rem;
  padding: 0.25rem 0.35rem 0.25rem 1rem;
  user-select: none;
}

.ux2-welcome-brand {
  font-size: var(--text-sm);
  font-weight: 600;
  color: var(--text-secondary);
  letter-spacing: 0.02em;
}

.ux2-welcome-stage {
  flex: 1;
  min-height: 0;
  width: min(100%, 30rem);
  margin: auto;
  padding: 1.5rem 1.25rem 2.5rem;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  text-align: center;
  gap: 0.9rem;
}

.ux2-orb-wrap {
  margin-bottom: 0.25rem;
}

.ux2-welcome-title {
  margin: 0;
  font-size: 1.35rem;
  font-weight: 600;
  color: var(--text-primary);
}

.ux2-welcome-subtitle {
  margin: 0;
  max-width: 24rem;
  font-size: var(--text-sm);
  line-height: 1.5;
  color: var(--text-secondary);
}

.ux2-pref-row {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 0.75rem 1.15rem;
  margin-top: 0.35rem;
}

.ux2-pref-group {
  display: flex;
  align-items: center;
  gap: 0.45rem;
}

.ux2-pref-label {
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.ux2-seg-control {
  display: inline-flex;
  padding: 0.18rem;
  gap: 0.15rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-pill);
  background: var(--bg-secondary);
}

.ux2-seg-btn {
  border: none;
  border-radius: var(--radius-pill);
  padding: 0.25rem 0.65rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  background: transparent;
  cursor: pointer;
}

.ux2-seg-btn.active {
  background: var(--bg-primary);
  color: var(--text-primary);
  font-weight: 600;
  box-shadow: var(--shadow);
}

.ux2-cta-stack {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 0.5rem;
  width: 100%;
  max-width: 18rem;
  margin-top: 0.45rem;
}

.ux2-primary-btn {
  width: 100%;
  min-height: 2.35rem;
  padding: 0.45rem 1rem;
  border: 1px solid var(--accent-primary);
  border-radius: var(--radius-pill);
  background: var(--accent-primary);
  color: var(--text-on-accent);
  font-size: var(--text-sm);
  font-weight: 600;
  cursor: pointer;
}

.ux2-primary-btn:disabled {
  opacity: 0.45;
  cursor: default;
}

.ux2-quiet-btn {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: var(--text-xs);
  padding: 0.3rem 0.6rem;
  cursor: pointer;
}

.ux2-quiet-btn:hover {
  color: var(--text-primary);
}

.ux2-provider-grid {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 0.45rem;
  margin-top: 0.25rem;
}

.ux2-provider-chip {
  display: inline-flex;
  align-items: center;
  gap: 0.4rem;
  padding: 0.38rem 0.72rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-pill);
  background: var(--bg-secondary);
  color: var(--text-primary);
  font-size: var(--text-xs);
  cursor: pointer;
}

.ux2-provider-chip.active {
  border-color: var(--accent-primary);
  background: var(--accent-soft);
}

.ux2-provider-logo {
  width: 0.95rem;
  height: 0.95rem;
  object-fit: contain;
}

.ux2-key-card {
  width: 100%;
  max-width: 22rem;
  display: flex;
  flex-direction: column;
  gap: 0.55rem;
}

.ux2-key-input {
  width: 100%;
  padding: 0.55rem 0.85rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-sm);
}

.ux2-home-link-card {
  width: 100%;
  max-width: 22rem;
  padding: 0.5rem 0.85rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-secondary);
  color: var(--text-primary);
  font-size: var(--text-xs);
  cursor: pointer;
}

.ux2-home-link-card:hover {
  background: var(--bg-tertiary);
}

.ux2-footer-links {
  display: flex;
  align-items: center;
  gap: 1rem;
  margin-top: 0.25rem;
}

.ux2-welcome-error {
  margin: 0;
  font-size: var(--text-xs);
  color: var(--error-text);
}
</style>
