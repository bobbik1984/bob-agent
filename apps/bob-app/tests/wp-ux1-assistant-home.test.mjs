import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parse, compileScript } from 'vue/compiler-sfc';
import {
  detectQuickTodoPrefix,
  parseNaturalTodo,
} from '../src/quick-todo-parser.mjs';
import {
  WORKSPACE_PANELS_STORAGE_KEY,
  countTodayPendingTodos,
  loadWorkspacePanelsPref,
  resolveAssistantFirstStartup,
  saveWorkspacePanelsPref,
  shouldShowDesktopWorkspacePanels,
} from '../src/assistant-home-entry.mjs';

const appVueSource = readFileSync(
  new URL('../src/App.vue', import.meta.url),
  'utf8',
);
const primaryChatPaneSource = readFileSync(
  new URL('../src/components/PrimaryChatPane.vue', import.meta.url),
  'utf8',
);
const zhLocale = JSON.parse(
  readFileSync(new URL('../src/locales/zh-CN.json', import.meta.url), 'utf8'),
);
const enLocale = JSON.parse(
  readFileSync(new URL('../src/locales/en-US.json', import.meta.url), 'utf8'),
);

test('detectQuickTodoPrefix distinguishes explicit quick-todo prefixes from normal chat', () => {
  assert.equal(detectQuickTodoPrefix('待办：明天交报价'), true);
  assert.equal(detectQuickTodoPrefix('待办 明天交报价'), true);
  assert.equal(detectQuickTodoPrefix('记一下：周五审门头'), true);
  assert.equal(detectQuickTodoPrefix('记待办 买材料'), true);
  assert.equal(detectQuickTodoPrefix('/todo check facade drawings'), true);
  assert.equal(detectQuickTodoPrefix('todo: call supplier'), true);

  // Bare keywords or regular assistant questions must stay chat messages.
  assert.equal(detectQuickTodoPrefix(''), false);
  assert.equal(detectQuickTodoPrefix('待办'), false);
  assert.equal(detectQuickTodoPrefix('待办：'), false);
  assert.equal(detectQuickTodoPrefix('/todo'), false);
  assert.equal(detectQuickTodoPrefix('帮我梳理一下今天的工作'), false);
});

test('parseNaturalTodo handles Chinese/English dates, civil-day vs timed todo contract, and unambiguous project tags', () => {
  const now = new Date(2026, 11, 17, 10, 0, 0, 0); // 2026-12-17 Thu
  const projects = [
    { id: 'proj_north', title: '北区商业', status: 'active' },
    { id: 'proj_south', title: '南区商业', status: 'active' },
    { id: 'proj_old', title: '北区商业', status: 'archived' },
    { id: 'proj-default', title: '默认', status: 'active' },
  ];

  // Date-only -> timing.due_date, endAt null
  const t1 = parseNaturalTodo('待办：明天给L711发条件图 #北区商业', { now, projects });
  assert.equal(t1.title, '给L711发条件图');
  assert.deepEqual(t1.timing, { due_date: '2026-12-18' });
  assert.equal(t1.endAt, null);
  assert.equal(t1.projectId, 'proj_north');
  assert.equal(t1.projectTitle, '北区商业');

  // Timed Chinese todo -> endAt numeric timestamp, empty timing
  const t2 = parseNaturalTodo('记一下 下午3点半开方案评审', { now, projects });
  assert.equal(t2.title, '开方案评审');
  assert.deepEqual(t2.timing, {});
  assert.equal(t2.endAt, new Date(2026, 11, 17, 15, 30, 0, 0).getTime());

  // Weekday next week -> 2026-12-23 (next week Wednesday)
  const t3 = parseNaturalTodo('/todo 下周三提交预算', { now, projects });
  assert.equal(t3.title, '提交预算');
  assert.deepEqual(t3.timing, { due_date: '2026-12-23' });

  // English relative + HH:MM
  const t4 = parseNaturalTodo('todo: tomorrow 09:45 call contractor', { now, projects });
  assert.equal(t4.title, 'call contractor');
  assert.equal(t4.endAt, new Date(2026, 11, 18, 9, 45, 0, 0).getTime());

  // Explicit M月D日 rolling to next year if already past in current year
  const t5 = parseNaturalTodo('1月5日整理竣工资料', { now, projects });
  assert.deepEqual(t5.timing, { due_date: '2027-01-05' });
  assert.equal(t5.title, '整理竣工资料');

  // Ambiguous project names (>1 active match) -> projectId stays null
  const t6 = parseNaturalTodo('对比北区商业和南区商业方案', { now, projects });
  assert.equal(t6.projectId, null);

  // Empty cleaned title falls back cleanly to stripped raw input
  const t7 = parseNaturalTodo('待办：明天', { now, projects });
  assert.equal(t7.title, '明天');
  assert.deepEqual(t7.timing, { due_date: '2026-12-18' });

  // Adjacent CJK characters after HH:MM (Codex P2-6)
  const t8 = parseNaturalTodo('待办：明天15:30交稿', { now, projects });
  assert.equal(t8.title, '交稿');
  assert.deepEqual(t8.timing, {});
  assert.equal(t8.endAt, new Date(2026, 11, 18, 15, 30, 0, 0).getTime());

  // ASCII word-boundary project matching prevents substring false positives (Codex P2-7)
  const projectsWithAi = [...projects, { id: 'p-ai', title: 'AI', status: 'active' }];
  const t9 = parseNaturalTodo('todo: repair chair', { now, projects: projectsWithAi });
  assert.equal(t9.projectId, null);
  const t10 = parseNaturalTodo('todo: #AI schema review', { now, projects: projectsWithAi });
  assert.equal(t10.projectId, 'p-ai');
  assert.equal(t10.title, 'schema review');
  const t11 = parseNaturalTodo('todo: 修复AI问题', { now, projects: projectsWithAi });
  assert.equal(t11.projectId, 'p-ai');
});

test('resolveAssistantFirstStartup always opens Main Assistant and surfaces resume target cleanly', () => {
  const remotePlan = resolveAssistantFirstStartup({
    assistantConversationId: 'conv_main',
    selectedLocalId: 'conv_proj_1',
    catalog: {
      conversations: [
        { id: 'conv_main', title: 'Agent' },
        { id: 'conv_proj_1', title: 'Mall Refactor' },
      ],
    },
    savedRemoteRaw: JSON.stringify({
      nodeId: 'vps2',
      session: { id: 'sess_9', title: 'codex-debug' },
    }),
    remoteNodes: [{ id: 'vps2', name: 'VPS2', enabled: true }],
  });
  assert.equal(remotePlan.initialSessionId, 'conv_main');
  assert.equal(remotePlan.resumeTarget?.kind, 'remote');
  assert.equal(remotePlan.resumeTarget?.title, 'codex-debug');

  // Disabled node falls back cleanly to non-archived local engineering conversation
  const localFallbackPlan = resolveAssistantFirstStartup({
    assistantConversationId: 'conv_main',
    selectedLocalId: 'conv_proj_1',
    catalog: {
      conversations: [
        { id: 'conv_main', title: 'Agent' },
        { id: 'conv_proj_1', title: 'Mall Refactor' },
      ],
    },
    savedRemoteRaw: JSON.stringify({ nodeId: 'vps2', session: { id: 'sess_9', title: 'codex-debug' } }),
    remoteNodes: [{ id: 'vps2', name: 'VPS2', enabled: false }],
  });
  assert.equal(localFallbackPlan.initialSessionId, 'conv_main');
  assert.equal(localFallbackPlan.resumeTarget?.kind, 'local');
  assert.equal(localFallbackPlan.resumeTarget?.id, 'conv_proj_1');

  // Archived local session is ignored
  const cleanPlan = resolveAssistantFirstStartup({
    assistantConversationId: 'conv_main',
    selectedLocalId: 'conv_arch',
    catalog: {
      conversations: [
        { id: 'conv_main', title: 'Agent' },
        { id: 'conv_arch', title: 'Old', archived_at: 12345 },
      ],
    },
  });
  assert.equal(cleanPlan.initialSessionId, 'conv_main');
  assert.equal(cleanPlan.resumeTarget, null);
});

test('shouldShowDesktopWorkspacePanels, storage prefs, and countTodayPendingTodos behave deterministically', () => {
  const store = new Map();
  const mockStorage = {
    getItem: k => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => { store.set(k, String(v)); },
  };
  assert.equal(loadWorkspacePanelsPref(mockStorage), false);
  assert.equal(saveWorkspacePanelsPref(true, mockStorage), true);
  assert.equal(store.get(WORKSPACE_PANELS_STORAGE_KEY), '1');
  assert.equal(loadWorkspacePanelsPref(mockStorage), true);

  // Main assistant on desktop starts calm (collapsed) unless user expanded
  assert.equal(
    shouldShowDesktopWorkspacePanels({
      isCompact: false,
      activeDrawer: 'chat',
      settingsOpen: false,
      isMainAssistant: true,
      hasRemoteConversation: false,
      userExpanded: false,
    }),
    false,
  );
  assert.equal(
    shouldShowDesktopWorkspacePanels({
      isCompact: false,
      activeDrawer: 'chat',
      settingsOpen: false,
      isMainAssistant: true,
      hasRemoteConversation: false,
      userExpanded: true,
    }),
    true,
  );
  // Specific project/remote conversations also stay clean & full-width unless explicitly expanded
  assert.equal(
    shouldShowDesktopWorkspacePanels({
      isCompact: false,
      activeDrawer: 'chat',
      settingsOpen: false,
      isMainAssistant: false,
      hasRemoteConversation: false,
      userExpanded: false,
    }),
    false,
  );
  assert.equal(
    shouldShowDesktopWorkspacePanels({
      isCompact: false,
      activeDrawer: 'chat',
      settingsOpen: false,
      isMainAssistant: false,
      hasRemoteConversation: true,
      userExpanded: true,
    }),
    true,
  );

  const now = new Date(2026, 11, 17, 10, 0, 0, 0);
  const summary = countTodayPendingTodos(
    [
      { id: '1', kind: 'todo', status: 'scheduled', timing: { due_date: '2026-12-17' } },
      { id: '2', kind: 'todo', status: 'scheduled', timing: {} },
      { id: '3', kind: 'todo', status: 'completed', timing: { due_date: '2026-12-17' } },
      { id: '4', kind: 'event', status: 'scheduled', start_at: now.getTime() + 3600_000 },
    ],
    now,
  );
  // Events are excluded from pending todo summary counts (Codex P2-9)
  assert.equal(summary.totalPending, 2);
  assert.equal(summary.dueToday, 1);
});

test('App.vue and PrimaryChatPane.vue compile cleanly with i18n parity, CSS tokens, zero emoji, and existing anchors preserved', () => {
  for (const [name, src] of [
    ['App.vue', appVueSource],
    ['PrimaryChatPane.vue', primaryChatPaneSource],
  ]) {
    const { descriptor } = parse(src, { filename: name });
    const compiled = compileScript(descriptor, { id: name, inlineTemplate: true });
    assert.ok(compiled.content, `${name} must compile`);

    const styleMatch = src.match(/<style[^>]*>([\s\S]*?)<\/style>/g) || [];
    for (const block of styleMatch) {
      assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(block), false, `${name} has hardcoded hex color`);
      assert.equal(/\b(?:rgb|rgba|hsl|hsla|oklch)\s*\(/i.test(block), false, `${name} has hardcoded rgb/hsl/oklch`);
    }
    assert.equal(/\p{Extended_Pictographic}/u.test(src), false, `${name} must contain zero decorative emoji`);
  }

  // Exact locale symmetry & UX1 keys present
  const zhKeys = Object.keys(zhLocale).sort();
  const enKeys = Object.keys(enLocale).sort();
  assert.deepEqual(zhKeys, enKeys);
  for (const key of [
    'ux1OpenWorkspaceBtn',
    'ux1HideWorkspaceBtn',
    'ux1ResumeBannerLabel',
    'ux1ResumeBtn',
    'ux1QuickTodoBtn',
    'ux1QuickTodoReceipt',
    'ux1UndoBtn',
    'ux1ViewTodosBtn',
    'ux1TodayTodosSummary',
    'ux1ChipQuickTodo',
    'ux1ChipQuickTodoPrefix',
    'ux1ChipReviewToday',
    'ux1ChipReviewTodayPrompt',
    'ux1ChipTriageInbox',
    'ux1QuickTodoFailed',
  ]) {
    assert.ok(String(zhLocale[key] || '').trim().length > 0, `zh-CN missing ${key}`);
    assert.ok(String(enLocale[key] || '').trim().length > 0, `en-US missing ${key}`);
  }

  // Codex P1/P2 wiring invariants
  const chatSessionSource = readFileSync(
    new URL('../src/composables/useChatSession.mjs', import.meta.url),
    'utf8',
  );
  const personalOpsSource = readFileSync(
    new URL('../src/composables/usePersonalOps.mjs', import.meta.url),
    'utf8',
  );
  assert.match(chatSessionSource, /await captureQuickTodoFromComposer\(/);
  assert.ok(chatSessionSource.includes('draftMutationEpoch'));
  assert.ok(chatSessionSource.includes('persistConversationDraftSnapshot'));
  assert.ok(personalOpsSource.includes('ctx.catalog?.value?.projects'));
  assert.ok(chatSessionSource.includes('!composerAttachments.value.length'));
  assert.ok(
    chatSessionSource.indexOf("if (drawer === 'settings')") <
      chatSessionSource.indexOf('drawer = normalizePrimaryDrawer(drawer)'),
    'switchPrimaryDrawer must handle settings before normalizing to primary drawers',
  );
  assert.ok(primaryChatPaneSource.includes('send({ directText: text })'));

  // Existing anchors from phase-a-ux and jarvis-dual-mode
  assert.ok(primaryChatPaneSource.includes('openComposerFilePicker'));
  assert.ok(primaryChatPaneSource.includes('class="composer-model-pill"'));
  assert.ok(primaryChatPaneSource.includes('class="jarvis-worker-banner"'));
  assert.ok(primaryChatPaneSource.includes('class="worker-step-ledger"'));
  assert.ok(primaryChatPaneSource.includes('cancelWorkerTask'));
  assert.ok(appVueSource.includes('showDesktopWorkspacePanels'));
});
