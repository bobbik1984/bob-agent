import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  formatRelativeTodoDate,
  todoPrioritySections,
  todoSections,
} from '../src/todo-archive.mjs';

const ROOT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const time = year => new Date(year, 5, 1).getTime();

test('completed records move to descending year groups without modifying records', () => {
  const items = [
    { id: 'a', status: 'scheduled' },
    { id: 'b', status: 'completed', updated_at: time(2025) },
    { id: 'c', status: 'completed', updated_at: time(2026) },
    { id: 'd', status: 'cancelled' },
  ];
  const before = JSON.stringify(items);
  const [active, archive] = todoSections(items);
  assert.deepEqual(
    active.groups[0].items.map(x => x.id),
    ['a', 'd'],
  );
  assert.deepEqual(
    archive.groups.map(x => x.key),
    ['2026', '2025'],
  );
  assert.equal(JSON.stringify(items), before);
  items[2].status = 'scheduled';
  assert.equal(todoSections(items)[0].count, 3);
  assert.equal(todoSections(items)[1].count, 1);
});

test('empty input and missing or invalid dates do not invent years', () => {
  assert.equal(todoSections([])[1].count, 0);
  assert.deepEqual(
    todoSections([{ status: 'completed' }, { status: 'completed', updated_at: 'bad' }])[1].groups.map(
      x => [x.key, x.items.length],
    ),
    [['unknown', 2]],
  );
});

test('explicit completion timestamp takes precedence over last edit', () => {
  assert.equal(
    todoSections([{ status: 'completed', completed_at: time(2024), updated_at: time(2026) }])[1]
      .groups[0].key,
    '2024',
  );
});

test('formatRelativeTodoDate classifies overdue, today, tomorrow, upcoming, and invalid dates cleanly', () => {
  const now = new Date(2026, 11, 6, 14, 0, 0).getTime();
  const rOver = formatRelativeTodoDate({ timing: { due_date: '2026-12-03' } }, now);
  assert.equal(rOver.bucket, 'overdue');
  assert.equal(rOver.daysDiff, -3);

  const rToday = formatRelativeTodoDate(
    { end_at: new Date(2026, 11, 6, 18, 30, 0).getTime() },
    now,
  );
  assert.equal(rToday.bucket, 'today');
  assert.equal(rToday.daysDiff, 0);
  assert.equal(rToday.timeText, '18:30');

  const rTomorrow = formatRelativeTodoDate({ timing: { due_date: '2026-12-07' } }, now);
  assert.equal(rTomorrow.bucket, 'tomorrow');
  assert.equal(rTomorrow.daysDiff, 1);

  const rUpcoming = formatRelativeTodoDate({ timing: { start_date: '2026-12-12' } }, now);
  assert.equal(rUpcoming.bucket, 'upcoming');
  assert.equal(rUpcoming.shortDate, '12/12');

  const rNone = formatRelativeTodoDate({ timing: { due_date: '2026-02-31' } }, now);
  assert.equal(rNone.bucket, null);
  assert.equal(formatRelativeTodoDate(null, now).bucket, null);
});

test('todoPrioritySections buckets overdue/today/upcoming/focus/backlog/archived and isolates cancelled', () => {
  const now = new Date(2026, 11, 6, 14, 0, 0).getTime();
  const dayMs = 24 * 60 * 60 * 1000;
  const items = [
    { id: 'over', status: 'scheduled', timing: { due_date: '2026-12-04' } },
    { id: 'tod', status: 'scheduled', timing: { due_date: '2026-12-06' } },
    { id: 'up2', status: 'scheduled', timing: { due_date: '2026-12-10' } },
    { id: 'up1', status: 'scheduled', timing: { due_date: '2026-12-07' } },
    { id: 'p1old', status: 'scheduled', priority: 'P1', updated_at: now - 45 * dayMs },
    { id: 'recent', status: 'scheduled', updated_at: now - 3 * dayMs },
    { id: 'stale', status: 'scheduled', priority: 'P2', updated_at: now - 40 * dayMs },
    { id: 'done25', status: 'completed', completed_at: time(2025) },
    { id: 'canc1', status: 'cancelled', updated_at: now - 2 * dayMs },
  ];
  const before = JSON.stringify(items);
  const sections = Object.fromEntries(todoPrioritySections(items, now).map(s => [s.key, s]));
  assert.equal(JSON.stringify(items), before);

  assert.deepEqual(
    sections.overdue.groups[0].items.map(x => x.id),
    ['over'],
  );
  assert.deepEqual(
    sections.today.groups[0].items.map(x => x.id),
    ['tod'],
  );
  assert.deepEqual(
    sections.upcoming.groups[0].items.map(x => x.id),
    ['up1', 'up2'],
  );
  assert.deepEqual(
    sections.focus.groups[0].items.map(x => x.id),
    ['p1old', 'recent'],
  );
  assert.equal(sections.backlog.collapsed, true);
  assert.deepEqual(
    sections.backlog.groups[0].items.map(x => x.id),
    ['stale'],
  );
  assert.equal(sections.archived.archived, true);
  assert.equal(sections.archived.count, 2);
  assert.deepEqual(
    sections.archived.groups.map(g => g.key),
    ['2025', 'cancelled'],
  );
});

test('ScheduleView.vue and todo locale keys preserve CSS variables, zero emoji, compact rows, and i18n parity', () => {
  const view = fs.readFileSync(path.join(ROOT_DIR, 'src', 'views', 'ScheduleView.vue'), 'utf8');
  const archiveJs = fs.readFileSync(path.join(ROOT_DIR, 'src', 'todo-archive.mjs'), 'utf8');
  const zh = JSON.parse(
    fs.readFileSync(path.join(ROOT_DIR, 'src', 'locales', 'zh-CN.json'), 'utf8'),
  );
  const en = JSON.parse(
    fs.readFileSync(path.join(ROOT_DIR, 'src', 'locales', 'en-US.json'), 'utf8'),
  );

  const styleBlock = view.split('<style')[1] || '';
  assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(styleBlock), false, 'ScheduleView style must not hardcode hex colors');
  assert.equal(/rgba?\(/.test(styleBlock), false, 'ScheduleView style must not hardcode rgb/rgba colors');

  const emojiRe = /[\u{1F300}-\u{1FAFF}]/u;
  assert.equal(emojiRe.test(view), false);
  assert.equal(emojiRe.test(archiveJs), false);

  const todoSubtabSection = view.split('<!-- SUBTAB 2:')[1]?.split('<!-- SUBTAB 3:')[0] || '';
  assert.equal(todoSubtabSection.includes('todo-compact-row'), true);
  assert.equal(todoSubtabSection.includes('todoStartOptional'), false);
  assert.equal(todoSubtabSection.includes('todoDueOptional'), false);

  const zhTodoKeys = Object.keys(zh).filter(k => k.startsWith('todo')).sort();
  const enTodoKeys = Object.keys(en).filter(k => k.startsWith('todo')).sort();
  assert.deepEqual(zhTodoKeys, enTodoKeys);
  for (const k of zhTodoKeys) {
    assert.ok(zh[k] && en[k], `locale key ${k} must be non-empty in both zh and en`);
    assert.equal(emojiRe.test(zh[k]), false);
    assert.equal(emojiRe.test(en[k]), false);
  }
});
