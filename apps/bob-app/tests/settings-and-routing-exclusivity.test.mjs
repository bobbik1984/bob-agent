import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parse, compileScript, compileTemplate } from 'vue/compiler-sfc';
import {
  SETTINGS_MOBILE_GROUPS,
  SETTINGS_SECTIONS,
  SETTINGS_SECTION_IDS,
  normalizeSettingsTab,
  normalizeSettingsView,
  resolveSettingsTopbarTitleKey,
} from '../src/settings-ia.mjs';

function readSrc(rel) {
  return readFileSync(new URL(`../src/${rel}`, import.meta.url), 'utf8');
}

test('Settings IA registry enforces 7 unique sections with 1:1 desktop/mobile parity', () => {
  assert.equal(SETTINGS_SECTIONS.length, 7);
  assert.equal(new Set(SETTINGS_SECTION_IDS).size, 7);
  assert.ok(SETTINGS_SECTION_IDS.includes('privacy'));
  assert.ok(SETTINGS_SECTION_IDS.includes('tasks'));

  const mobileIds = SETTINGS_MOBILE_GROUPS.flatMap(g => [...g.sectionIds]);
  assert.equal(mobileIds.length, 7);
  assert.equal(new Set(mobileIds).size, 7);
  assert.deepEqual([...mobileIds].sort(), [...SETTINGS_SECTION_IDS].sort());

  assert.equal(normalizeSettingsTab('privacy'), 'privacy');
  assert.equal(normalizeSettingsTab('nonexistent'), 'model');
  assert.equal(normalizeSettingsView('main'), 'home');
  assert.equal(normalizeSettingsView('provider'), 'provider');
  assert.equal(normalizeSettingsView('about'), 'about');
});

test('resolveSettingsTopbarTitleKey prevents stale Connection title on mobile Settings root', () => {
  assert.equal(
    resolveSettingsTopbarTitleKey({
      settingsOpen: true,
      activeDrawer: 'settings',
      settingsView: 'home',
      settingsTab: 'connection',
      settingsMobileRoot: true,
      isCompact: true,
    }),
    'settings',
  );
  assert.equal(
    resolveSettingsTopbarTitleKey({
      settingsOpen: true,
      activeDrawer: 'settings',
      settingsView: 'home',
      settingsTab: 'privacy',
      settingsMobileRoot: false,
      isCompact: true,
    }),
    'privacyTrustTitle',
  );
  assert.equal(
    resolveSettingsTopbarTitleKey({
      settingsOpen: true,
      activeDrawer: 'settings',
      settingsView: 'provider',
      settingsTab: 'model',
      settingsMobileRoot: false,
      isCompact: true,
    }),
    'directModelProvider',
  );
  assert.equal(
    resolveSettingsTopbarTitleKey({
      settingsOpen: true,
      activeDrawer: 'settings',
      settingsView: 'about',
      settingsTab: 'model',
      settingsMobileRoot: false,
      isCompact: true,
    }),
    'aboutFooterTitle',
  );
});

test('P0 mutual-exclusion & routing invariants hold across App, Welcome, QuickNote, and composables', () => {
  const appVue = readSrc('App.vue');
  assert.equal(appVue.includes('@open-settings="settingsOpen = true"'), false, 'More -> Settings must never mutate settingsOpen directly');
  assert.ok(appVue.includes('@open-settings="openSettings()"'));
  assert.ok(appVue.includes('v-if="!settingsOpen && activeDrawer === \'schedule\'"'), 'ScheduleView must be mutually exclusive with Settings');
  assert.ok(
    appVue.includes("v-if=\"!settingsOpen && (activeDrawer === 'knowledge' || activeDrawer === 'inbox')\""),
    'KnowledgeView must be mutually exclusive with Settings',
  );
  assert.ok(appVue.split(/\r?\n/).length < 500, 'App.vue must stay under 500 lines');

  const welcomeVue = readSrc('components/DesktopWelcomeOverlay.vue');
  assert.equal(welcomeVue.includes("settingsView.value = 'main'"), false, 'DesktopWelcomeOverlay must not write invalid "main" settingsView');
  assert.ok(welcomeVue.includes("openSettings({ tab: 'connection' })"));

  const quickNoteVue = readSrc('components/QuickNoteOverlay.vue');
  assert.ok(
    quickNoteVue.includes("activeDrawer === 'chat' && !settingsOpen && !navigationOpen && !projectDetailOpen"),
    'QuickNote floating pencil must hide in Settings, modals, and non-chat tabs',
  );

  const knowledgeVue = readSrc('views/KnowledgeView.vue');
  assert.ok(knowledgeVue.includes('shell?.knowledgeSubtab'), 'KnowledgeView must preserve activeSubtab across Settings round-trip');

  const workNodeSrc = readSrc('composables/useOnlineWorkNode.mjs');
  assert.ok(workNodeSrc.includes('activateLocalConversation'), 'Work conversation creation must clear remote selection via activateLocalConversation');

  const personalOpsSrc = readSrc('composables/usePersonalOps.mjs');
  assert.ok(personalOpsSrc.includes('activateLocalConversation'), 'Todo session creation must clear remote selection via activateLocalConversation');

  const shareIntakeVue = readSrc('components/ShareIntakeSheet.vue');
  assert.ok(shareIntakeVue.includes('navigateToChat'), 'ShareIntakeSheet must use navigateToChat instead of toggling chat drawer');
});

test('SettingsView, SettingsSwitch, and HomeConnection satisfy IA, persistence, and zero-nesting invariants', () => {
  const settingsVue = readSrc('views/SettingsView.vue');
  assert.equal(settingsVue.includes('mobile-settings-back-bar'), false, 'Single contextual mobile Settings topbar only (no duplicate back bar)');
  assert.equal(settingsVue.includes('open-device-subpage'), false, 'No duplicate Device/Connection jump card inside Model tab');
  assert.equal(settingsVue.includes('>WP-P1<'), false, 'No internal WP-P1 badge in user-facing Privacy settings');
  assert.ok(settingsVue.includes("settingsTab === 'privacy'"), 'Privacy must have its own dedicated section');
  assert.ok(settingsVue.includes('capSaveError'), 'Spend cap must surface persistence errors instead of false success');
  assert.ok(settingsVue.includes('handleHomeConnected'), 'HomeConnection @connected must check active Connection section before dismissing Settings');

  const appearanceStart = settingsVue.indexOf("settingsTab === 'appearance'");
  const providerStart = settingsVue.indexOf("settingsView === 'provider'", appearanceStart);
  assert.ok(appearanceStart > 0 && providerStart > appearanceStart, 'Appearance and Provider blocks must exist in order');
  const appearanceSlice = settingsVue.slice(appearanceStart, providerStart);
  assert.ok(appearanceSlice.length > 50, 'Appearance slice must be non-empty');
  assert.equal(appearanceSlice.includes('hub-card'), false, 'Appearance must not nest hub-card around settings rows');
  assert.equal(appearanceSlice.includes('settings-card'), false, 'Appearance must use flat settings-row inside single inset-group-card');
  assert.equal(appearanceSlice.includes('securityLock'), false, 'Security Lock belongs in Privacy, not Appearance');
  assert.ok(settingsVue.includes('confirmedCapUsd'), 'Spend cap must retain confirmed cap independently of edited input');
  assert.ok(settingsVue.includes('spent_usd'), 'Spend cap must read actual spent_usd response field');
  assert.ok(settingsVue.includes(':disabled="isRemoteChatActive"'), 'Local execution route must disable during remote sessions');

  const appVue = readSrc('App.vue');
  assert.ok(appVue.includes('settingsOpen.value && !jarvisHome?.activeTakeover?.value'), 'Global Escape in App must yield when VirtualBrowserModal takeover is active');

  const chatSessionSrc = readSrc('composables/useChatSession.mjs');
  assert.equal(chatSessionSrc.includes('projectDetailOpen.value = false'), false, 'Must call closeProjectDetail() instead of mutating readonly computed');
  assert.ok(chatSessionSrc.includes('switchSettingsTab(normalized, { view: normalizedView })'), 'openSettings must preserve requested view (e.g. provider)');
  assert.ok(chatSessionSrc.includes('composerAttachments.value = []'), 'activateLocalConversation must clear stale attachments');
  assert.ok(chatSessionSrc.includes('attachmentSessionEpoch !== startEpoch'), 'handleComposerFiles must abort stale cross-conversation attachment loops');
  assert.ok(chatSessionSrc.includes('sessionId.value === targetSession && !remoteConversation.value'), 'routeGet must guard against stale session responses');
  assert.ok(chatSessionSrc.includes('event.stopPropagation();'), 'settingsKeydown Escape must stop propagation so App global handler does not double-navigate');

  const jarvisHomeSrc = readSrc('composables/useJarvisHome.mjs');
  assert.ok(
    jarvisHomeSrc.includes('proactivitySeq') &&
      jarvisHomeSrc.includes('confirmedProactivitySeq') &&
      jarvisHomeSrc.includes('confirmedProactivity = { ...next }'),
    'saveProactivity and refreshProactivity must keep confirmedProactivity monotonic',
  );

  const virtualBrowserSrc = readSrc('components/VirtualBrowserModal.vue');
  assert.ok(virtualBrowserSrc.includes('modalRef.value?.focus'), 'VirtualBrowserModal must transfer focus on open');
  assert.ok(virtualBrowserSrc.includes('!previousFocusedEl.disabled'), 'VirtualBrowserModal must fall back when original trigger becomes disabled');

  const homeConnVue = readSrc('HomeConnection.vue');
  assert.ok(homeConnVue.includes('SettingsSwitch'), 'HomeConnection must use shared SettingsSwitch component');
  assert.ok(homeConnVue.includes('isDeviceReachable'), 'Device green indicator must reflect reachability, not only enabled toggle');

  const zh = JSON.parse(readSrc('locales/zh-CN.json'));
  const en = JSON.parse(readSrc('locales/en-US.json'));
  assert.deepEqual(Object.keys(zh).sort(), Object.keys(en).sort());

  for (const rel of ['components/SettingsSwitch.vue', 'views/SettingsView.vue', 'HomeConnection.vue', 'App.vue', 'components/QuickNoteOverlay.vue']) {
    const src = readSrc(rel);
    assert.equal(/#[0-9a-fA-F]{3,8}\b|rgba?\(/i.test(src), false, `${rel} must use CSS variables only`);
    const { descriptor, errors } = parse(src, { filename: rel });
    assert.deepEqual(errors, [], `SFC parse errors in ${rel}`);
    if (descriptor.script || descriptor.scriptSetup) {
      compileScript(descriptor, { id: rel });
    }
    if (descriptor.template) {
      const tpl = compileTemplate({ source: descriptor.template.content, filename: rel, id: rel });
      assert.deepEqual(tpl.errors, [], `Template compile errors in ${rel}`);
    }
  }
});
