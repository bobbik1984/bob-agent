import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  getSparkTitle,
  getSparkBody,
  extractInboxProjectFilters,
  buildInboxSections,
} from '../src/inbox-view-model.mjs';

test('getSparkTitle and getSparkBody split multiline captures cleanly', () => {
  const item = {
    content: '  First headline line  \n\nSecond detail line\nThird detail line',
  };
  assert.equal(getSparkTitle(item), 'First headline line');
  assert.equal(getSparkBody(item), 'Second detail line Third detail line');
});

test('extractInboxProjectFilters groups project buckets and counts unassigned items', () => {
  const items = [
    { id: '1', triage_status: 'unsorted', content: 'Unsorted spark' },
    { id: '2', triage_status: 'sorted', destination_kind: 'project_todo', destination_ref_id: 'bob-agent', destination_label: 'bob-agent', content: 'A' },
    { id: '3', triage_status: 'sorted', destination_kind: 'project_todo', destination_ref_id: 'bob-agent', destination_label: 'bob-agent', content: 'B' },
    { id: '4', triage_status: 'sorted', destination_kind: 'project_todo', destination_ref_id: 'shelter', destination_label: 'Winter Shelter', content: 'C' },
    { id: '5', triage_status: 'sorted', destination_kind: 'calendar', destination_ref_id: 'inbox-todo-5', destination_label: 'bob-agent', content: 'D' },
  ];
  const activeProjects = [
    { id: 'bob-agent', title: 'bob-agent' },
    { id: 'shelter', title: 'Winter Shelter' },
  ];

  const summary = extractInboxProjectFilters(items, activeProjects);
  assert.equal(summary.total, 5);
  assert.equal(summary.unassignedCount, 1);
  assert.deepEqual(
    summary.projects.map(p => [p.key, p.count]),
    [
      ['bob-agent', 3],
      ['shelter', 1],
    ],
  );
});

test('buildInboxSections pins unsorted on top, groups active projects, and collapses converted/implemented archives', () => {
  const items = [
    { id: 'u1', triage_status: 'unsorted', created_at: 100, content: 'Raw note' },
    { id: 'p1', triage_status: 'sorted', destination_kind: 'project_todo', destination_ref_id: 'bob-agent', destination_label: 'bob-agent', resolution_status: 'pending', created_at: 200, content: 'Pending idea' },
    { id: 'c1', triage_status: 'sorted', destination_kind: 'calendar', destination_ref_id: 'inbox-todo-c1', destination_label: 'bob-agent', resolution_status: 'pending', created_at: 300, content: 'Moved todo' },
    { id: 'd1', triage_status: 'sorted', destination_kind: 'project_todo', destination_ref_id: 'bob-agent', destination_label: 'bob-agent', resolution_status: 'implemented', created_at: 400, content: 'Done idea' },
    { id: 'n1', triage_status: 'sorted', destination_kind: 'note', created_at: 250, content: 'General note' },
  ];

  const allSections = buildInboxSections(items, { filter: 'all', projectKey: '__all__' });
  assert.deepEqual(
    allSections.map(s => [s.key, s.collapsed, s.archived, s.items.map(i => i.id)]),
    [
      ['unsorted', false, false, ['u1']],
      ['project:bob-agent', false, false, ['p1']],
      ['project:__unassigned__', false, false, ['n1']],
      ['converted', true, true, ['c1']],
      ['implemented', true, true, ['d1']],
    ],
  );

  // Filter by specific project hides headers on project bucket and keeps matching archives
  const bobSections = buildInboxSections(items, { filter: 'all', projectKey: 'bob-agent' });
  assert.deepEqual(
    bobSections.map(s => [s.key, s.showHeader, s.items.map(i => i.id)]),
    [
      ['project:bob-agent', false, ['p1']],
      ['converted', true, ['c1']],
      ['implemented', true, ['d1']],
    ],
  );
});
