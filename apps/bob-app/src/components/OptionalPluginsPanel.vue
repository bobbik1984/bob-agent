<script setup>
import { computed, inject, onMounted, reactive, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

const props = defineProps({
  active: { type: Boolean, default: false },
});

const { t, locale } = useI18n();
const shell = inject('bobAppShell', null);
const kernelBridge = shell?.kernelBridge;

const loading = ref(false);
const installing = ref(false);
const saving = ref(false);
const running = ref(false);
const plugins = ref([]);
const statusMessage = ref('');
const errorMessage = ref('');
const customRepoUrl = ref('');
const customApiKeyInput = ref('');
const reviewTopic = ref('');
const reviewLevel = ref('L2');
const reviewResult = ref(null);

const brainDraft = reactive({
  brain_mode: 'subscription',
  subscription_cli: 'codex',
  subscription_model: '',
  byok_model_ref: 'main',
  custom_base_url: '',
  custom_model: '',
  api_budget_limit: 5,
  api_consent_confirmed: false,
});

const aiForum = computed(() => plugins.value.find(p => p.id === 'ai-forum') || null);
const isEnglish = computed(() => String(locale?.value || '').startsWith('en'));

function syncDraftFromPlugin(entry) {
  if (!entry?.brain) return;
  brainDraft.brain_mode = entry.brain.brain_mode || 'subscription';
  brainDraft.subscription_cli = entry.brain.subscription_cli || 'codex';
  brainDraft.subscription_model = entry.brain.subscription_model || '';
  brainDraft.byok_model_ref = entry.brain.byok_model_ref || 'main';
  brainDraft.custom_base_url = entry.brain.custom_base_url || '';
  brainDraft.custom_model = entry.brain.custom_model || '';
  brainDraft.api_budget_limit = Number(entry.brain.api_budget_limit ?? 5);
  brainDraft.api_consent_confirmed = Boolean(entry.brain.api_consent_confirmed);
  customRepoUrl.value = entry.repo_url || '';
}

async function refreshPlugins() {
  if (typeof kernelBridge?.pluginsList !== 'function') return;
  loading.value = true;
  errorMessage.value = '';
  try {
    const res = await kernelBridge.pluginsList();
    plugins.value = Array.isArray(res?.plugins) ? res.plugins : [];
    if (aiForum.value) syncDraftFromPlugin(aiForum.value);
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'PLUGINS_LOAD_FAILED');
  } finally {
    loading.value = false;
  }
}

async function handleToggleAiForum() {
  const entry = aiForum.value;
  if (!entry || installing.value || saving.value) return;
  errorMessage.value = '';
  statusMessage.value = '';

  if (!entry.installed) {
    installing.value = true;
    statusMessage.value = t('pluginInstallingNotice');
    try {
      const installed = await kernelBridge.pluginInstall({
        pluginId: 'ai-forum',
        repoUrl: customRepoUrl.value.trim() || null,
      });
      if (installed) {
        plugins.value = [installed];
        syncDraftFromPlugin(installed);
        statusMessage.value = t('pluginInstallSuccess');
      }
    } catch (err) {
      errorMessage.value = String(err?.message || err || 'PLUGIN_INSTALL_FAILED');
      statusMessage.value = '';
    } finally {
      installing.value = false;
    }
    return;
  }

  saving.value = true;
  try {
    const updated = await kernelBridge.pluginConfigure({
      pluginId: 'ai-forum',
      enabled: !entry.enabled,
    });
    if (updated) {
      plugins.value = [updated];
      syncDraftFromPlugin(updated);
      statusMessage.value = updated.enabled ? t('pluginEnabledNotice') : t('pluginDisabledNotice');
    }
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'PLUGIN_TOGGLE_FAILED');
  } finally {
    saving.value = false;
  }
}

async function handleSaveBrainConfig() {
  if (saving.value || typeof kernelBridge?.pluginConfigure !== 'function') return;
  errorMessage.value = '';
  statusMessage.value = '';
  saving.value = true;
  try {
    const payload = {
      pluginId: 'ai-forum',
      brainMode: brainDraft.brain_mode,
      subscriptionCli: brainDraft.subscription_cli,
      subscriptionModel: brainDraft.subscription_model.trim(),
      byokModelRef: brainDraft.byok_model_ref,
      customBaseUrl: brainDraft.custom_base_url.trim(),
      customModel: brainDraft.custom_model.trim(),
      apiBudgetLimit: Number(brainDraft.api_budget_limit) || 5,
      apiConsentConfirmed: Boolean(brainDraft.api_consent_confirmed),
    };
    if (customApiKeyInput.value.trim()) {
      payload.customApiKey = customApiKeyInput.value.trim();
    }
    const updated = await kernelBridge.pluginConfigure(payload);
    customApiKeyInput.value = '';
    if (updated) {
      plugins.value = [updated];
      syncDraftFromPlugin(updated);
      statusMessage.value = t('pluginBrainSaved');
    }
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'PLUGIN_SAVE_FAILED');
  } finally {
    saving.value = false;
  }
}

async function handleClearCustomKey() {
  if (saving.value) return;
  saving.value = true;
  errorMessage.value = '';
  try {
    const updated = await kernelBridge.pluginConfigure({
      pluginId: 'ai-forum',
      clearCustomApiKey: true,
    });
    if (updated) {
      plugins.value = [updated];
      syncDraftFromPlugin(updated);
      statusMessage.value = t('pluginKeyCleared');
    }
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'PLUGIN_KEY_CLEAR_FAILED');
  } finally {
    saving.value = false;
  }
}

async function handleUninstallAiForum() {
  if (saving.value || installing.value) return;
  saving.value = true;
  errorMessage.value = '';
  statusMessage.value = '';
  reviewResult.value = null;
  try {
    const updated = await kernelBridge.pluginUninstall({ pluginId: 'ai-forum' });
    if (updated) {
      plugins.value = [updated];
      syncDraftFromPlugin(updated);
      statusMessage.value = t('pluginUninstalledNotice');
    }
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'PLUGIN_UNINSTALL_FAILED');
  } finally {
    saving.value = false;
  }
}

const canRunReview = computed(() => {
  if (!aiForum.value?.enabled || running.value) return false;
  if (!reviewTopic.value.trim()) return false;
  if (brainDraft.brain_mode !== 'subscription' && !brainDraft.api_consent_confirmed) return false;
  return true;
});

async function handleRunAiForum() {
  if (!canRunReview.value || typeof kernelBridge?.pluginAiForumRun !== 'function') return;
  running.value = true;
  errorMessage.value = '';
  statusMessage.value = t('pluginAiForumRunning');
  reviewResult.value = null;
  try {
    await handleSaveBrainConfig();
    const res = await kernelBridge.pluginAiForumRun({
      topic: reviewTopic.value.trim(),
      level: reviewLevel.value,
      brainMode: brainDraft.brain_mode,
      subscriptionCli: brainDraft.subscription_cli,
      approveApi: brainDraft.brain_mode === 'subscription' ? false : Boolean(brainDraft.api_consent_confirmed),
    });
    reviewResult.value = res;
    statusMessage.value = t('pluginAiForumDone', {
      calls: res?.calls_used || 1,
      seconds: res?.elapsed_s || 0,
    });
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'AI_FORUM_RUN_FAILED');
    statusMessage.value = '';
  } finally {
    running.value = false;
  }
}

watch(
  () => props.active,
  val => {
    if (val) void refreshPlugins();
  },
);

onMounted(() => {
  if (props.active) void refreshPlugins();
});
</script>

<template>
  <section class="hub-card plugins-panel">
    <div class="hub-card-header">
      <div class="hub-card-title-group">
        <svg class="hub-icon" viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2">
          <path d="M12 22v-5" />
          <path d="M9 8V2" />
          <path d="M15 8V2" />
          <path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z" />
        </svg>
        <h3>{{ t('pluginsSectionTitle') }}</h3>
      </div>
      <button type="button" class="mini-ghost-btn" :disabled="loading" @click="refreshPlugins">
        {{ t('refresh') }}
      </button>
    </div>
    <p class="view-card-desc">{{ t('pluginsSectionDesc') }}</p>

    <p v-if="statusMessage" class="plugin-status-banner" role="status">{{ statusMessage }}</p>
    <p v-if="errorMessage" class="plugin-error-banner" role="alert">{{ errorMessage }}</p>

    <div v-if="aiForum" class="plugin-card" :class="{ active: aiForum.enabled }">
      <div class="plugin-card-head">
        <div class="plugin-card-meta">
          <div class="plugin-card-title-row">
            <span class="plugin-dot" :class="{ on: aiForum.enabled, installed: aiForum.installed }" aria-hidden="true" />
            <strong>{{ isEnglish ? aiForum.title_en : aiForum.title }}</strong>
            <span class="plugin-version-pill">{{ aiForum.version || aiForum.latest_version }}</span>
            <span class="plugin-state-pill">
              {{
                installing
                  ? t('pluginStateInstalling')
                  : aiForum.enabled
                    ? t('pluginStateEnabled')
                    : aiForum.installed
                      ? t('pluginStateInstalledOff')
                      : t('pluginStateNotInstalled')
              }}
            </span>
          </div>
          <p class="plugin-card-desc">{{ isEnglish ? aiForum.description_en : aiForum.description }}</p>
        </div>

        <label class="plugin-switch" :title="aiForum.installed ? t('pluginToggleAria') : t('pluginInstallAndEnableAria')">
          <input
            type="checkbox"
            :checked="aiForum.enabled"
            :disabled="installing || saving || !aiForum.python_available"
            @change="handleToggleAiForum"
          />
          <span class="plugin-switch-track" />
        </label>
      </div>

      <p v-if="!aiForum.python_available" class="plugin-warn-note">
        {{ t('pluginPythonRequiredHint') }}
      </p>

      <details v-if="!aiForum.installed" class="plugin-advanced-source">
        <summary>{{ t('pluginAdvancedSourceLabel') }}</summary>
        <div class="plugin-field-row">
          <input
            v-model="customRepoUrl"
            type="text"
            class="plugin-input"
            :placeholder="aiForum.repo_url"
          />
        </div>
      </details>

      <!-- Brain Source Configuration (shown once installed) -->
      <div v-if="aiForum.installed" class="plugin-brain-box">
        <div class="plugin-brain-head">
          <h4>{{ t('pluginBrainTitle') }}</h4>
          <button
            type="button"
            class="mini-ghost-btn"
            :disabled="saving || installing"
            @click="handleUninstallAiForum"
          >
            {{ t('pluginUninstallBtn') }}
          </button>
        </div>

        <div class="plugin-brain-modes" role="radiogroup" :aria-label="t('pluginBrainTitle')">
          <label class="plugin-radio-card" :class="{ selected: brainDraft.brain_mode === 'subscription' }">
            <input v-model="brainDraft.brain_mode" type="radio" value="subscription" />
            <div>
              <strong>{{ t('pluginBrainModeSub') }}</strong>
              <small>{{ t('pluginBrainModeSubDesc') }}</small>
            </div>
          </label>

          <label class="plugin-radio-card" :class="{ selected: brainDraft.brain_mode === 'bob_byok' }">
            <input v-model="brainDraft.brain_mode" type="radio" value="bob_byok" />
            <div>
              <strong>{{ t('pluginBrainModeBobByok') }}</strong>
              <small>{{ t('pluginBrainModeBobByokDesc') }}</small>
            </div>
          </label>

          <label class="plugin-radio-card" :class="{ selected: brainDraft.brain_mode === 'custom_api' }">
            <input v-model="brainDraft.brain_mode" type="radio" value="custom_api" />
            <div>
              <strong>{{ t('pluginBrainModeCustomApi') }}</strong>
              <small>{{ t('pluginBrainModeCustomApiDesc') }}</small>
            </div>
          </label>
        </div>

        <!-- Mode 1: Subscription CLI -->
        <div v-if="brainDraft.brain_mode === 'subscription'" class="plugin-mode-fields">
          <div class="plugin-field-grid">
            <label class="plugin-field">
              <span>{{ t('pluginSubCliLabel') }}</span>
              <select v-model="brainDraft.subscription_cli" class="plugin-input">
                <option value="codex">Codex (ChatGPT 订阅)</option>
                <option value="agy">Antigravity (AGY 订阅)</option>
              </select>
            </label>
            <label class="plugin-field">
              <span>{{ t('pluginSubModelOptional') }}</span>
              <input
                v-model="brainDraft.subscription_model"
                type="text"
                class="plugin-input"
                placeholder="gpt-6.3-astra / claude-opus-5-5"
              />
            </label>
          </div>
          <p class="plugin-hint-line">
            {{
              aiForum.detected_subscriptions?.length
                ? t('pluginDetectedSubsHint', { list: aiForum.detected_subscriptions.join(', ') })
                : t('pluginNoSubDetectedHint')
            }}
          </p>
        </div>

        <!-- Mode 2: Reuse Bob's Vaulted BYOK Provider -->
        <div v-else-if="brainDraft.brain_mode === 'bob_byok'" class="plugin-mode-fields">
          <div class="plugin-field-grid">
            <label class="plugin-field">
              <span>{{ t('pluginByokSelectLabel') }}</span>
              <select v-model="brainDraft.byok_model_ref" class="plugin-input">
                <option v-for="opt in aiForum.bob_byok_options || []" :key="opt.ref" :value="opt.ref">
                  {{ opt.label }}
                </option>
                <option v-if="!(aiForum.bob_byok_options || []).length" value="main">
                  {{ t('pluginByokNoKeyConfigured') }}
                </option>
              </select>
            </label>
            <label class="plugin-field">
              <span>{{ t('pluginApiBudgetLabel') }}</span>
              <input v-model.number="brainDraft.api_budget_limit" type="number" min="1" max="500" step="1" class="plugin-input" />
            </label>
          </div>
          <label class="plugin-consent-check">
            <input v-model="brainDraft.api_consent_confirmed" type="checkbox" />
            <span>{{ t('pluginApiConsentLabel') }}</span>
          </label>
        </div>

        <!-- Mode 3: Custom Dedicated API Key (Vaulted, never plaintext) -->
        <div v-else class="plugin-mode-fields">
          <div class="plugin-field-grid">
            <label class="plugin-field">
              <span>{{ t('pluginCustomBaseUrlLabel') }}</span>
              <input
                v-model="brainDraft.custom_base_url"
                type="text"
                class="plugin-input"
                placeholder="https://api.deepseek.com/v1"
              />
            </label>
            <label class="plugin-field">
              <span>{{ t('pluginCustomModelLabel') }}</span>
              <input
                v-model="brainDraft.custom_model"
                type="text"
                class="plugin-input"
                placeholder="deepseek-chat / gpt-4.1"
              />
            </label>
            <label class="plugin-field">
              <span>{{ t('pluginCustomApiKeyLabel') }}</span>
              <input
                v-model="customApiKeyInput"
                type="password"
                autocomplete="off"
                class="plugin-input"
                :placeholder="aiForum.brain?.has_custom_api_key ? aiForum.brain.custom_api_key_mask : 'sk-...'"
              />
            </label>
            <label class="plugin-field">
              <span>{{ t('pluginApiBudgetLabel') }}</span>
              <input v-model.number="brainDraft.api_budget_limit" type="number" min="1" max="500" step="1" class="plugin-input" />
            </label>
          </div>
          <div v-if="aiForum.brain?.has_custom_api_key" class="plugin-key-status-row">
            <small>{{ t('pluginKeyVaultedHint', { mask: aiForum.brain.custom_api_key_mask }) }}</small>
            <button type="button" class="mini-ghost-btn" :disabled="saving" @click="handleClearCustomKey">
              {{ t('pluginClearKeyBtn') }}
            </button>
          </div>
          <label class="plugin-consent-check">
            <input v-model="brainDraft.api_consent_confirmed" type="checkbox" />
            <span>{{ t('pluginApiConsentLabel') }}</span>
          </label>
        </div>

        <div class="plugin-actions-row">
          <button type="button" class="primary-action-btn" :disabled="saving" @click="handleSaveBrainConfig">
            {{ t('pluginSaveBrainBtn') }}
          </button>
        </div>

        <!-- Live Interactive AI Forum Runner -->
        <div v-if="aiForum.enabled" class="plugin-runner-box">
          <div class="plugin-runner-head">
            <h4>{{ t('pluginRunnerTitle') }}</h4>
            <div class="plugin-level-pills" role="tablist">
              <button
                v-for="lv in ['L1', 'L2', 'L3']"
                :key="lv"
                type="button"
                class="mini-ghost-btn"
                :class="{ active: reviewLevel === lv }"
                @click="reviewLevel = lv"
              >
                {{ lv }}
              </button>
            </div>
          </div>
          <textarea
            v-model="reviewTopic"
            rows="3"
            class="plugin-textarea"
            :placeholder="t('pluginRunnerPlaceholder')"
          />
          <div class="plugin-actions-row">
            <button type="button" class="primary-action-btn" :disabled="!canRunReview" @click="handleRunAiForum">
              {{ running ? t('pluginAiForumRunning') : t('pluginRunReviewBtn', { level: reviewLevel }) }}
            </button>
          </div>

          <div v-if="reviewResult?.summary" class="plugin-result-box">
            <div class="plugin-result-meta">
              <span>{{ reviewResult.brain_label }}</span>
              <span>· {{ reviewResult.level }}</span>
              <span>· {{ reviewResult.calls_used }} calls</span>
              <span>· {{ reviewResult.elapsed_s }}s</span>
              <span>· review_only</span>
            </div>
            <div v-if="reviewResult.summary.conclusion" class="plugin-result-item">
              <strong>{{ t('pluginFieldConclusion') }}</strong>
              <p>{{ reviewResult.summary.conclusion }}</p>
            </div>
            <div v-if="reviewResult.summary.basis" class="plugin-result-item">
              <strong>{{ t('pluginFieldBasis') }}</strong>
              <p>{{ reviewResult.summary.basis }}</p>
            </div>
            <div v-if="reviewResult.summary.objection" class="plugin-result-item">
              <strong>{{ t('pluginFieldObjection') }}</strong>
              <p>{{ reviewResult.summary.objection }}</p>
            </div>
            <div v-if="reviewResult.summary.next_action" class="plugin-result-item">
              <strong>{{ t('pluginFieldNextAction') }}</strong>
              <p>{{ reviewResult.summary.next_action }}</p>
            </div>
            <div v-if="reviewResult.summary.review" class="plugin-result-item">
              <strong>{{ t('pluginFieldReviewCondition') }}</strong>
              <p>{{ reviewResult.summary.review }}</p>
            </div>
            <details v-if="reviewResult.html" class="plugin-html-details">
              <summary>{{ t('pluginPreviewHtmlSummary') }}</summary>
              <iframe class="plugin-html-frame" sandbox="" :srcdoc="reviewResult.html" title="AI Forum Overview" />
            </details>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.plugins-panel{display:flex;flex-direction:column;gap:10px}
.plugin-status-banner{margin:0;padding:8px 10px;border-radius:8px;background:var(--success-soft);color:var(--success-text);font-size:var(--text-xs)}
.plugin-error-banner{margin:0;padding:8px 10px;border-radius:8px;background:var(--error-soft);color:var(--error-text);font-size:var(--text-xs)}
.plugin-warn-note{margin:8px 0 0;font-size:var(--text-xs);color:var(--color-warning)}
.plugin-card{padding:12px 14px;border-radius:10px;border:1px dashed var(--border-color);background:var(--bg-secondary)}
.plugin-card.active{border-style:solid;border-color:color-mix(in srgb,var(--accent-primary) 55%,var(--border-color))}
.plugin-card-head{display:flex;justify-content:space-between;align-items:flex-start;gap:12px}
.plugin-card-meta{min-width:0;flex:1}
.plugin-card-title-row{display:flex;flex-wrap:wrap;align-items:center;gap:6px;color:var(--text-primary);font-size:var(--text-sm)}
.plugin-dot{width:8px;height:8px;border-radius:50%;background:var(--text-tertiary)}
.plugin-dot.installed{background:var(--color-warning)}
.plugin-dot.on{background:var(--color-success)}
.plugin-version-pill,.plugin-state-pill{font-size:var(--text-2xs);padding:1px 7px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-secondary)}
.plugin-card-desc{margin:6px 0 0;font-size:var(--text-xs);color:var(--text-secondary);line-height:1.5}
.plugin-switch{position:relative;display:inline-flex;align-items:center;cursor:pointer;flex-shrink:0}
.plugin-switch input{position:absolute;opacity:0;width:0;height:0}
.plugin-switch-track{width:38px;height:22px;border-radius:999px;background:var(--bg-tertiary,var(--border-color));border:1px solid var(--border-color);position:relative;transition:background .18s}
.plugin-switch-track::after{content:"";position:absolute;top:2px;left:2px;width:16px;height:16px;border-radius:50%;background:var(--bg-primary);transition:transform .18s}
.plugin-switch input:checked + .plugin-switch-track{background:var(--accent-primary);border-color:var(--accent-primary)}
.plugin-switch input:checked + .plugin-switch-track::after{transform:translateX(16px)}
.plugin-advanced-source{margin-top:10px;font-size:var(--text-xs);color:var(--text-secondary)}
.plugin-advanced-source summary{cursor:pointer}
.plugin-field-row{margin-top:8px}
.plugin-brain-box{margin-top:12px;padding-top:12px;border-top:1px solid var(--border-color);display:flex;flex-direction:column;gap:10px}
.plugin-brain-head,.plugin-runner-head{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap}
.plugin-brain-head h4,.plugin-runner-head h4{margin:0;font-size:var(--text-xs);color:var(--text-primary)}
.plugin-brain-modes{display:grid;grid-template-columns:repeat(3,1fr);gap:8px}
.plugin-radio-card{display:flex;align-items:flex-start;gap:7px;padding:8px 10px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-primary);cursor:pointer;font-size:var(--text-xs)}
.plugin-radio-card.selected{border-color:var(--accent-primary);background:color-mix(in srgb,var(--accent-primary) 8%,var(--bg-primary))}
.plugin-radio-card strong{display:block;color:var(--text-primary);margin-bottom:2px}
.plugin-radio-card small{display:block;color:var(--text-secondary);font-size:var(--text-2xs);line-height:1.4}
.plugin-mode-fields{display:flex;flex-direction:column;gap:8px}
.plugin-field-grid{display:grid;grid-template-columns:1fr 1fr;gap:8px}
.plugin-field{display:flex;flex-direction:column;gap:4px;font-size:var(--text-2xs);color:var(--text-secondary)}
.plugin-input{height:32px;padding:0 10px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-xs);width:100%;box-sizing:border-box}
.plugin-textarea{width:100%;box-sizing:border-box;padding:8px 10px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-xs);font-family:inherit;resize:vertical}
.plugin-hint-line{margin:0;font-size:var(--text-2xs);color:var(--text-secondary)}
.plugin-key-status-row{display:flex;align-items:center;justify-content:space-between;gap:8px;color:var(--text-secondary);font-size:var(--text-2xs)}
.plugin-consent-check{display:flex;align-items:flex-start;gap:6px;font-size:var(--text-xs);color:var(--text-primary);cursor:pointer}
.plugin-actions-row{display:flex;justify-content:flex-end;gap:8px}
.plugin-runner-box{margin-top:6px;padding-top:10px;border-top:1px solid var(--border-color);display:flex;flex-direction:column;gap:8px}
.plugin-level-pills{display:flex;gap:4px}
.plugin-result-box{padding:10px 12px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-primary);display:flex;flex-direction:column;gap:8px}
.plugin-result-meta{display:flex;flex-wrap:wrap;gap:6px;font-size:var(--text-2xs);color:var(--text-secondary)}
.plugin-result-item strong{display:block;font-size:var(--text-xs);color:var(--text-primary);margin-bottom:2px}
.plugin-result-item p{margin:0;font-size:var(--text-xs);color:var(--text-secondary);white-space:pre-wrap;line-height:1.5}
.plugin-html-details{font-size:var(--text-xs);color:var(--text-primary)}
.plugin-html-details summary{cursor:pointer}
.plugin-html-frame{margin-top:8px;width:100%;height:320px;border:1px solid var(--border-color);border-radius:8px;background:var(--bg-secondary)}
@media(max-width:760px){.plugin-brain-modes,.plugin-field-grid{grid-template-columns:1fr}}
</style>
