import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  isRyWorkSession,
  countRyWorkSessions,
  extractFilterOptions,
  filterAndSortRows,
  resolveCanonicalProject,
  inferSmartTopic,
  directoryGroups,
} from '../src/conversation-directory.mjs';
import { shouldRouteCommandToRemoteHome } from '../src/home-mode.mjs';

test('isRyWorkSession identifies ry.bobbik.org /bob-bot/data/workspace remote sessions only', () => {
  assert.equal(
    isRyWorkSession({
      remote: true,
      id: 'codex:1',
      workspace: '/home/ubuntu/bob-bot/data/workspace',
      title: '帮我查个天气',
    }),
    true
  );
  assert.equal(
    isRyWorkSession({
      remote: true,
      id: 'codex:2',
      workspace: '/home/ubuntu/projects/bob-agent',
      title: 'Normal coding',
    }),
    false
  );
  assert.equal(
    isRyWorkSession({
      remote: false,
      id: 'conv-1',
      workspace: '/home/ubuntu/bob-bot/data/workspace',
    }),
    false
  );
  assert.equal(
    isRyWorkSession({
      remote: true,
      pinned: true,
      workspace: '/home/ubuntu/bob-bot/data/workspace',
    }),
    false
  );
});

test('filterAndSortRows and extractFilterOptions hide ry work sessions by default and allow opt-in', () => {
  const rows = [
    {
      uid: 'node-vps3:ry-1',
      id: 'ry-1',
      remote: true,
      node: { id: 'node-vps3', label: 'VPS3' },
      harness: 'codex',
      workspace: '/home/ubuntu/bob-bot/data/workspace',
      title: 'ry daily doc task',
      updated_at: 2000,
    },
    {
      uid: 'node-vps3:proj-1',
      id: 'proj-1',
      remote: true,
      node: { id: 'node-vps3', label: 'VPS3' },
      harness: 'codex',
      workspace: '/home/ubuntu/projects/sea2',
      title: 'Sea2 Earth Shader',
      updated_at: 1000,
    },
  ];

  assert.equal(countRyWorkSessions(rows), 1);

  const defaultFiltered = filterAndSortRows(rows);
  assert.deepEqual(defaultFiltered.map(r => r.id), ['proj-1']);

  const defaultOptions = extractFilterOptions(rows);
  assert.equal(defaultOptions.nodes[0].count, 1);

  const optInFiltered = filterAndSortRows(rows, null, { showRyWorkSessions: true });
  assert.deepEqual(optInFiltered.map(r => r.id), ['ry-1', 'proj-1']);

  const pinnedFiltered = filterAndSortRows(rows, ['node-vps3:ry-1']);
  assert.deepEqual(pinnedFiltered.map(r => r.id), ['ry-1', 'proj-1']);

  const optInOptions = extractFilterOptions(rows, { showRyWorkSessions: true });
  assert.equal(optInOptions.nodes[0].count, 2);
});

test('renaming a session with rawTitle preserved does not break canonical project or smart topic routing', () => {
  const renamedRow = {
    uid: 'node-x1t:codex-9',
    id: 'codex-9',
    remote: true,
    node: { id: 'node-x1t', label: 'X1T' },
    harness: 'codex',
    title: '周五前要交付的版本',
    rawTitle: 'Sea2 地球渲染性能优化',
    workspace: '/home/bobbik/work/misc',
    updated_at: 3000,
  };

  assert.equal(resolveCanonicalProject(renamedRow)?.id, 'sea2');
  assert.equal(inferSmartTopic(renamedRow)?.key, 'smart:topic:sea2-hailu');

  const groups = directoryGroups([renamedRow], 'project');
  assert.equal(groups.length, 1);
  assert.equal(groups[0].items[0].title, '周五前要交付的版本');
});

test('remote rename RPCs stay enabled in Remote Home routing and locales stay symmetric', () => {
  assert.equal(shouldRouteCommandToRemoteHome('app_conversation_rename'), true);
  assert.equal(shouldRouteCommandToRemoteHome('app_conversation_remote_titles'), true);
  assert.equal(shouldRouteCommandToRemoteHome('app_conversation_remote_title_set'), true);

  const zh = JSON.parse(
    readFileSync(new URL('../src/locales/zh-CN.json', import.meta.url), 'utf8')
  );
  const en = JSON.parse(
    readFileSync(new URL('../src/locales/en-US.json', import.meta.url), 'utf8')
  );
  assert.deepEqual(Object.keys(zh).sort(), Object.keys(en).sort());
  for (const key of [
    'renameSessionAction',
    'renameSessionTitle',
    'renameSessionHint',
    'renameSessionSave',
    'renameSessionFailed',
    'renameSessionResetHint',
    'filterShowRyWorkSessions',
  ]) {
    assert.ok(zh[key], `Missing zh-CN key: ${key}`);
    assert.ok(en[key], `Missing en-US key: ${key}`);
  }
});
