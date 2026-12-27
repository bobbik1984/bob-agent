<script setup>
import { computed, onMounted, reactive, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { kernelBridge } from '../native-bridge.mjs';

const props = defineProps({
  projectId: { type: String, default: 'demo-qian-studio' },
  taskId: { type: String, default: 'task-open-day' },
  initialCandidateHtml: { type: String, default: '' },
  initialCandidateName: { type: String, default: '' },
});
const emit = defineEmits(['close']);
const { t } = useI18n();
const mobilePreviewTab = ref('cand'); // 'cand' | 'prev' on narrow viewports

const activeProjectId = ref(props.projectId || 'demo-qian-studio');
const activeTaskId = ref(props.taskId || 'task-open-day');
const expectedVersionId = ref('V3');
const latestVersionId = ref('V3');
const previousHtml = ref('');
const candidateHtml = ref('');
const newCustomerNote = ref('');
const annotationTargetHint = ref('');
const busy = ref(false);
const report = ref(null);
const rules = ref([]);
const exportPreview = ref('');
const exportFormat = ref('markdown');
const exportDesensitized = ref(false);
const selectedClarification = ref(null);
const approvalReceipt = ref(null);
const errorMessage = ref('');

const ruleDraft = reactive({
  title: '',
  target_hint: '',
  anchor_text: '',
  forbidden_text: '',
  required_text: '',
  customer_quote: '',
  source_version_id: 'V2',
  expires_condition: '',
  promote_to_project: false,
});

const BLANK_RULE_TEMPLATES = [
  {
    id: 'tmpl-event-launch',
    labelKey: 'htmlGuardTmplEventLaunch',
    title: '活动页发布前核心检查（脱敏模板）',
    target_hint: '报名 / 预约区',
    anchor_text: '预约意向登记',
    forbidden_text: '暂定日期, TBD, 待确认时间, 周六正式开放',
    required_text: '预约',
    customer_quote: '',
    expires_condition: '收到活动主办方书面确认最终时间后失效',
  },
  {
    id: 'tmpl-corp-redesign',
    labelKey: 'htmlGuardTmplCorpRedesign',
    title: '企业官网改版防回退检查（脱敏模板）',
    target_hint: '联系我们 / 页脚声明',
    anchor_text: '联系我们',
    forbidden_text: 'Lorem ipsum, 占位文案, 旧版资费, 2024 版权',
    required_text: '联系',
    customer_quote: '',
    expires_condition: '新一轮品牌口径发布时替换',
  },
  {
    id: 'tmpl-proposal-html',
    labelKey: 'htmlGuardTmplProposalHtml',
    title: '客户方案 / 报价 HTML 口径检查（脱敏模板）',
    target_hint: '报价与交付范围',
    anchor_text: '交付范围',
    forbidden_text: '内部草稿, 仅供参考切勿外传, 待补报价, TODO',
    required_text: '交付',
    customer_quote: '',
    expires_condition: '客户签字确认正式合同后归档',
  },
];

function applyBlankTemplate(tmpl) {
  ruleDraft.title = tmpl.title;
  ruleDraft.target_hint = tmpl.target_hint;
  ruleDraft.anchor_text = tmpl.anchor_text;
  ruleDraft.forbidden_text = tmpl.forbidden_text;
  ruleDraft.required_text = tmpl.required_text;
  ruleDraft.customer_quote = '';
  ruleDraft.source_version_id = 'TEMPLATE';
  ruleDraft.expires_condition = tmpl.expires_condition;
  ruleDraft.promote_to_project = false;
}

const canApprove = computed(() => {
  if (!report.value) return false;
  return Boolean(report.value.can_approve) && !report.value.stale_version;
});

function loadSampleScenario(preset = 'regression') {
  activeProjectId.value = props.projectId || 'demo-qian-studio';
  activeTaskId.value = 'task-open-day';
  approvalReceipt.value = null;
  selectedClarification.value = null;
  previousHtml.value = `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><style>body{font-family:system-ui,sans-serif;padding:20px;line-height:1.6}footer{margin-top:24px;padding:14px;border:1px solid #ccc}</style></head><body><main><h1>栖岸 · 开放日</h1><p>湖畔首场建筑与空间展览。</p></main><footer><div id="rsvp">开放日 · 预约意向登记</div><p>时间确认后再通知你。</p></footer></body></html>`;

  if (preset === 'reflow_ok') {
    expectedVersionId.value = 'V3';
    latestVersionId.value = 'V3';
    newCustomerNote.value = '';
    annotationTargetHint.value = '';
    candidateHtml.value = `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><style>body{font-family:system-ui,sans-serif;padding:20px;line-height:1.6}header{padding:14px;border:1px solid #333;margin-bottom:18px}</style></head><body><header><div id="rsvp">开放日 · 预约意向登记</div><p>开放时间待场地方确认。</p></header><main><h1>栖岸 · 开放日</h1><p>换了一个 Agent 做版式重排，把预约区提到了页首。</p></main></body></html>`;
  } else if (preset === 'ambiguous') {
    expectedVersionId.value = 'V3';
    latestVersionId.value = 'V3';
    newCustomerNote.value = '';
    annotationTargetHint.value = '预约登记';
    candidateHtml.value = `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><style>body{font-family:system-ui,sans-serif;padding:20px}button{padding:8px 14px;margin:6px 0}</style></head><body><header><button id="btn-open-day">开放日预约登记</button></header><main><h1>栖岸 · 开放日</h1><p>开放日 · 预约意向登记</p></main><footer><button id="btn-workshop">手作工坊预约登记</button></footer></body></html>`;
  } else if (preset === 'stale') {
    expectedVersionId.value = 'V2';
    latestVersionId.value = 'V3';
    newCustomerNote.value = '';
    annotationTargetHint.value = '';
    candidateHtml.value = `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"></head><body><header><div id="rsvp">开放日 · 预约意向登记</div></header><main><h1>栖岸 · 开放日 (V3)</h1></main></body></html>`;
  } else {
    expectedVersionId.value = 'V3';
    latestVersionId.value = 'V3';
    newCustomerNote.value = '';
    annotationTargetHint.value = '';
    candidateHtml.value = `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><style>body{font-family:system-ui,sans-serif;padding:20px;line-height:1.6}header{padding:14px;border:2px solid #b44;margin-bottom:18px}</style></head><body><header><div id="rsvp">周六正式开放 · 预约意向登记</div><p>本周六 10:00 欢迎到场。</p></header><main><h1>栖岸 · 开放日</h1><p>换工具改版重排后，旧的未确认日期被误带回页首。</p></main></body></html>`;
  }

  ruleDraft.title = '未确认开放日期须改为预约登记';
  ruleDraft.target_hint = '预约登记';
  ruleDraft.anchor_text = '开放日 · 预约意向登记';
  ruleDraft.forbidden_text = '周六正式开放, 周六 10:00';
  ruleDraft.required_text = '预约意向登记';
  ruleDraft.customer_quote = '周六只是暂定，消防验收后再确认。';
  ruleDraft.source_version_id = 'V2';
  ruleDraft.expires_condition = '消防验收通过并收到场地方正式确认后失效';
  ruleDraft.promote_to_project = false;
}

async function refreshRules() {
  if (typeof kernelBridge?.htmlReviewRulesList !== 'function') return;
  try {
    const res = await kernelBridge.htmlReviewRulesList({
      projectId: activeProjectId.value,
      taskId: activeTaskId.value,
    });
    rules.value = Array.isArray(res?.rules) ? res.rules : [];
  } catch {
    rules.value = [];
  }
}

async function saveDraftRule() {
  if (!ruleDraft.title.trim() || typeof kernelBridge?.htmlReviewRuleUpsert !== 'function') return;
  busy.value = true;
  errorMessage.value = '';
  try {
    const forbidden = ruleDraft.forbidden_text
      .split(/[,，\n]/)
      .map(s => s.trim())
      .filter(Boolean);
    const required = ruleDraft.required_text
      .split(/[,，\n]/)
      .map(s => s.trim())
      .filter(Boolean);
    await kernelBridge.htmlReviewRuleUpsert({
      promoteToProject: Boolean(ruleDraft.promote_to_project),
      rule: {
        id: '',
        project_id: activeProjectId.value,
        scope: ruleDraft.promote_to_project ? 'project' : 'task',
        task_id: activeTaskId.value,
        enabled: true,
        title: ruleDraft.title.trim(),
        target_hint: ruleDraft.target_hint.trim(),
        anchor_text: ruleDraft.anchor_text.trim(),
        forbidden_phrases: forbidden,
        required_phrases: required,
        customer_quote: ruleDraft.customer_quote.trim(),
        source_version_id: ruleDraft.source_version_id.trim() || 'V2',
        confirmed_at: Date.now(),
        expires_condition: ruleDraft.expires_condition.trim(),
        updated_at: Date.now(),
      },
    });
    await refreshRules();
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'RULE_SAVE_FAILED');
  } finally {
    busy.value = false;
  }
}

async function toggleRuleEnabled(rule) {
  if (typeof kernelBridge?.htmlReviewRuleToggle !== 'function') return;
  await kernelBridge.htmlReviewRuleToggle({
    projectId: activeProjectId.value,
    ruleId: rule.id,
    enabled: !rule.enabled,
  });
  await refreshRules();
  if (candidateHtml.value.trim()) await runVerify();
}

async function removeRule(rule) {
  if (typeof kernelBridge?.htmlReviewRuleDelete !== 'function') return;
  await kernelBridge.htmlReviewRuleDelete({
    projectId: activeProjectId.value,
    ruleId: rule.id,
  });
  await refreshRules();
  if (candidateHtml.value.trim()) await runVerify();
}

async function runVerify() {
  if (!candidateHtml.value.trim() || typeof kernelBridge?.htmlReviewVerify !== 'function') return;
  busy.value = true;
  errorMessage.value = '';
  approvalReceipt.value = null;
  try {
    const inlineRules =
      rules.value.length === 0 && ruleDraft.title.trim()
        ? [
            {
              id: 'rule-inline-draft',
              project_id: activeProjectId.value,
              scope: 'task',
              task_id: activeTaskId.value,
              enabled: true,
              title: ruleDraft.title.trim(),
              target_hint: ruleDraft.target_hint.trim(),
              anchor_text: ruleDraft.anchor_text.trim(),
              forbidden_phrases: ruleDraft.forbidden_text
                .split(/[,，\n]/)
                .map(s => s.trim())
                .filter(Boolean),
              required_phrases: ruleDraft.required_text
                .split(/[,，\n]/)
                .map(s => s.trim())
                .filter(Boolean),
              customer_quote: ruleDraft.customer_quote.trim(),
              source_version_id: ruleDraft.source_version_id.trim() || 'V2',
              confirmed_at: Date.now(),
              expires_condition: ruleDraft.expires_condition.trim(),
              updated_at: Date.now(),
            },
          ]
        : [];
    report.value = await kernelBridge.htmlReviewVerify({
      projectId: activeProjectId.value,
      taskId: activeTaskId.value,
      expectedVersionId: expectedVersionId.value.trim() || null,
      latestVersionId: latestVersionId.value.trim() || null,
      previousHtml: previousHtml.value.trim() || null,
      candidateHtml: candidateHtml.value,
      newCustomerNotes: newCustomerNote.value.trim() ? [newCustomerNote.value.trim()] : [],
      annotationTargetHint: annotationTargetHint.value.trim() || null,
      inlineRules,
    });
  } catch (err) {
    errorMessage.value = String(err?.message || err || 'VERIFY_FAILED');
  } finally {
    busy.value = false;
  }
}

async function exportRules(desensitized = false) {
  if (typeof kernelBridge?.htmlReviewRulesExport !== 'function') return;
  exportDesensitized.value = desensitized;
  const bundle = await kernelBridge.htmlReviewRulesExport({
    projectId: activeProjectId.value,
    desensitized,
  });
  exportPreview.value =
    exportFormat.value === 'json'
      ? JSON.stringify(bundle, null, 2)
      : String(bundle?.markdown || JSON.stringify(bundle, null, 2));
}

function acceptVerifiedVersion() {
  if (!canApprove.value || !report.value) return;
  approvalReceipt.value = {
    receiptId: `rcpt-html-${Date.now()}`,
    versionId: report.value.latest_version_id || expectedVersionId.value || 'V3',
    published: false,
    at: new Date().toLocaleTimeString(),
  };
}

function handleFileUpload(event, target) {
  const file = event?.target?.files?.[0];
  if (!file) return;
  const reader = new FileReader();
  reader.onload = () => {
    if (target === 'prev') previousHtml.value = String(reader.result || '');
    else candidateHtml.value = String(reader.result || '');
  };
  reader.readAsText(file, 'utf-8');
}

watch(
  () => props.projectId,
  val => {
    if (val) {
      activeProjectId.value = val;
      void refreshRules();
    }
  },
);

onMounted(async () => {
  await refreshRules();
  if (props.initialCandidateHtml && props.initialCandidateHtml.trim()) {
    candidateHtml.value = props.initialCandidateHtml;
    previousHtml.value = '';
    expectedVersionId.value = 'V2';
    latestVersionId.value = 'V2';
    mobilePreviewTab.value = 'cand';
    void runVerify();
  } else {
    loadSampleScenario('regression');
  }
});
</script>

<template>
  <div class="html-guard-backdrop" role="dialog" :aria-label="t('htmlGuardTitle')">
    <div class="html-guard-dialog">
      <header class="html-guard-header">
        <div>
          <h2>{{ t('htmlGuardTitle') }}</h2>
          <p class="html-guard-sub">{{ t('htmlGuardSubtitle') }}</p>
        </div>
        <button type="button" class="mini-ghost-btn" @click="emit('close')">{{ t('close') }}</button>
      </header>

      <div class="html-guard-body">
        <!-- Quick Presets & Version Binding -->
        <section class="html-guard-toolbar">
          <div class="html-guard-presets">
            <button type="button" class="mini-ghost-btn" @click="loadSampleScenario('regression'); runVerify()">
              {{ t('htmlGuardPresetRegression') }}
            </button>
            <button type="button" class="mini-ghost-btn" @click="loadSampleScenario('reflow_ok'); runVerify()">
              {{ t('htmlGuardPresetReflow') }}
            </button>
            <button type="button" class="mini-ghost-btn" @click="loadSampleScenario('ambiguous'); runVerify()">
              {{ t('htmlGuardPresetAmbiguous') }}
            </button>
            <button type="button" class="mini-ghost-btn" @click="loadSampleScenario('stale'); runVerify()">
              {{ t('htmlGuardPresetStale') }}
            </button>
          </div>
          <div class="html-guard-version-row">
            <label>
              <span>{{ t('htmlGuardViewingVer') }}</span>
              <input v-model="expectedVersionId" type="text" class="html-guard-sm-input" />
            </label>
            <label>
              <span>{{ t('htmlGuardLatestVer') }}</span>
              <input v-model="latestVersionId" type="text" class="html-guard-sm-input" />
            </label>
            <button type="button" class="primary-action-btn" :disabled="busy || !candidateHtml.trim()" @click="runVerify">
              {{ t('htmlGuardRunVerifyBtn') }}
            </button>
          </div>
        </section>

        <!-- Findings & Approval Gate -->
        <section v-if="report" class="html-guard-findings">
          <div class="html-guard-summary-row">
            <strong>
              {{
                report.can_approve
                  ? t('htmlGuardPassSummary', { rules: report.checked_rule_count })
                  : t('htmlGuardBlockSummary', { violations: report.violation_count })
              }}
            </strong>
            <button
              type="button"
              class="primary-action-btn"
              :disabled="!canApprove"
              @click="acceptVerifiedVersion"
            >
              {{ t('htmlGuardApproveNoPublishBtn', { ver: report.latest_version_id || expectedVersionId }) }}
            </button>
          </div>

          <p v-if="approvalReceipt" class="html-guard-receipt" role="status">
            {{ t('htmlGuardApprovedReceipt', { id: approvalReceipt.receiptId, ver: approvalReceipt.versionId, time: approvalReceipt.at }) }}
          </p>

          <div v-for="(f, idx) in report.findings" :key="idx" class="html-guard-finding" :class="`sev-${f.severity}`">
            <div class="finding-head">
              <strong>{{ f.title }}</strong>
              <span class="finding-badge">{{ f.kind }}</span>
            </div>
            <p>{{ f.message }}</p>
            <blockquote v-if="f.customer_quote" class="finding-quote">
              “{{ f.customer_quote }}”
              <small v-if="f.source_version_id"> · {{ f.source_version_id }}</small>
            </blockquote>
            <div v-if="f.kind === 'needs_clarification' && f.candidates?.length" class="finding-candidates">
              <button
                v-for="cand in f.candidates"
                :key="cand.index"
                type="button"
                class="mini-ghost-btn"
                :class="{ active: selectedClarification?.index === cand.index }"
                @click="selectedClarification = cand"
              >
                [{{ cand.section_zone }} · &lt;{{ cand.tag }}&gt;] {{ cand.text }}
              </button>
            </div>
          </div>
        </section>

        <p v-if="errorMessage" class="html-guard-error" role="alert">{{ errorMessage }}</p>

        <!-- Visual Side-by-Side Sandboxed Preview (Tabbed on Mobile <= 760px) -->
        <div class="html-guard-mobile-tabs" role="tablist">
          <button
            type="button"
            role="tab"
            class="mini-ghost-btn"
            :class="{ active: mobilePreviewTab === 'cand' }"
            :aria-selected="mobilePreviewTab === 'cand'"
            @click="mobilePreviewTab = 'cand'"
          >
            {{ t('htmlGuardCandHtmlLabel') }}
          </button>
          <button
            type="button"
            role="tab"
            class="mini-ghost-btn"
            :class="{ active: mobilePreviewTab === 'prev' }"
            :aria-selected="mobilePreviewTab === 'prev'"
            @click="mobilePreviewTab = 'prev'"
          >
            {{ t('htmlGuardPrevHtmlLabel') }}
          </button>
        </div>
        <section class="html-guard-preview-grid" :data-mobile-tab="mobilePreviewTab">
          <div class="html-guard-pane pane-prev">
            <div class="pane-head">
              <span>{{ t('htmlGuardPrevHtmlLabel') }}</span>
              <input type="file" accept=".html,.htm" @change="handleFileUpload($event, 'prev')" />
            </div>
            <iframe class="html-guard-frame" sandbox="" :srcdoc="previousHtml" :title="t('htmlGuardPrevHtmlLabel')" />
            <textarea v-model="previousHtml" rows="3" class="html-guard-code" :placeholder="t('htmlGuardPastePrevPlaceholder')" />
          </div>
          <div class="html-guard-pane pane-cand">
            <div class="pane-head">
              <span>{{ props.initialCandidateName ? `${t('htmlGuardCandHtmlLabel')} · ${props.initialCandidateName}` : t('htmlGuardCandHtmlLabel') }}</span>
              <input type="file" accept=".html,.htm" @change="handleFileUpload($event, 'cand')" />
            </div>
            <iframe class="html-guard-frame" sandbox="" :srcdoc="candidateHtml" :title="t('htmlGuardCandHtmlLabel')" />
            <textarea v-model="candidateHtml" rows="3" class="html-guard-code" :placeholder="t('htmlGuardPasteCandPlaceholder')" />
          </div>
        </section>

        <!-- Extra Context Inputs (New Customer Note + Target Hint) -->
        <section class="html-guard-extra-row">
          <input
            v-model="newCustomerNote"
            type="text"
            class="html-guard-input"
            :placeholder="t('htmlGuardNewNotePlaceholder')"
          />
          <input
            v-model="annotationTargetHint"
            type="text"
            class="html-guard-input"
            :placeholder="t('htmlGuardTargetHintPlaceholder')"
          />
        </section>

        <!-- Exportable Project Rulebook -->
        <section class="html-guard-rulebook">
          <div class="rulebook-head">
            <h3>{{ t('htmlGuardRulebookTitle', { count: rules.length }) }}</h3>
            <div class="rulebook-export-actions">
              <select v-model="exportFormat" class="html-guard-select">
                <option value="markdown">Markdown</option>
                <option value="json">JSON (bob.review-rules/v1)</option>
              </select>
              <button type="button" class="mini-ghost-btn" @click="exportRules(false)">{{ t('htmlGuardExportFullBtn') }}</button>
              <button type="button" class="mini-ghost-btn" @click="exportRules(true)">{{ t('htmlGuardExportTemplateBtn') }}</button>
            </div>
          </div>

          <div v-if="rules.length" class="rulebook-list">
            <div v-for="r in rules" :key="r.id" class="rule-item">
              <div class="rule-item-main">
                <strong>{{ r.title }}</strong>
                <span class="finding-badge">{{ r.scope }}</span>
                <small v-if="r.customer_quote">“{{ r.customer_quote }}”</small>
              </div>
              <div class="rule-item-actions">
                <button type="button" class="mini-ghost-btn" @click="toggleRuleEnabled(r)">
                  {{ r.enabled ? t('htmlGuardDisableRuleBtn') : t('htmlGuardEnableRuleBtn') }}
                </button>
                <button type="button" class="mini-ghost-btn" @click="removeRule(r)">{{ t('localConversationDeleteAction') }}</button>
              </div>
            </div>
          </div>

          <details class="rule-draft-box">
            <summary>{{ t('htmlGuardAddRuleSummary') }}</summary>
            <div class="html-guard-presets" style="margin-top:8px">
              <button
                v-for="tmpl in BLANK_RULE_TEMPLATES"
                :key="tmpl.id"
                type="button"
                class="mini-ghost-btn"
                @click="applyBlankTemplate(tmpl)"
              >
                {{ t(tmpl.labelKey) }}
              </button>
            </div>
            <div class="rule-draft-grid">
              <input v-model="ruleDraft.title" type="text" class="html-guard-input" :placeholder="t('htmlGuardRuleTitlePh')" />
              <input v-model="ruleDraft.anchor_text" type="text" class="html-guard-input" :placeholder="t('htmlGuardRuleAnchorPh')" />
              <input v-model="ruleDraft.forbidden_text" type="text" class="html-guard-input" :placeholder="t('htmlGuardRuleForbiddenPh')" />
              <input v-model="ruleDraft.required_text" type="text" class="html-guard-input" :placeholder="t('htmlGuardRuleRequiredPh')" />
              <input v-model="ruleDraft.customer_quote" type="text" class="html-guard-input" :placeholder="t('htmlGuardRuleQuotePh')" />
              <input v-model="ruleDraft.expires_condition" type="text" class="html-guard-input" :placeholder="t('htmlGuardRuleExpiresPh')" />
              <label class="rule-promote-check">
                <input v-model="ruleDraft.promote_to_project" type="checkbox" />
                <span>{{ t('htmlGuardPromoteProjectLabel') }}</span>
              </label>
              <button type="button" class="primary-action-btn" :disabled="busy || !ruleDraft.title.trim()" @click="saveDraftRule">
                {{ t('htmlGuardSaveRuleBtn') }}
              </button>
            </div>
          </details>

          <pre v-if="exportPreview" class="rule-export-pre">{{ exportPreview }}</pre>
        </section>
      </div>
    </div>
  </div>
</template>

<style scoped>
.html-guard-backdrop{position:fixed;inset:0;z-index:1020;background:color-mix(in srgb,var(--bg-root) 82%,transparent);backdrop-filter:blur(6px);display:flex;align-items:center;justify-content:center;padding:1rem;scrollbar-gutter:stable}
.html-guard-dialog{display:flex;flex-direction:column;width:min(100%,72rem);max-height:92vh;background:var(--bg-primary);border:1px solid var(--border-color);border-radius:var(--radius-modal,12px);box-shadow:var(--shadow-lg);overflow:hidden}
.html-guard-header{display:flex;justify-content:space-between;align-items:flex-start;gap:12px;padding:12px 16px;border-bottom:1px solid var(--border-color);background:var(--bg-secondary)}
.html-guard-header h2{margin:0;font-size:var(--text-md);color:var(--text-primary)}
.html-guard-sub{margin:3px 0 0;font-size:var(--text-xs);color:var(--text-secondary)}
.html-guard-body{padding:14px 16px;overflow-y:auto;display:flex;flex-direction:column;gap:12px}
.html-guard-toolbar{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:8px;padding:10px;border:1px solid var(--border-color);border-radius:10px;background:var(--bg-secondary)}
.html-guard-presets,.html-guard-version-row,.rulebook-export-actions,.rule-item-actions,.finding-candidates{display:flex;flex-wrap:wrap;align-items:center;gap:6px}
.html-guard-version-row label{display:inline-flex;align-items:center;gap:4px;font-size:var(--text-xs);color:var(--text-secondary)}
.html-guard-sm-input{width:64px;height:28px;padding:0 7px;border-radius:6px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-xs)}
.html-guard-findings{display:flex;flex-direction:column;gap:8px}
.html-guard-summary-row{display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap}
.html-guard-receipt{margin:0;padding:8px 10px;border-radius:8px;background:var(--success-soft);color:var(--success-text);font-size:var(--text-xs)}
.html-guard-error{margin:0;padding:8px 10px;border-radius:8px;background:var(--error-soft);color:var(--error-text);font-size:var(--text-xs)}
.html-guard-finding{padding:10px 12px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-secondary);font-size:var(--text-xs)}
.html-guard-finding.sev-error{border-color:color-mix(in srgb,var(--color-error) 50%,var(--border-color));background:var(--error-soft)}
.html-guard-finding.sev-warning{border-color:color-mix(in srgb,var(--color-warning) 50%,var(--border-color));background:var(--warning-soft)}
.html-guard-finding.sev-info{border-color:color-mix(in srgb,var(--color-success) 45%,var(--border-color));background:var(--success-soft)}
.finding-head{display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:4px;color:var(--text-primary)}
.finding-badge{font-size:var(--text-2xs);padding:1px 6px;border-radius:999px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-secondary)}
.finding-quote{margin:6px 0 0;padding-left:8px;border-left:2px solid var(--accent-primary);color:var(--text-primary)}
.html-guard-preview-grid{display:grid;grid-template-columns:1fr 1fr;gap:10px}
.html-guard-pane{display:flex;flex-direction:column;gap:6px;border:1px solid var(--border-color);border-radius:10px;padding:8px;background:var(--bg-secondary)}
.pane-head{display:flex;justify-content:space-between;align-items:center;gap:8px;font-size:var(--text-xs);color:var(--text-secondary)}
.html-guard-frame{width:100%;height:190px;border:1px solid var(--border-color);border-radius:6px;background:var(--bg-primary)}
.html-guard-code{width:100%;font-family:monospace;font-size:var(--text-2xs);padding:6px;border-radius:6px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary)}
.html-guard-extra-row{display:grid;grid-template-columns:1fr 1fr;gap:8px}
.html-guard-input,.html-guard-select{height:30px;padding:0 9px;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-xs);min-width:0}
.html-guard-rulebook{border:1px solid var(--border-color);border-radius:10px;padding:10px;background:var(--bg-secondary);display:flex;flex-direction:column;gap:8px}
.rulebook-head{display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap}
.rulebook-head h3{margin:0;font-size:var(--text-sm);color:var(--text-primary)}
.rulebook-list{display:flex;flex-direction:column;gap:6px}
.rule-item{display:flex;justify-content:space-between;align-items:center;gap:8px;padding:7px 9px;border-radius:8px;background:var(--bg-primary);border:1px solid var(--border-color);font-size:var(--text-xs)}
.rule-item-main{display:flex;flex-wrap:wrap;align-items:center;gap:6px;color:var(--text-primary)}
.rule-draft-box{border-top:1px solid var(--border-color);padding-top:8px;font-size:var(--text-xs)}
.rule-draft-box summary{cursor:pointer;color:var(--text-primary);font-weight:500}
.rule-draft-grid{margin-top:8px;display:grid;grid-template-columns:1fr 1fr;gap:8px}
.rule-promote-check{display:flex;align-items:center;gap:6px;font-size:var(--text-xs);color:var(--text-primary)}
.rule-export-pre{margin:0;padding:10px;max-height:180px;overflow:auto;border-radius:8px;border:1px solid var(--border-color);background:var(--bg-primary);color:var(--text-primary);font-size:var(--text-2xs);white-space:pre-wrap}
.html-guard-mobile-tabs{display:none;gap:6px}
@media(max-width:760px){.html-guard-mobile-tabs{display:flex}.html-guard-preview-grid,.html-guard-extra-row,.rule-draft-grid{grid-template-columns:1fr}.html-guard-preview-grid[data-mobile-tab="cand"] .pane-prev,.html-guard-preview-grid[data-mobile-tab="prev"] .pane-cand{display:none}}
</style>
