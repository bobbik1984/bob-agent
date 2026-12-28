/**
 * Shared curated harness model/effort lists and pure New Task helper utilities.
 * Keeps `DshSessions.vue`, `SidebarCreateForm.vue`, and `useChatSession.mjs`
 * aligned on the latest SSOT model catalog and workspace auto-bootstrap behavior.
 */

export const HARNESS_FALLBACK_MODELS = {
  codex: [
    { id: 'gpt-6.3-astra', label: 'GPT-6.3-Astra', efforts: ['low', 'medium', 'high', 'xhigh'] },
    { id: 'gpt-6.2-sol', label: 'GPT-6.2-Sol', efforts: ['low', 'medium', 'high', 'xhigh'] },
  ],
  claude: [
    { id: 'sonnet', label: 'Claude Sonnet', efforts: ['low', 'medium', 'high'] },
    { id: 'opus', label: 'Claude Opus', efforts: ['low', 'medium', 'high'] },
    { id: 'haiku', label: 'Claude Haiku', efforts: ['low', 'medium', 'high'] },
  ],
  grok: [
    { id: 'grok-4.7', label: 'Grok 4.7', efforts: ['low', 'medium', 'high'] },
    { id: 'grok-4.7-build-fast', label: 'Grok 4.7 Build Fast', efforts: ['low', 'medium', 'high'] },
    { id: 'grok-4.6', label: 'Grok 4.6', efforts: ['low', 'medium', 'high'] },
    { id: 'grok-4.5', label: 'Grok 4.5', efforts: ['low', 'medium', 'high'] },
  ],
  copilot: [
    { id: 'claude-sonnet-4.5', label: 'Claude Sonnet 4.5' },
    { id: 'gpt-5', label: 'GPT-5' },
  ],
  pi: [
    { id: 'deepseek-chat', label: 'DeepSeek Chat', efforts: ['low', 'medium', 'high'] },
    { id: 'deepseek-reasoner', label: 'DeepSeek Reasoner', efforts: ['low', 'medium', 'high'] },
  ],
  dsh: [
    { id: 'deepseek-chat', label: 'DeepSeek Chat', efforts: ['low', 'medium', 'high'] },
    { id: 'deepseek-reasoner', label: 'DeepSeek Reasoner', efforts: ['low', 'medium', 'high'] },
  ],
};

export const EFFORT_I18N_KEYS = {
  low: 'effortLow',
  medium: 'effortMedium',
  high: 'effortHigh',
  xhigh: 'effortXHigh',
  max: 'effortMax',
  ultra: 'effortUltra',
};

export const CREATION_PERMISSION_OPTIONS = [
  { value: 'full_auto', labelKey: 'createPermissionFullAuto' },
  { value: 'workspace_auto', labelKey: 'createPermissionWorkspaceAuto' },
  { value: 'read_only', labelKey: 'createPermissionReadOnly' },
];

export function resolveModelLabel(harness, modelId, dynamicModels) {
  const id = String(modelId || '').trim();
  if (!id) return '';
  const pools = [
    ...(Array.isArray(dynamicModels) ? dynamicModels : []),
    ...(HARNESS_FALLBACK_MODELS[harness] || []),
  ];
  const matched = pools.find(m => m && String(m.id || '').toLowerCase() === id.toLowerCase());
  return matched?.label || id;
}

export function resolveEffortLabel(effort, translate = k => k) {
  const key = String(effort || '').trim().toLowerCase();
  if (!key) return '';
  const raw = EFFORT_I18N_KEYS[key] ? translate(EFFORT_I18N_KEYS[key]) : key;
  return String(raw || key).replace(/^(?:思考|Effort)\s*[:：]\s*/i, '');
}

export function buildHarnessModelOptions(harness, dynamicModels, defaultLabel, observedModel = '') {
  const def = [{ value: '', label: defaultLabel }];
  const list = Array.isArray(dynamicModels) && dynamicModels.length > 0
    ? dynamicModels
    : (HARNESS_FALLBACK_MODELS[harness] || []);
  const out = list.map(m => ({ value: m.id, label: m.label || m.id }));
  const obs = String(observedModel || '').trim();
  if (obs && !out.some(o => String(o.value || '').toLowerCase() === obs.toLowerCase())) {
    out.push({ value: obs, label: resolveModelLabel(harness, obs, dynamicModels) });
  }
  return [...def, ...out];
}

export function buildHarnessEffortOptions(harness, selectedModel, dynamicModels, defaultLabel, translate = k => k) {
  const def = { value: '', label: defaultLabel };
  const list = Array.isArray(dynamicModels) && dynamicModels.length > 0
    ? dynamicModels
    : (HARNESS_FALLBACK_MODELS[harness] || []);
  let efforts = ['low', 'medium', 'high'];
  if (Array.isArray(list) && list.length > 0) {
    const matched = list.find(m => m.id === selectedModel) || list[0];
    if (Array.isArray(matched?.efforts) && matched.efforts.length > 0) {
      efforts = matched.efforts;
    }
  }
  return [
    def,
    ...efforts.map(e => ({
      value: e,
      label: EFFORT_I18N_KEYS[e] ? translate(EFFORT_I18N_KEYS[e]) : e,
    })),
  ];
}

export function deriveConversationTitle(firstMessage, fallbackWorkspace = '') {
  const lines = String(firstMessage || '').replace(/\r/g, '\n').split('\n');
  for (const rawLine of lines) {
    let line = rawLine.trim();
    if (!line) continue;
    line = line.replace(/^#{1,6}\s*/, '');
    line = line.replace(/^(?:项目任务|任务|Task|Project)\s*[:：]\s*/i, '');
    line = line.replace(/\s+/g, ' ').trim();
    if (!line) continue;
    if (line.length <= 48) return line;
    return `${line.slice(0, 47).trimEnd()}…`;
  }
  const ws = String(fallbackWorkspace || '').trim().replace(/[\\/]+$/, '');
  if (ws) {
    const base = ws.split(/[\\/]/).filter(Boolean).pop();
    if (base) return base.slice(0, 48);
  }
  return '';
}

export function isAbsoluteWorkspacePath(raw) {
  const s = String(raw || '').trim();
  if (!s) return false;
  return (
    s.startsWith('/') ||
    s.startsWith('~') ||
    s.startsWith('\\\\') ||
    /^[A-Za-z]:[\\/]/.test(s)
  );
}

export function splitParentAndSlug(absPath) {
  const normalized = String(absPath || '').trim().replace(/[\\/]+$/, '');
  if (!normalized) return null;
  const idx = Math.max(normalized.lastIndexOf('/'), normalized.lastIndexOf('\\'));
  if (idx < 0) return null;
  let parentDir = normalized.slice(0, idx);
  const slug = normalized.slice(idx + 1).trim();
  if (!slug) return null;
  if (!parentDir) parentDir = '/';
  if (/^[A-Za-z]:$/.test(parentDir)) parentDir += '\\';
  return { parentDir, slug };
}

export function mapCreationErrorKey(err) {
  const raw = String(err?.message || err || '').trim();
  const code = raw.toUpperCase();
  if (code.includes('HOST_PATH_EMPTY')) {
    return { key: 'createWorkspaceRequired', detail: raw };
  }
  if (code.includes('HOST_DIR_NOT_FOUND')) {
    return { key: 'createWorkspaceNotFound', detail: raw };
  }
  if (
    code.includes('BOOTSTRAP_') ||
    code.includes('NODE_BOOTSTRAP_FAILED')
  ) {
    return { key: 'createBootstrapFailed', detail: raw };
  }
  if (code.includes('NODE_NOT_PAIRED_BOB_NODE') || code.includes('DSH_CONNECTION_REQUIRED')) {
    return { key: 'createNodeNotPaired', detail: raw };
  }
  if (code.includes('HARNESS_EXECUTABLE_MISSING')) {
    return { key: 'createToolExecutableMissing', detail: raw };
  }
  if (code.includes('HARNESS_SESSION_BUSY')) {
    return { key: 'createSessionBusy', detail: raw };
  }
  if (code.includes('HARNESS_WORKSPACE_MISSING')) {
    return { key: 'createWorkspaceNotFound', detail: raw };
  }
  if (code.includes('HARNESS_SETUP_INVALID') || code.includes('DSH_TEXT_REQUIRED')) {
    return { key: 'createFirstMessageRequired', detail: raw };
  }
  return { key: 'createItemFailed', detail: raw };
}
