import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { parse, compileScript, compileTemplate } from 'vue/compiler-sfc';
import {
  POCKET_ORB_STORAGE_KEY,
  STARRED_MODELS_STORAGE_KEY,
  appendComparePrompt,
  clampPocketOrbPosition,
  computeQuickSchedulePatch,
  filterKnowledgeNotesByFacet,
  formatElapsedTimer,
  isImageMediaReference,
  loadPocketOrbPosition,
  loadStarredModels,
  resolveCalendarSwipeStep,
  resolvePocketOrbDock,
  sanitizeShareableMediaUrl,
  savePocketOrbPosition,
  saveStarredModels,
  shouldCollapseUserMessage,
  shouldUsePhotoStack,
  sortModelsWithStarred,
  starredModelKey,
  toggleStarredModel,
} from '../src/mobile-ux-helpers.mjs';
import { projectDirectorySnapshot } from '../src/conversation-directory.mjs';

function makeMemoryStorage() {
  const map = new Map();
  return {
    getItem: k => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => { map.set(k, String(v)); },
    removeItem: k => { map.delete(k); },
  };
}

test('shouldCollapseUserMessage collapses long or multi-line user bubbles cleanly', () => {
  assert.equal(shouldCollapseUserMessage(''), false);
  assert.equal(shouldCollapseUserMessage('短消息'), false);
  assert.equal(shouldCollapseUserMessage('1\n2\n3\n4'), false);
  assert.equal(shouldCollapseUserMessage('1\n2\n3\n4\n5'), true);
  assert.equal(shouldCollapseUserMessage('a'.repeat(261)), true);
});

test('formatElapsedTimer formats seconds as m:ss safely', () => {
  assert.equal(formatElapsedTimer(0), '0:00');
  assert.equal(formatElapsedTimer(-5), '0:00');
  assert.equal(formatElapsedTimer(9), '0:09');
  assert.equal(formatElapsedTimer(75), '1:15');
});

test('P0-01: sanitizeShareableMediaUrl blocks relay URLs and session tokens from clipboard copy', () => {
  assert.equal(
    sanitizeShareableMediaUrl('https://bob-online.example/api/gdrive/stream?id=abc&token=SECRET123'),
    '',
  );
  assert.equal(
    sanitizeShareableMediaUrl('https://bob-online.example/api/gdrive/stream?id=abc'),
    '',
  );
  assert.equal(
    sanitizeShareableMediaUrl('https://example.com/photo.png?token=xyz'),
    '',
  );
  assert.equal(sanitizeShareableMediaUrl('javascript:alert(1)'), '');
  assert.equal(
    sanitizeShareableMediaUrl('https://drive.google.com/file/d/1AbCdEf/view'),
    'https://drive.google.com/file/d/1AbCdEf/view',
  );

  const lightboxSrc = readFileSync(new URL('../src/components/MediaLightboxModal.vue', import.meta.url), 'utf8');
  assert.equal(lightboxSrc.includes('openUrl'), false, 'Lightbox must never bind authenticated relay openUrl to anchors or clipboard');
  assert.equal(lightboxSrc.includes('currentItem.src'), false, 'Lightbox must never bind raw token-bearing src directly to img');
  assert.equal(lightboxSrc.includes('item.thumb'), false, 'Lightbox must never bind raw token-bearing thumb directly to img');
  assert.ok(lightboxSrc.includes('Authorization: `Bearer ${token}`'), 'Lightbox fetches protected media with Bearer auth into revocable Blob URLs');
  assert.ok(lightboxSrc.includes('revokeObjectURL'), 'Lightbox must revoke Blob URLs on close/unmount');
  assert.ok(lightboxSrc.includes('loadActiveFullImage'), 'Lightbox must load full-resolution images on demand per active index');
  assert.ok(lightboxSrc.includes('fullErrorMap'), 'Lightbox must track fetch failures per occurrence key');
  assert.ok(lightboxSrc.includes('safeShareUrl.value'));

  const msgContentSrc = readFileSync(new URL('../src/components/MessageContent.vue', import.meta.url), 'utf8');
  const stackFn = msgContentSrc.slice(msgContentSrc.indexOf('function renderPhotoStackSummary'));
  assert.equal(stackFn.slice(0, 1200).includes('item.thumb'), false, 'Photo stack must never bind token-bearing item.thumb');
  const dshSrc = readFileSync(new URL('../src/components/DshSessions.vue', import.meta.url), 'utf8');
  assert.ok(dshSrc.includes(':live-streaming="Boolean(m.active)"'), 'Remote live messages must propagate liveStreaming');
});

test('P1-03 & P2-04: computeQuickSchedulePatch shifts event intervals cleanly and keeps "week" in current week', () => {
  const wed = new Date(2026, 11, 30, 10, 0, 0, 0); // Wed Dec 30, 2026
  const shifted = computeQuickSchedulePatch({
    kind: 'event',
    preset: 'tomorrow',
    dueDate: '2026-12-30T16:00',
    deadline: '2026-12-30T17:30',
    now: wed,
  });
  assert.equal(shifted.dueDate, '2026-12-31T16:00');
  assert.equal(shifted.deadline, '2026-12-31T17:30');
  assert.equal(shifted.startDateOnly, false);
  assert.equal(shifted.dueDateOnly, false);

  const freshEvent = computeQuickSchedulePatch({
    kind: 'event',
    preset: 'today',
    dueDate: '',
    deadline: '',
    now: wed,
  });
  assert.equal(freshEvent.dueDate, '2026-12-30T09:00');
  assert.equal(freshEvent.deadline, '');

  // Friday Dec 25, 2026 -> "this week" must land on Sunday Dec 27 (same week), NOT next Tuesday
  const fri = new Date(2026, 11, 25, 10, 0, 0, 0);
  const weekTodo = computeQuickSchedulePatch({ kind: 'todo', preset: 'week', now: fri });
  assert.equal(weekTodo.deadline, '2026-12-27');
  assert.equal(weekTodo.dueDateOnly, true);

  // Wednesday Dec 30 -> "this week" lands on Friday Jan 1, 2027 (same Mon..Sun week)
  const wedWeek = computeQuickSchedulePatch({ kind: 'todo', preset: 'week', now: wed });
  assert.equal(wedWeek.deadline, '2027-01-01');
});

test('P1-04: appendComparePrompt preserves existing unsent draft text', () => {
  assert.equal(appendComparePrompt('', '对比方案'), '对比方案');
  assert.equal(appendComparePrompt('已有草稿', '对比方案'), '已有草稿\n对比方案');
  assert.equal(appendComparePrompt('已有草稿\n', '对比方案'), '已有草稿\n对比方案');
});

test('starred models persist, toggle, and pin stably ahead of unstarred models', () => {
  const storage = makeMemoryStorage();
  assert.deepEqual(loadStarredModels(storage), []);

  let keys = toggleStarredModel([], 'google', 'gemini-4-neon');
  keys = toggleStarredModel(keys, 'openai', 'gpt-6.3-astra');
  saveStarredModels(keys, storage);
  assert.deepEqual(loadStarredModels(storage), [
    starredModelKey('google', 'gemini-4-neon'),
    starredModelKey('openai', 'gpt-6.3-astra'),
  ]);
  assert.ok(storage.getItem(STARRED_MODELS_STORAGE_KEY));

  const models = [
    { id: 'gemini-4-helium', name: 'Helium' },
    { id: 'gemini-4-carbon', name: 'Carbon' },
    { id: 'gemini-4-neon', name: 'Neon' },
  ];
  const sorted = sortModelsWithStarred(models, 'google', keys);
  assert.deepEqual(sorted.map(m => m.id), ['gemini-4-neon', 'gemini-4-helium', 'gemini-4-carbon']);

  const afterRemove = toggleStarredModel(keys, 'google', 'gemini-4-neon');
  assert.deepEqual(afterRemove, ['openai::gpt-6.3-astra']);
});

test('Photo Stack & WP-P1 knowledge facet helpers classify accurately and exclude non-image files', () => {
  assert.equal(isImageMediaReference('https://example.invalid/facade.webp'), true);
  assert.equal(isImageMediaReference('https://drive.google.com/file/d/123/view', 'facade.png'), true);
  assert.equal(isImageMediaReference('https://drive.google.com/file/d/123/view', 'quotation.pdf'), false);
  assert.equal(shouldUsePhotoStack([{ id: '1' }]), false);
  assert.equal(shouldUsePhotoStack([{ id: '1' }, { id: '2' }]), true);

  const notes = [
    { id: 'n1', title: '深色金属门头参考图', tags: ['设计'], body: '檐口暗藏灯槽' },
    { id: 'n2', title: '品牌 A 招商免租期 v3 报价', tags: ['招商'], body: '90天免租' },
    { id: 'n3', title: '日常会议纪要', tags: ['日常'], body: '行政安排' },
  ];
  assert.equal(filterKnowledgeNotesByFacet(notes, 'all').length, 3);
  assert.deepEqual(filterKnowledgeNotesByFacet(notes, 'visual').map(n => n.id), ['n1']);
  assert.deepEqual(filterKnowledgeNotesByFacet(notes, 'quote').map(n => n.id), ['n2']);
});

test('P2-06 & P2-07: recent mode forces descending recency even under saved sortBy prefs and translates heading', () => {
  const snap = projectDirectorySnapshot({
    catalog: {
      projects: [{ id: 'p1', title: 'Mall', status: 'active' }],
      conversations: [
        { id: 'c1', title: 'Alpha Earlier', project_id: 'p1', updated_at: 1000, message_count: 2 },
        { id: 'c2', title: 'Zeta Latest', project_id: 'p1', updated_at: 5000, message_count: 3 },
        { id: 'c3', title: 'smoke test probe', updated_at: 9000, message_count: 1 },
      ],
    },
    mode: 'recent',
    filters: { sortBy: 'title_asc' },
    translate: k => (k === 'modeRecentGroupTitle' ? 'Recent Translated' : k),
  });
  const recentGroup = snap.groups.find(g => g.isRecentGroup);
  const testGroup = snap.groups.find(g => g.isTestGroup);
  assert.ok(recentGroup);
  assert.equal(recentGroup.name, 'Recent Translated');
  assert.deepEqual(recentGroup.items.map(i => i.id), ['c2', 'c1']);
  assert.ok(testGroup);
  assert.deepEqual(testGroup.items.map(i => i.id), ['c3']);
});

test('resolveCalendarSwipeStep & 3-pane calendar carousel sync header, all-day row, and day grid 1:1', () => {
  assert.equal(resolveCalendarSwipeStep({ dx: -64, dy: 8, durationMs: 220 }), 1);
  assert.equal(resolveCalendarSwipeStep({ dx: 64, dy: -10, durationMs: 240 }), -1);
  assert.equal(resolveCalendarSwipeStep({ dx: -34, dy: 5, durationMs: 150 }), 1);
  assert.equal(resolveCalendarSwipeStep({ dx: 34, dy: 4, durationMs: 420 }), 0);
  assert.equal(resolveCalendarSwipeStep({ dx: -52, dy: 60, durationMs: 180 }), 0);
  assert.equal(resolveCalendarSwipeStep({ dx: 12, dy: 2, durationMs: 100 }), 0);
  // 1:1 viewport-aware distance (24% threshold) & flick velocity (> 0.32 px/ms)
  assert.equal(resolveCalendarSwipeStep({ dx: -80, dy: 6, durationMs: 500, viewportWidth: 320 }), 1);
  assert.equal(resolveCalendarSwipeStep({ dx: -56, dy: 6, durationMs: 500, viewportWidth: 320 }), 0);
  assert.equal(resolveCalendarSwipeStep({ dx: -40, dy: 4, durationMs: 100, viewportWidth: 320 }), 1);

  const schedSrc = readFileSync(new URL('../src/views/ScheduleView.vue', import.meta.url), 'utf8');
  assert.ok(schedSrc.includes('@touchstart.passive="onCalendarTouchStart"'), 'Calendar grid must support touch swipe');
  assert.ok(schedSrc.includes('Date.now() <= suppressClickUntil'), 'handleSlotClick must ignore tap immediately after swipe');
  assert.ok(schedSrc.includes('const calendarPanes = computed('), 'Calendar must pre-render prev/current/next panes for 1:1 sliding');
  assert.equal(
    (schedSrc.match(/class="calendar-pane-track"/g) || []).length,
    3,
    'Header, all-day row, and 24h grid must all share the 3-pane synchronized track',
  );
  assert.ok(
    schedSrc.includes('.days-columns-grid[data-pane="current"] .day-column'),
    'Event pointer drag must scope column hit-testing to the active center pane',
  );
  assert.ok(
    schedSrc.includes('translate3d(calc(-33.333333% + ${calendarSwipeDragPx.value}px), 0, 0)'),
    'Horizontal drag must track finger 1:1 without damped rubber-band drift',
  );
  assert.ok(
    schedSrc.includes('overflow-x:clip;overflow-y:visible;'),
    'Calendar viewport must clip horizontally only so all-day scroll and late-night events remain visible',
  );
  assert.ok(
    schedSrc.includes('is-idle-neighbor'),
    'Resting all-day row height must follow the current pane rather than tall neighboring panes',
  );
  assert.ok(
    schedSrc.includes('touchId: touch.identifier') && schedSrc.includes('changed.some(item => item.identifier === st.touchId)'),
    'Multi-touch must cancel or track initiating touch identifier instead of prematurely committing swipe',
  );
  assert.equal(
    schedSrc.includes('e.currentTarget.setPointerCapture(e.pointerId)'),
    false,
    'Calendar event pointerdown must not eagerly capture pointer (prevents Android WebView swallowing tap-to-edit)',
  );
  assert.ok(
    schedSrc.includes('@click.stop="pane.rel === 0 && eventClick(ev)"'),
    'Calendar resize handles must still open the event editor on tap instead of swallowing click',
  );
  assert.ok(
    schedSrc.includes("e.pointerType === 'touch'") && schedSrc.includes('touch-action: pan-y'),
    'Touch calendar events must gate drag behind long-press and allow vertical scroll & instant tap-to-edit',
  );

  const chatSrc = readFileSync(new URL('../src/components/PrimaryChatPane.vue', import.meta.url), 'utf8');
  const chatTemplate = chatSrc.slice(chatSrc.indexOf('<template>'), chatSrc.lastIndexOf('</template>'));
  assert.equal(chatTemplate.includes('empty-exec-capsule'), false, 'Empty chat must not show misleading Switch/Create capsule');
  assert.equal(chatTemplate.includes('ux1-starter-chips'), false, 'Empty chat must stay calm without starter chip clutter');
});

test('Bob Pocket Orb uses real JarvisOrb, 16px safe margin, native click tap, long-press voice, and direct 4-action sheet', async () => {
  const storage = makeMemoryStorage();
  const initial = loadPocketOrbPosition({ storage, viewportHeight: 844 });
  assert.equal(initial.isRight, true);
  assert.ok(initial.y >= 120 && initial.y <= 844 - 128);

  const clamped = clampPocketOrbPosition({ x: -20, y: 999, viewportWidth: 390, viewportHeight: 844 });
  assert.equal(clamped.x, 16);
  assert.equal(clamped.y, 844 - 46 - 128);

  const dockLeft = resolvePocketOrbDock({ x: 60, y: 300, viewportWidth: 390, viewportHeight: 844 });
  assert.deepEqual(dockLeft, { isRight: false, y: 300 });
  const dockRight = resolvePocketOrbDock({ x: 260, y: 310, viewportWidth: 390, viewportHeight: 844 });
  assert.deepEqual(dockRight, { isRight: true, y: 310 });

  savePocketOrbPosition(dockLeft, storage);
  assert.ok(storage.getItem(POCKET_ORB_STORAGE_KEY));
  assert.deepEqual(loadPocketOrbPosition({ storage, viewportHeight: 844 }), { isRight: false, y: 300 });

  // Verify live composable: interrupted drag recovery, keyboard resize 844 -> 440 -> 844, native click open, drag suppresses click
  const { useQuickNote } = await import('../src/composables/useQuickNote.mjs');
  const prevWin = globalThis.window;
  const mockWin = {
    innerWidth: 390,
    innerHeight: 844,
    addEventListener() {},
    removeEventListener() {},
  };
  globalThis.window = mockWin;
  try {
    const qn = useQuickNote({
      t: k => k,
      available: false,
      kernelBridge: {},
      clientState: {},
      saveClientState() {},
      loadPersonalOps: async () => {},
      reload: async () => {},
    });
    const fakeBtn = {
      getBoundingClientRect: () => ({ left: 328, top: qn.fabPos.y, width: 46, height: 46 }),
    };
    const origY = qn.fabPos.y;
    // Start drag, then interrupt via resetFabDragState -> must recover cleanly
    qn.onFabPointerDown({ pointerId: 1, pointerType: 'touch', button: 0, clientX: 340, clientY: origY, currentTarget: fakeBtn });
    qn.onFabPointerMove({ pointerId: 1, clientX: 300, clientY: origY - 30 });
    assert.equal(qn.isDraggingFab.value, true);
    qn.resetFabDragState();
    assert.equal(qn.isDraggingFab.value, false);
    assert.equal(qn.fabPos.x, -1);

    // Simulate soft keyboard shrinking viewport 844 -> 440 -> 844: preferred Y must restore
    mockWin.innerHeight = 440;
    qn.resetFabDragState();
    assert.ok(qn.fabPos.y <= 440 - 46 - 128);
    mockWin.innerHeight = 844;
    qn.resetFabDragState();
    assert.equal(qn.fabPos.y, origY);

    // Clean short tap: pointerdown -> pointerup (<12px) -> native click opens immediately
    qn.onFabPointerDown({ pointerId: 2, pointerType: 'touch', button: 0, clientX: 340, clientY: origY, currentTarget: fakeBtn });
    qn.onFabPointerUp({ pointerId: 2, clientX: 342, clientY: origY + 2 });
    qn.onFabClick();
    assert.equal(qn.quickNoteOpen.value, true);

    // Dragging >=12px snaps and suppresses trailing click
    qn.quickNoteOpen.value = false;
    qn.onFabPointerDown({ pointerId: 3, pointerType: 'touch', button: 0, clientX: 340, clientY: origY, currentTarget: fakeBtn });
    qn.onFabPointerMove({ pointerId: 3, clientX: 40, clientY: origY + 20 });
    qn.onFabPointerUp({ pointerId: 3, clientX: 40, clientY: origY + 20 });
    qn.onFabClick();
    assert.equal(qn.quickNoteOpen.value, false);
    assert.equal(qn.fabPos.isRight, false);
  } finally {
    globalThis.window = prevWin;
  }

  const qnOverlay = readFileSync(new URL('../src/components/QuickNoteOverlay.vue', import.meta.url), 'utf8');
  assert.ok(qnOverlay.includes('<JarvisOrb'), 'Floating button must use real Bob JarvisOrb identity');
  assert.equal(qnOverlay.includes('@lostpointercapture'), false, 'Must never cancel taps via lostpointercapture');
  assert.equal(qnOverlay.includes('pocketPilotTitle'), false, 'Quick sheet must stay direct with zero roadmap clutter');
  assert.equal(qnOverlay.includes('organizeCurrentInfoBtn'), false, 'Quick sheet must not contain cryptic organize copy');
  assert.ok(qnOverlay.includes('@click="onFabClick"'), 'Floating orb must rely on reliable native click for tap');
  assert.ok(qnOverlay.includes('is-compact-sheet'), 'Compact portrait tablets must use the bottom sheet style');
  assert.ok(qnOverlay.includes('trapQuickNoteFocus'), 'QuickNote dialog must trap keyboard focus');
  assert.ok(qnOverlay.includes('quickActionVoice'), 'Quick sheet must offer direct Voice action');
  assert.equal(/#[0-9a-fA-F]{3,8}\b|rgba?\(/i.test(qnOverlay), false, 'QuickNoteOverlay must use CSS variables only');

  const qnComposable = readFileSync(new URL('../src/composables/useQuickNote.mjs', import.meta.url), 'utf8');
  assert.equal(qnComposable.includes('setPointerCapture'), false, 'Must not hijack pointer capture on pointerdown before drag');

  const cssSrc = readFileSync(new URL('../src/style.css', import.meta.url), 'utf8');
  const fabBlock = cssSrc.slice(cssSrc.indexOf('.mobile-fab {'), cssSrc.indexOf('/* Unified Quick Action Overlay'));
  assert.ok(fabBlock.includes('right: 16px;'), 'Floating orb right dock must clear Android edge-back dead zone');
  assert.ok(fabBlock.includes('left: 16px;'), 'Floating orb left dock must clear Android edge-back dead zone');
  assert.ok(fabBlock.includes('background: transparent;'), 'Floating orb must stay frameless without circular disc background');
  assert.ok(fabBlock.includes('border: none;'), 'Floating orb must have no circular border');
  assert.ok(fabBlock.includes('box-shadow: none;'), 'Floating orb must have no outer box shadow');
  assert.ok(fabBlock.includes('--orb-dot-color: var(--orb-dot-floating);'), 'Floating orb must use theme-adaptive particle token');
  assert.equal(fabBlock.includes('.mobile-fab.snap-right:hover'), false, 'Touch hover must never shift orb away from finger');
  assert.equal(fabBlock.includes('.mobile-fab.snap-left:hover'), false, 'Touch hover must never shift orb away from finger');
  assert.equal(/#[0-9a-fA-F]{3,8}\b|rgba?\(/i.test(fabBlock), false, 'Floating orb CSS must use CSS variables only');
});

test('Touched Vue SFCs compile cleanly, resolve every literal t() key in ZH/EN, and enforce zero hardcoded colors', () => {
  const files = [
    '../src/components/MediaLightboxModal.vue',
    '../src/components/MessageContent.vue',
    '../src/components/PrimaryChatPane.vue',
    '../src/components/NavigationDrawer.vue',
    '../src/components/ConversationDirectory.vue',
    '../src/components/SidebarCreateForm.vue',
    '../src/views/SettingsView.vue',
    '../src/views/ScheduleView.vue',
    '../src/views/KnowledgeView.vue',
    '../src/components/QuickNoteOverlay.vue',
    '../src/components/TicketWalletPanel.vue',
  ];

  const zh = JSON.parse(readFileSync(new URL('../src/locales/zh-CN.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../src/locales/en-US.json', import.meta.url), 'utf8'));
  assert.deepEqual(Object.keys(zh).sort(), Object.keys(en).sort(), 'zh-CN.json and en-US.json must have identical keys');

  for (const rel of files) {
    const src = readFileSync(new URL(rel, import.meta.url), 'utf8');
    const { descriptor, errors } = parse(src, { filename: rel });
    assert.deepEqual(errors, [], `SFC parse errors in ${rel}`);
    if (descriptor.script || descriptor.scriptSetup) {
      compileScript(descriptor, { id: rel });
    }
    if (descriptor.template) {
      const tpl = compileTemplate({ source: descriptor.template.content, filename: rel, id: rel });
      assert.deepEqual(tpl.errors, [], `Template compile errors in ${rel}`);
    }
    for (const m of src.matchAll(/\bt\(\s*'([A-Za-z0-9_]+)'\s*[,)]/g)) {
      const key = m[1];
      assert.ok(Object.hasOwn(zh, key), `Missing zh-CN translation key "${key}" referenced in ${rel}`);
      assert.ok(Object.hasOwn(en, key), `Missing en-US translation key "${key}" referenced in ${rel}`);
    }
  }

  const lightboxSrc = readFileSync(new URL('../src/components/MediaLightboxModal.vue', import.meta.url), 'utf8');
  assert.equal(/#[0-9a-fA-F]{3,8}\b|rgba?\(/i.test(lightboxSrc), false, 'MediaLightboxModal must use CSS variables only');

  const ticketSrc = readFileSync(new URL('../src/components/TicketWalletPanel.vue', import.meta.url), 'utf8');
  assert.equal(/#[0-9a-fA-F]{3,8}\b|rgba?\(/i.test(ticketSrc), false, 'TicketWalletPanel must use CSS variables only');
  assert.ok(ticketSrc.includes('archiveExpanded'), 'TicketWalletPanel must collapse expired archive tickets cleanly');
  assert.ok(ticketSrc.includes('fabSheetOpen'), 'TicketWalletPanel must provide mobile thumb-zone FAB bottom sheet');
  assert.ok(
    ticketSrc.indexOf('ref="fileInputRef"') < ticketSrc.indexOf('class="ticket-wallet-toolbar'),
    'TicketWalletPanel must mount fileInputRef outside hidden mobile toolbar',
  );

  const knowledgeSrc = readFileSync(new URL('../src/views/KnowledgeView.vue', import.meta.url), 'utf8');
  assert.ok(
    knowledgeSrc.includes("activeSubtab === 'notes' && (inboxUnsortedCount > 0 || triageBannerOpen)"),
    'KnowledgeView must scope triage banner to notes subtab only',
  );

  const cssSrc = readFileSync(new URL('../src/style.css', import.meta.url), 'utf8');
  for (const token of ['--bg-root', '--bg-primary', '--bg-secondary', '--bg-tertiary']) {
    assert.match(cssSrc, new RegExp(`${token}:\\s*light-dark\\(`), `${token} must use light-dark() for 3-tier dark elevation`);
  }
  assert.ok(cssSrc.includes('grid-template-columns: minmax(0, 1fr);'), 'view-content-body must prevent horizontal grid blowout');
  const addedCss = cssSrc.slice(cssSrc.indexOf('Mobile & Cross-Platform UX Polish'));
  assert.ok(addedCss.length > 100);
  assert.equal(/#[0-9a-fA-F]{3,8}\b|rgba?\(/i.test(addedCss), false, 'Added CSS must use CSS variables only');
  assert.ok(addedCss.includes('.schedule-view .schedule-editor[open]'), 'Bottom sheet CSS must be scoped to .schedule-view');
  const mobileDrawerBlock = addedCss.slice(
    addedCss.indexOf('.navigation-drawer.mobile-card-drawer {'),
    addedCss.indexOf('.mobile-drawer-topbar {'),
  );
  assert.equal(mobileDrawerBlock.includes('position: relative'), false, 'Mobile drawer must not override position:absolute and break vertical scrolling');
  assert.ok(mobileDrawerBlock.includes('position: absolute;'), 'Mobile drawer must stay bounded to overlay viewport height');
  assert.ok(mobileDrawerBlock.includes('overflow-y: auto;'), 'Mobile drawer must remain vertically scrollable on touch screens');
});
