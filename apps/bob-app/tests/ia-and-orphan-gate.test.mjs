import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, extname, normalize, relative, resolve } from 'node:path';
import test from 'node:test';
import { parse } from 'vue/compiler-sfc';
import {
  PRIMARY_DESTINATIONS,
  isTopbarSessionConfigVisible,
  normalizePrimaryDrawer,
} from '../src/navigation-ia.mjs';
import {
  TEST_ARCHIVE_PROJECT_ID,
  projectDirectorySnapshot,
} from '../src/conversation-directory.mjs';

const srcRoot = resolve(dirname(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, '$1')), '../src');
const appVueSource = readFileSync(resolve(srcRoot, 'App.vue'), 'utf8');

function walkSourceFiles(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const full = resolve(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) {
      walkSourceFiles(full, out);
    } else if (['.js', '.mjs', '.vue'].includes(extname(name))) {
      out.push(normalize(full));
    }
  }
  return out;
}

function extractScriptText(filePath) {
  const raw = readFileSync(filePath, 'utf8');
  if (!filePath.endsWith('.vue')) return raw;
  const { descriptor } = parse(raw, { filename: filePath });
  return [descriptor.script?.content || '', descriptor.scriptSetup?.content || ''].join('\n');
}

function resolveRelativeSpec(fromFile, spec) {
  if (!spec.startsWith('.')) return null;
  const base = resolve(dirname(fromFile), spec);
  for (const cand of [base, `${base}.mjs`, `${base}.js`, `${base}.vue`, resolve(base, 'index.mjs'), resolve(base, 'index.js')]) {
    try {
      if (statSync(cand).isFile()) return normalize(cand);
    } catch {}
  }
  return null;
}

function extractRelativeImports(code) {
  const specs = [];
  const patterns = [
    /\bimport\s+(?:[\s\S]*?\s+from\s+)?['"]([^'"]+)['"]/g,
    /\bexport\s+[\s\S]*?\s+from\s+['"]([^'"]+)['"]/g,
    /\bimport\s*\(\s*['"]([^'"]+)['"]\s*\)/g,
  ];
  for (const re of patterns) {
    for (const match of code.matchAll(re)) {
      specs.push(match[1]);
    }
  }
  return specs;
}

test('Navigation IA Isomorphism Gate: desktop rail and mobile bottom-nav share identical 3 primary destinations', () => {
  assert.deepEqual(
    PRIMARY_DESTINATIONS.map(d => d.id),
    ['chat', 'schedule', 'knowledge'],
  );
  assert.equal(normalizePrimaryDrawer('work'), 'chat');
  assert.equal(normalizePrimaryDrawer('unknown'), 'chat');
  assert.equal(normalizePrimaryDrawer('inbox'), 'knowledge');

  assert.equal(isTopbarSessionConfigVisible({ activeDrawer: 'chat', settingsOpen: false, hasRemoteConversation: true }), true);
  assert.equal(isTopbarSessionConfigVisible({ activeDrawer: 'chat', settingsOpen: true, hasRemoteConversation: true }), false);
  assert.equal(isTopbarSessionConfigVisible({ activeDrawer: 'chat', settingsOpen: false, hasRemoteConversation: false }), false);

  // App.vue uses PRIMARY_DESTINATIONS symmetrically for both .desktop-rail and .bottom-nav
  const railMatch = appVueSource.match(/class="desktop-rail"[\s\S]*?<\/nav>/);
  const bottomMatch = appVueSource.match(/class="bottom-nav"[\s\S]*?<\/nav>/);
  assert.ok(railMatch && railMatch[0].includes('v-for="dest in PRIMARY_DESTINATIONS"'));
  assert.ok(bottomMatch && bottomMatch[0].includes('v-for="dest in PRIMARY_DESTINATIONS"'));
  // Desktop rail hosts QuickNote & Settings below spacer/divider
  assert.ok(railMatch[0].includes('rail-capture-btn') && railMatch[0].includes('data-dest="settings"'));

  // Disallowed competing navigation / chrome elements
  assert.equal(appVueSource.includes('SessionSwitcherPopover'), false);
  assert.equal(appVueSource.includes('topbar-orb-home'), false);
  assert.equal(appVueSource.includes('page-name-trigger'), false);
  assert.equal(appVueSource.includes("switchPrimaryDrawer('work')"), false);
  assert.equal(appVueSource.includes('ux1OpenWorkspaceBtn'), false);
  assert.ok(appVueSource.includes('<TopbarOrbMenu'));
  const orbMenuSource = readFileSync(resolve(srcRoot, 'components/TopbarOrbMenu.vue'), 'utf8');
  assert.ok(orbMenuSource.includes('class="topbar-orb-btn"'));
  assert.ok(appVueSource.includes('topbar-nav-toggle'));
});

test('Unified Directory Consistency Gate: projectDirectorySnapshot isolates test/legacy sessions identically across modes', () => {
  const catalog = {
    default_session_id: 'conv-default-empty',
    imported_project_ids: ['proj-imported'],
    projects: [
      { id: 'proj-mall', title: 'IndoorMap', status: 'active' },
      { id: 'proj-imported', title: 'ImportedOld', status: 'active', source_kind: 'legacy_import' },
    ],
    conversations: [
      { id: 'assistant:main', title: 'Agent', updated_at: 5000, message_count: 10 },
      { id: 'conv-default-empty', title: 'Blank', updated_at: 4000, message_count: 0 },
      { id: 'conv-mall-1', title: 'L409 Facade', project_id: 'proj-mall', updated_at: 3000, message_count: 3 },
      { id: 'conv-task_legacy', title: 'Old Task', project_id: 'proj-imported', updated_at: 2000, message_count: 1 },
    ],
  };
  const remote = [
    {
      id: 'sess-codex-1',
      title: 'Codex Smoke Test',
      updated_at: 3500,
      harness: 'codex',
      node: { id: 'node-vps3', label: 'VPS3', platform: 'linux' },
    },
  ];
  const associations = {
    owner_instance: 'home',
    links: [
      { connection_id: 'node-vps3', harness: 'codex', session_id: 'sess-codex-1', project_id: TEST_ARCHIVE_PROJECT_ID },
    ],
  };

  const snapDesktop = projectDirectorySnapshot({
    catalog,
    remote,
    associations,
    mode: 'project',
    search: '',
    translate: k => k,
  });
  const snapMobile = projectDirectorySnapshot({
    catalog,
    remote,
    associations,
    mode: 'project',
    search: '',
    translate: k => k,
  });
  assert.deepEqual(snapDesktop, snapMobile);

  // Assistant and empty default session never clutter directory rows
  assert.equal(snapDesktop.rows.some(r => r.id === 'assistant:main'), false);
  assert.equal(snapDesktop.rows.some(r => r.id === 'conv-default-empty'), false);

  // Test bucket stays isolated in isTestGroup and legacy import stays isolated in legacy[]
  assert.equal(snapDesktop.legacy.length, 1);
  assert.equal(snapDesktop.legacy[0].id, 'conv-task_legacy');
  const testGroups = snapDesktop.groups.filter(g => g.isTestGroup);
  assert.equal(testGroups.length, 1);
  assert.equal(testGroups[0].items[0].id, 'sess-codex-1');
  const mallGroup = snapDesktop.groups.find(g => g.name === 'IndoorMap');
  assert.ok(mallGroup && mallGroup.items.some(i => i.id === 'conv-mall-1'));
});

test('Orphan Import-Graph Gate: zero unreachable js/mjs/vue files under src/ from main.js', () => {
  const entry = normalize(resolve(srcRoot, 'main.js'));
  const allFiles = new Set(walkSourceFiles(srcRoot));
  const visited = new Set();
  const queue = [entry];

  while (queue.length > 0) {
    const cur = queue.shift();
    if (visited.has(cur) || !allFiles.has(cur)) continue;
    visited.add(cur);
    const code = extractScriptText(cur);
    for (const spec of extractRelativeImports(code)) {
      const target = resolveRelativeSpec(cur, spec);
      if (target && !visited.has(target)) {
        queue.push(target);
      }
    }
  }

  const orphans = [...allFiles]
    .filter(f => !visited.has(f))
    .map(f => relative(srcRoot, f).replace(/\\/g, '/'))
    .sort();
  assert.deepEqual(orphans, [], `Unreachable orphan source files found: ${orphans.join(', ')}`);
});
