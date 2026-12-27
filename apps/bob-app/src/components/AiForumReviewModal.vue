<script setup>
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

const props = defineProps({
  open: { type: Boolean, default: false },
  initialTopic: { type: String, default: '' },
  plugin: { type: Object, default: null },
  kernelBridge: { type: Object, default: null },
});

const emit = defineEmits(['close', 'bring-back', 'open-plugin-settings', 'plugin-updated']);
const { t } = useI18n();

const topic = ref('');
const level = ref('L2');
const running = ref(false);
const errorMessage = ref('');
const result = ref(null);
const inlineConsent = ref(false);

const brainMode = computed(() => props.plugin?.brain?.brain_mode || 'subscription');
const needsApiConsent = computed(
  () => brainMode.value !== 'subscription' && !props.plugin?.brain?.api_consent_confirmed && !inlineConsent.value,
);

const brainSummaryLabel = computed(() => {
  const b = props.plugin?.brain || {};
  if (b.brain_mode === 'bob_byok') return `${t('pluginBrainModeBobByok')} (${b.byok_model_ref || 'main'})`;
  if (b.brain_mode === 'custom_api') return `${t('pluginBrainModeCustomApi')} (${b.custom_model || 'API'})`;
  return `${t('pluginBrainModeSub')} (${(b.subscription_cli || 'codex').toUpperCase()})`;
});

const levelOptions = [
  { id: 'L1', labelKey: 'aiForumLevelL1', hintKey: 'aiForumLevelL1Hint' },
  { id: 'L2', labelKey: 'aiForumLevelL2', hintKey: 'aiForumLevelL2Hint' },
  { id: 'L3', labelKey: 'aiForumLevelL3', hintKey: 'aiForumLevelL3Hint' },
];

watch(
  () => [props.open, props.initialTopic],
  ([isOpen, init]) => {
    if (isOpen) {
      errorMessage.value = '';
      inlineConsent.value = Boolean(props.plugin?.brain?.api_consent_confirmed);
      if (init && String(init).trim()) {
        topic.value = String(init).trim();
        result.value = null;
      }
    }
  },
  { immediate: true },
);

async function runReview() {
  if (!topic.value.trim() || running.value || needsApiConsent.value) return;
  if (typeof props.kernelBridge?.pluginAiForumRun !== 'function') return;
  running.value = true;
  errorMessage.value = '';
  result.value = null;
  try {
    if (brainMode.value !== 'subscription' && inlineConsent.value && !props.plugin?.brain?.api_consent_confirmed) {
      const updated = await props.kernelBridge.pluginConfigure({
        pluginId: 'ai-forum',
        apiConsentConfirmed: true,
      });
      if (updated) emit('plugin-updated', updated);
    }
    const res = await props.kernelBridge.pluginAiForumRun({
      topic: topic.value.trim(),
      level: level.value,
      brainMode: brainMode.value,
      subscriptionCli: props.plugin?.brain?.subscription_cli || 'codex',
      approveApi: brainMode.value === 'subscription' ? false : true,
    });
    result.value = res;
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'AI_FORUM_RUN_FAILED');
  } finally {
    running.value = false;
  }
}

function handleBringBack() {
  const s = result.value?.summary;
  if (!s) return;
  const lines = [
    `【AI Forum ${result.value.level} 评审结论】`,
    s.conclusion ? `结论：${s.conclusion}` : '',
    s.basis ? `依据：${s.basis}` : '',
    s.objection ? `最强反对：${s.objection}` : '',
    s.next_action ? `下一步：${s.next_action}` : '',
    s.review ? `改判条件：${s.review}` : '',
  ].filter(Boolean);
  emit('bring-back', lines.join('\n'));
  emit('close');
}
</script>

<template>
  <div v-if="open" class="aif-backdrop" role="dialog" aria-modal="true" :aria-label="t('aiForumModalTitle')" @click.self="emit('close')">
    <div class="aif-dialog">
      <header class="aif-head">
        <div>
          <h3>{{ t('aiForumModalTitle') }}</h3>
          <div class="aif-sub-row">
            <span class="aif-brain-pill">{{ brainSummaryLabel }}</span>
            <button type="button" class="aif-link-btn" @click="emit('open-plugin-settings')">
              {{ t('pluginChangeBrainBtn') }}
            </button>
          </div>
        </div>
        <button type="button" class="mini-ghost-btn" @click="emit('close')">{{ t('close') }}</button>
      </header>

      <div class="aif-body">
        <div class="aif-levels" role="tablist">
          <button
            v-for="opt in levelOptions"
            :key="opt.id"
            type="button"
            role="tab"
            class="aif-level-card"
            :class="{ active: level === opt.id }"
            :aria-selected="level === opt.id"
            @click="level = opt.id"
          >
            <strong>{{ t(opt.labelKey) }}</strong>
            <small>{{ t(opt.hintKey) }}</small>
          </button>
        </div>

        <textarea
          v-model="topic"
          rows="4"
          class="aif-textarea"
          :placeholder="t('pluginRunnerPlaceholder')"
        />

        <label v-if="brainMode !== 'subscription' && !plugin?.brain?.api_consent_confirmed" class="aif-consent">
          <input v-model="inlineConsent" type="checkbox" />
          <span>{{ t('pluginApiConsentLabel') }}</span>
        </label>

        <p v-if="errorMessage" class="aif-error" role="alert">{{ errorMessage }}</p>

        <div class="aif-actions">
          <button
            type="button"
            class="primary-action-btn"
            :disabled="running || !topic.trim() || needsApiConsent"
            @click="runReview"
          >
            {{ running ? t('pluginAiForumRunning') : t('pluginRunReviewBtn', { level }) }}
          </button>
        </div>

        <div v-if="result?.summary" class="aif-result">
          <div class="aif-result-head">
            <span class="aif-result-meta">
              {{ result.brain_label }} · {{ result.level }} · {{ result.calls_used }} calls · {{ result.elapsed_s }}s · review_only
            </span>
            <button type="button" class="mini-ghost-btn" @click="handleBringBack">
              {{ t('aiForumBringBackBtn') }}
            </button>
          </div>
          <div v-if="result.summary.conclusion" class="aif-field">
            <strong>{{ t('pluginFieldConclusion') }}</strong>
            <p>{{ result.summary.conclusion }}</p>
          </div>
          <div v-if="result.summary.basis" class="aif-field">
            <strong>{{ t('pluginFieldBasis') }}</strong>
            <p>{{ result.summary.basis }}</p>
          </div>
          <div v-if="result.summary.objection" class="aif-field">
            <strong>{{ t('pluginFieldObjection') }}</strong>
            <p>{{ result.summary.objection }}</p>
          </div>
          <div v-if="result.summary.next_action" class="aif-field">
            <strong>{{ t('pluginFieldNextAction') }}</strong>
            <p>{{ result.summary.next_action }}</p>
          </div>
          <div v-if="result.summary.review" class="aif-field">
            <strong>{{ t('pluginFieldReviewCondition') }}</strong>
            <p>{{ result.summary.review }}</p>
          </div>
          <details v-if="result.html" class="aif-html-box">
            <summary>{{ t('pluginPreviewHtmlSummary') }}</summary>
            <iframe class="aif-html-frame" sandbox="" :srcdoc="result.html" title="AI Forum Overview" />
          </details>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.aif-backdrop{position:fixed;inset:0;z-index:1030;background:color-mix(in srgb,var(--bg-root) 80%,transparent);backdrop-filter:blur(6px);display:flex;align-items:center;justify-content:center;padding:1rem;scrollbar-gutter:stable}
.aif-dialog{width:min(100%,46rem);max-height:90vh;display:flex;flex-direction:column;background:var(--bg-primary);border:1px solid var(--border-color);border-radius:var(--radius-modal,12px);box-shadow:var(--shadow-lg);overflow:hidden}
.aif-head{display:flex;justify-content:space-between;align-items:flex-start;gap:12px;padding:12px 16px;border-bottom:1px solid var(--border-color);background:var(--bg-secondary)}
.aif-head h3{margin:0;font-size:var(--text-md);color:var(--text-primary)}
.aif-sub-row{margin-top:4px;display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.aif-brain-pill{font-size:var(--text-2xs);padding:1px 8px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-secondary)}
.aif-link-btn{border:0;background:transparent;color:var(--accent-primary);font-size:var(--text-2xs);cursor:pointer;padding:0}
.aif-body{padding:14px 16px;overflow-y:auto;display:flex;flex-direction:column;gap:10px}
.aif-levels{display:grid;grid-template-columns:repeat(3,1fr);gap:8px}
.aif-level-card{text-align:left;padding:8px 10px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-secondary);cursor:pointer;display:flex;flex-direction:column;gap:2px}
.aif-level-card.active{border-color:var(--accent-primary);background:color-mix(in srgb,var(--accent-primary) 10%,var(--bg-secondary))}
.aif-level-card strong{font-size:var(--text-xs);color:var(--text-primary)}
.aif-level-card small{font-size:var(--text-2xs);color:var(--text-secondary)}
.aif-textarea{width:100%;box-sizing:border-box;padding:10px 12px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-secondary);color:var(--text-primary);font-size:var(--text-xs);font-family:inherit;resize:vertical}
.aif-consent{display:flex;align-items:flex-start;gap:6px;font-size:var(--text-xs);color:var(--text-primary);cursor:pointer}
.aif-error{margin:0;padding:8px 10px;border-radius:8px;background:var(--error-soft);color:var(--error-text);font-size:var(--text-xs)}
.aif-actions{display:flex;justify-content:flex-end}
.aif-result{padding:12px;border-radius:10px;border:1px solid var(--border-color);background:var(--bg-secondary);display:flex;flex-direction:column;gap:8px}
.aif-result-head{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap}
.aif-result-meta{font-size:var(--text-2xs);color:var(--text-secondary)}
.aif-field strong{display:block;font-size:var(--text-xs);color:var(--text-primary);margin-bottom:2px}
.aif-field p{margin:0;font-size:var(--text-xs);color:var(--text-secondary);white-space:pre-wrap;line-height:1.55}
.aif-html-box{font-size:var(--text-xs);color:var(--text-primary)}
.aif-html-box summary{cursor:pointer}
.aif-html-frame{margin-top:8px;width:100%;height:300px;border:1px solid var(--border-color);border-radius:8px;background:var(--bg-primary)}
@media(max-width:640px){.aif-levels{grid-template-columns:1fr}}
</style>
