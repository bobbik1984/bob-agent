import { test } from 'node:test';
import assert from 'node:assert/strict';
import { useInbox } from '../src/composables/useInbox.mjs';

test('useInbox computes counts and filters sparks correctly', async () => {
  const calls = [];
  const fakeBridge = {
    inboxList: async () => [
      { id: '1', content: 'Spark 1', created_at: 100, triage_status: 'unsorted' },
      { id: '2', content: 'Spark 2', created_at: 200, triage_status: 'sorted', destination_kind: 'project_todo' },
      { id: '3', content: 'Spark 3', created_at: 300, triage_status: 'sorted', destination_kind: 'keep' },
      { id: '4', content: 'Spark 4', created_at: 400, triage_status: 'unsorted' },
    ],
  };

  const inbox = useInbox({
    available: true,
    kernelBridge: fakeBridge,
    t: k => k,
  });

  await inbox.loadInbox();

  assert.equal(inbox.inboxItems.value.length, 4);
  assert.equal(inbox.unsortedCount.value, 2);
  assert.equal(inbox.sortedCount.value, 1);
  assert.equal(inbox.laterCount.value, 1);

  // default filter 'all': newest first
  assert.deepEqual(
    inbox.filteredItems.value.map(x => x.id),
    ['4', '3', '2', '1'],
  );

  // filter 'unsorted'
  inbox.inboxFilter.value = 'unsorted';
  assert.deepEqual(
    inbox.filteredItems.value.map(x => x.id),
    ['4', '1'],
  );

  // filter 'later'
  inbox.inboxFilter.value = 'later';
  assert.deepEqual(
    inbox.filteredItems.value.map(x => x.id),
    ['3'],
  );

  // filter 'sorted'
  inbox.inboxFilter.value = 'sorted';
  assert.deepEqual(
    inbox.filteredItems.value.map(x => x.id),
    ['2'],
  );
});

test('useInbox zero-decision capture calls inboxCapture and reloads', async () => {
  const calls = [];
  const fakeBridge = {
    inboxCapture: async args => {
      calls.push({ cmd: 'capture', args });
      return { id: args.id };
    },
    inboxList: async () => {
      calls.push({ cmd: 'list' });
      return [{ id: 'new-1', content: 'Captured text', triage_status: 'unsorted' }];
    },
  };

  const inbox = useInbox({
    available: true,
    kernelBridge: fakeBridge,
    t: k => k,
  });

  inbox.captureInput.value = 'Captured text';
  await inbox.submitZeroDecisionCapture();

  assert.equal(inbox.captureInput.value, '');
  assert.equal(calls.length, 2);
  assert.equal(calls[0].cmd, 'capture');
  assert.equal(calls[0].args.content, 'Captured text');
  assert.equal(calls[1].cmd, 'list');
  assert.equal(inbox.unsortedCount.value, 1);
});

test('useInbox triage draft lifecycle: draft, apply suggestion, apply all', async () => {
  const calls = [];
  const fakeBridge = {
    inboxTriageDraft: async ({ regenerate }) => ({
      id: 'batch-42',
      status: 'draft',
      batch: {
        suggestions: [
          {
            spark_ids: ['spark-a'],
            destination: 'calendar',
            title: 'Meeting tomorrow',
            start_time: '15:00',
          },
          {
            spark_ids: ['spark-b'],
            destination: 'project_todo',
            project_id: 'proj-bob',
            project_title: 'bob-agent',
          },
        ],
      },
    }),
    inboxTriageSet: async args => {
      calls.push({ cmd: 'triage_set', args });
      return { ok: true };
    },
    inboxTriageClose: async args => {
      calls.push({ cmd: 'triage_close', args });
      return { ok: true };
    },
    inboxList: async () => [
      { id: 'spark-a', triage_status: 'unsorted', triage_version: 0 },
      { id: 'spark-b', triage_status: 'unsorted', triage_version: 0 },
    ],
  };

  const inbox = useInbox({
    available: true,
    kernelBridge: fakeBridge,
    t: k => k,
  });

  await inbox.loadInbox();
  await inbox.loadTriageDraft(true);

  assert.ok(inbox.triageDraft.value);
  assert.equal(inbox.triageDraft.value.batch.suggestions.length, 2);

  // Apply single suggestion
  await inbox.applyTriageSuggestion(0);
  assert.equal(inbox.triageDraft.value.batch.suggestions[0]._applied, true);
  assert.equal(calls[0].cmd, 'triage_set');
  assert.equal(calls[0].args.captureId, 'spark-a');

  // Apply second suggestion finishes the batch
  await inbox.applyTriageSuggestion(1);
  assert.equal(inbox.triageDraft.value, null); // closed when all done
  assert.equal(calls[calls.length - 1].cmd, 'triage_close');
  assert.equal(calls[calls.length - 1].args.status, 'applied');
});

test('useInbox createAndAssignProject creates new project, updates catalog, and assigns spark', async () => {
  const calls = [];
  const catalogRef = {
    value: {
      projects: [{ id: 'bob_agent', title: 'bob-agent', status: 'active' }],
      imported_project_ids: [],
    },
  };
  const fakeBridge = {
    createProject: async (projectId, title) => {
      calls.push({ cmd: 'createProject', projectId, title });
      return {
        projects: [
          ...catalogRef.value.projects,
          { id: projectId, title, status: 'active' },
        ],
        imported_project_ids: [],
      };
    },
    inboxTriageSet: async args => {
      calls.push({ cmd: 'inboxTriageSet', args });
      return { ok: true };
    },
    inboxList: async () => [
      { id: 'spark-custom', content: 'Custom idea', triage_status: 'sorted', destination_kind: 'project_todo' },
    ],
  };

  const inbox = useInbox({
    available: true,
    kernelBridge: fakeBridge,
    catalog: catalogRef,
    t: k => k,
  });

  const created = await inbox.createAndAssignProject('spark-custom', '  New Manual Project  ');
  assert.equal(created.title, 'New Manual Project');
  assert.equal(calls[0].cmd, 'createProject');
  assert.equal(calls[0].title, 'New Manual Project');
  assert.equal(catalogRef.value.projects.length, 2);
  assert.equal(calls[1].cmd, 'inboxTriageSet');
  assert.equal(calls[1].args.captureId, 'spark-custom');
  assert.deepEqual(calls[1].args.destination, {
    kind: 'project_todo',
    refId: created.id,
    label: 'New Manual Project',
  });
});

test('useInbox convertToTodo calls inboxTriageSet, falls back to scheduleCreate if needed, and refreshes personalOps', async () => {
  const calls = [];
  const fakeBridge = {
    inboxTriageSet: async args => {
      calls.push({ cmd: 'inboxTriageSet', args });
      return { capture_id: args.captureId, triage_status: 'sorted', destination_kind: 'calendar' };
    },
    scheduleCreate: async args => {
      calls.push({ cmd: 'scheduleCreate', args });
      return { id: args.id, kind: 'todo' };
    },
    inboxList: async () => [
      { id: 'cap-sync', content: 'Sync repo\nLine two detail', triage_status: 'sorted', destination_kind: 'calendar', destination_ref_id: 'inbox-todo-cap-sync' },
    ],
  };
  let personalReloads = 0;
  const inbox = useInbox({
    available: true,
    kernelBridge: fakeBridge,
    loadPersonalOps: async () => {
      personalReloads += 1;
    },
    t: k => k,
  });

  await inbox.convertToTodo(
    {
      id: 'cap-sync',
      content: 'Sync repo\nLine two detail',
      triage_version: 2,
      destination_kind: 'project_todo',
      destination_ref_id: 'bob-agent',
      destination_label: 'bob-agent',
    },
    { dueAtMs: 1796659200000 },
  );

  assert.equal(calls[0].cmd, 'inboxTriageSet');
  assert.equal(calls[0].args.captureId, 'cap-sync');
  assert.deepEqual(calls[0].args.destination, {
    kind: 'todo',
    refId: 'bob-agent',
    label: 'bob-agent',
  });
  assert.equal(calls[0].args.dueAtMs, 1796659200000);
  assert.equal(calls[0].args.expectedVersion, 2);
  assert.equal(calls[1].cmd, 'scheduleCreate');
  assert.equal(calls[1].args.id, 'inbox-todo-cap-sync');
  assert.equal(calls[1].args.projectId, 'bob-agent');
  assert.equal(calls[1].args.kind, 'todo');
  assert.equal(calls[1].args.title, 'Sync repo');
  assert.equal(calls[1].args.notes, 'Line two detail');
  assert.equal(calls[1].args.dueAtMs, 1796659200000);
  assert.equal(personalReloads, 1);
});
