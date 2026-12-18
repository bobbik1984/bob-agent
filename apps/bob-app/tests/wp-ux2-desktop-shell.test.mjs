import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { compileScript, parse } from 'vue/compiler-sfc';
import {
  acquireFramelessClass,
  DESKTOP_WELCOME_STORAGE_KEY,
  hasAnyConfiguredModelKey,
  isDesktopTauriWindow,
  isInteractiveDragTarget,
  loadDesktopWelcomeDismissed,
  releaseFramelessClass,
  saveDesktopWelcomeDismissed,
  shouldShowDesktopWelcome,
} from '../src/desktop-window-controls.mjs';

const controlsVue = readFileSync(
  new URL('../src/components/DesktopWindowControls.vue', import.meta.url),
  'utf8',
);
const welcomeVue = readFileSync(
  new URL('../src/components/DesktopWelcomeOverlay.vue', import.meta.url),
  'utf8',
);
const switcherVue = readFileSync(
  new URL('../src/components/SessionSwitcherPopover.vue', import.meta.url),
  'utf8',
);
const workViewVue = readFileSync(
  new URL('../src/views/WorkView.vue', import.meta.url),
  'utf8',
);
const kernelBridgeSource = readFileSync(
  new URL('../src/kernel-bridge.mjs', import.meta.url),
  'utf8',
);
const appVue = readFileSync(new URL('../src/App.vue', import.meta.url), 'utf8');
const tauriConf = JSON.parse(
  readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'),
);
const capJson = JSON.parse(
  readFileSync(new URL('../src-tauri/capabilities/default.json', import.meta.url), 'utf8'),
);
const zhLocale = JSON.parse(
  readFileSync(new URL('../src/locales/zh-CN.json', import.meta.url), 'utf8'),
);
const enLocale = JSON.parse(
  readFileSync(new URL('../src/locales/en-US.json', import.meta.url), 'utf8'),
);

test('desktop Tauri detection excludes browser preview, bob-node web, and mobile user agents', () => {
  assert.equal(isDesktopTauriWindow({}, { userAgent: 'Mozilla/5.0' }), false);
  assert.equal(
    isDesktopTauriWindow({ __TAURI_INTERNALS__: {} }, { userAgent: 'Mozilla/5.0 Windows NT 10.0' }),
    true,
  );
  assert.equal(
    isDesktopTauriWindow({ __TAURI_INTERNALS__: {} }, { userAgent: 'Mozilla/5.0 Android 14' }),
    false,
  );
  assert.equal(
    isDesktopTauriWindow(
      { __TAURI__: {}, __BOB_NODE_RUNTIME__: true },
      { userAgent: 'Mozilla/5.0 Windows NT 10.0' },
    ),
    false,
  );
});

test('isInteractiveDragTarget skips buttons, inputs, links, and data-no-drag', () => {
  const mkTarget = match => ({ closest: sel => (match ? { sel } : null) });
  assert.equal(isInteractiveDragTarget(null), false);
  assert.equal(isInteractiveDragTarget(mkTarget(false)), false);
  assert.equal(isInteractiveDragTarget(mkTarget(true)), true);
});

test('hasAnyConfiguredModelKey ignores non-LLM search services and shouldShowDesktopWelcome gates desktop first-run', () => {
  assert.equal(hasAnyConfiguredModelKey({ tavily: true, tinyfish: true, deepseek: false }), false);
  assert.equal(hasAnyConfiguredModelKey({ deepseek: true }), true);

  assert.equal(
    shouldShowDesktopWelcome({
      isDesktopTauri: false,
      loading: false,
      hasConfiguredProvider: false,
      homeConfigured: false,
      dismissed: false,
    }),
    false,
  );
  assert.equal(
    shouldShowDesktopWelcome({
      isDesktopTauri: true,
      loading: true,
      hasConfiguredProvider: false,
      homeConfigured: false,
      dismissed: false,
    }),
    false,
  );
  assert.equal(
    shouldShowDesktopWelcome({
      isDesktopTauri: true,
      loading: false,
      hasConfiguredProvider: false,
      homeConfigured: false,
      dismissed: false,
    }),
    true,
  );
  assert.equal(
    shouldShowDesktopWelcome({
      isDesktopTauri: true,
      loading: false,
      hasConfiguredProvider: true,
      homeConfigured: false,
      dismissed: false,
    }),
    false,
  );

  const mem = new Map();
  const storage = {
    getItem: k => (mem.has(k) ? mem.get(k) : null),
    setItem: (k, v) => mem.set(k, String(v)),
    removeItem: k => mem.delete(k),
  };
  assert.equal(loadDesktopWelcomeDismissed(storage), false);
  assert.equal(saveDesktopWelcomeDismissed(true, storage), true);
  assert.equal(mem.get(DESKTOP_WELCOME_STORAGE_KEY), '1');
  assert.equal(loadDesktopWelcomeDismissed(storage), true);
  saveDesktopWelcomeDismissed(false, storage);
  assert.equal(loadDesktopWelcomeDismissed(storage), false);

  // Module-level frameless class refcounting across multiple DesktopWindowControls mounts (Codex P2-2)
  const classes = new Set();
  const mockDoc = {
    documentElement: {
      classList: {
        add: c => classes.add(c),
        remove: c => classes.delete(c),
      },
    },
  };
  assert.equal(acquireFramelessClass(mockDoc), 1);
  assert.equal(classes.has('is-desktop-frameless'), true);
  assert.equal(acquireFramelessClass(mockDoc), 2);
  assert.equal(releaseFramelessClass(mockDoc), 1);
  assert.equal(classes.has('is-desktop-frameless'), true);
  assert.equal(releaseFramelessClass(mockDoc), 0);
  assert.equal(classes.has('is-desktop-frameless'), false);
});

test('Tauri frameless config, permissions, Vue SFCs, CSS tokens, zero emoji, and locale parity hold', () => {
  assert.equal(tauriConf.app.windows[0].decorations, false);
  assert.equal(tauriConf.app.windows[0].shadow, true);
  for (const perm of [
    'core:window:allow-start-dragging',
    'core:window:allow-minimize',
    'core:window:allow-toggle-maximize',
    'core:window:allow-close',
    'core:window:allow-is-maximized',
  ]) {
    assert.ok(capJson.permissions.includes(perm), `missing capability ${perm}`);
  }

  for (const [name, src] of [
    ['DesktopWindowControls.vue', controlsVue],
    ['DesktopWelcomeOverlay.vue', welcomeVue],
    ['SessionSwitcherPopover.vue', switcherVue],
    ['WorkView.vue', workViewVue],
    ['App.vue', appVue],
  ]) {
    const { descriptor } = parse(src, { filename: name });
    const compiled = compileScript(descriptor, { id: name, inlineTemplate: true });
    assert.ok(compiled.content, `${name} must compile`);
    const styleBlocks = src.match(/<style[^>]*>([\s\S]*?)<\/style>/g) || [];
    for (const block of styleBlocks) {
      assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(block), false, `${name} has hardcoded hex`);
      assert.equal(/\b(?:rgb|rgba|hsl|hsla|oklch)\s*\(/i.test(block), false, `${name} has hardcoded color fn`);
    }
    assert.equal(/\p{Extended_Pictographic}/u.test(src), false, `${name} must have zero decorative emoji`);
  }

  assert.ok(appVue.split('\n').length < 500, 'App.vue must remain < 500 lines');
  assert.equal(appVue.includes('OnboardingWizard'), false);
  assert.equal(appVue.includes('fetchOnboardingStatus'), false);
  assert.equal(appVue.includes('DesktopRightSidebar'), false);
  assert.ok(appVue.includes('SessionSwitcherPopover'));
  assert.ok(appVue.includes('NavigationDrawer'));
  assert.ok(appVue.includes("switchPrimaryDrawer('work')"));
  assert.ok(kernelBridgeSource.includes("call('app_conversation_move'"));
  assert.ok(workViewVue.includes("'move-conversation'"));
  // Codex P1-1 / P2-3: Pointer-events drag keeps Tauri native OS dragDropEnabled intact without HTML5 draggable
  assert.equal(workViewVue.includes('draggable="true"'), false);
  assert.ok(workViewVue.includes('startPointerDrag'));
  assert.ok(workViewVue.includes('data-drop-target'));
  assert.ok(workViewVue.includes('ux2WorkMoveFailed'));
  // Codex P1-2: SessionSwitcherPopover retains remote node directory & local rename/delete
  assert.ok(switcherVue.includes('ConversationDirectory'));
  assert.ok(switcherVue.includes('renameLocalConversation'));
  assert.ok(switcherVue.includes('deleteLocalConversation'));
  assert.ok(appVue.includes('topbar-orb-home'));
  assert.ok(appVue.includes('<JarvisOrb'));
  assert.ok(appVue.includes('@click="openAssistant"'));
  assert.ok(switcherVue.indexOf('ux2-switcher-main') >= 0);
  assert.ok(switcherVue.indexOf('ux2-switcher-main') < switcherVue.indexOf(`v-if="panelTab === 'quick'"`));
  const useChatSessionSource = readFileSync(new URL('../src/composables/useChatSession.mjs', import.meta.url), 'utf8');
  const switchDrawerBlock = useChatSessionSource.slice(
    useChatSessionSource.indexOf('async function switchPrimaryDrawer'),
    useChatSessionSource.indexOf('function toggleSettingsHome'),
  );
  assert.ok(switchDrawerBlock.includes('await openAssistant()'));
  // Codex P1-3: Welcome overlay checks save confirmation before dismissing
  const modelHubSource = readFileSync(new URL('../src/composables/useModelHub.mjs', import.meta.url), 'utf8');
  assert.ok(modelHubSource.includes('KEY_SAVE_UNCONFIRMED'));
  assert.ok(welcomeVue.includes('ux2WelcomeSaveError'));
  assert.ok(welcomeVue.includes('if (!saved)'));

  const zhKeys = Object.keys(zhLocale).sort();
  const enKeys = Object.keys(enLocale).sort();
  assert.deepEqual(zhKeys, enKeys);
  for (const k of [
    'backToMainAgent',
    'backToMainAgentTitle',
    'ux2WindowMinimize',
    'ux2WindowMaximize',
    'ux2WindowRestore',
    'ux2WindowClose',
    'ux2WelcomeTitle',
    'ux2WelcomeSubtitle',
    'ux2WelcomeContinueBtn',
    'ux2WelcomeSkipOfflineBtn',
    'ux2WelcomeSaveKeyBtn',
    'ux2WelcomeConnectHomeBtn',
    'ux2BackToWorkBtn',
    'ux2SessionSearchPlaceholder',
    'ux2NoMatchingSessions',
    'ux2WorkSearchPlaceholder',
    'ux2CloudNodesBtn',
    'ux2WorkCardSummary',
    'ux2WorkCardEmpty',
    'ux2WorkNoMatch',
    'ux2WorkBackAllBtn',
    'ux2WorkSessionsHeading',
    'ux2WorkNoSessionsHint',
    'ux2WorkUnassignedTitle',
    'ux2WorkUnassignedOption',
    'ux2WorkMoveToLabel',
    'ux2WorkDropHereHint',
    'ux2WelcomeSaveError',
    'ux2SwitcherTabQuick',
    'ux2SwitcherTabDirectory',
    'ux2SwitcherActionError',
    'ux2BrowseRemoteSessions',
    'ux2WorkMoveFailed',
  ]) {
    assert.ok(String(zhLocale[k] || '').trim().length > 0, `zh missing ${k}`);
    assert.ok(String(enLocale[k] || '').trim().length > 0, `en missing ${k}`);
  }
});
