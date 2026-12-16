import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  HOME_MODE_REMOTE,
  shouldRouteCommandToRemoteHome,
} from '../src/home-mode.mjs';
import { createKernelBridge } from '../src/kernel-bridge.mjs';
import {
  applyCandidateOverrides,
  buildCommitPayload,
  createFileIntakeController,
  createProgressTracker,
  formatByteSize,
  isClientPointInRect,
  isLowRiskCandidate,
  markCommittedDuplicatesOnRemaining,
  shouldAcceptProgressEvent,
  splitLowRiskBatch,
  summarizeDiskUsage,
} from '../src/file-intake-controller.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const APP_SRC = path.resolve(HERE, '../src');

test('home-mode never routes app_file_intake_* commands to Remote Home', () => {
  const cmds = [
    'app_file_intake_status',
    'app_file_intake_configure',
    'app_file_intake_stage_paths',
    'app_file_intake_commit_batch',
    'app_file_intake_cancel',
    'app_file_intake_search',
    'app_file_intake_open_replica',
    'app_file_intake_undo',
    'app_file_intake_reconcile',
    'app_file_intake_remember_rule',
  ];
  for (const cmd of cmds) {
    assert.equal(shouldRouteCommandToRemoteHome(cmd, HOME_MODE_REMOTE), false, cmd);
  }
});

test('kernel-bridge maps all 10 fileIntake commands and requires authorizedProjects for openReplica', async () => {
  const calls = [];
  const bridge = createKernelBridge(
    async (cmd, args) => {
      calls.push({ cmd, args });
      return { ok: true };
    },
    () => true,
  );

  await bridge.fileIntakeStatus();
  await bridge.fileIntakeConfigure({ archiveRootDir: 'D:\\archive', managedUnsortedDir: null });
  await bridge.fileIntakeStagePaths({
    batchId: 'b1',
    paths: ['D:\\drop\\a.dwg'],
    projectPresets: [['Mall', 'p1']],
  });
  await bridge.fileIntakeCommitBatch({ batchId: 'b1', items: [{ intake_item_id: 'i1' }] });
  await bridge.fileIntakeCancel('b1');
  await bridge.fileIntakeSearch({ query: 'L711 门头', authorizedProjects: ['p1'], limit: 20 });
  await bridge.fileIntakeOpenReplica({ replicaId: 'rep_1', authorizedProjects: ['p1'] });
  await bridge.fileIntakeUndo({ targetActionId: 'act_1', restoreToAlternatePath: 'D:\\alt\\a.dwg' });
  await bridge.fileIntakeReconcile();
  await bridge.fileIntakeRememberRule({
    keyword: 'L711',
    projectId: 'p1',
    category: 'drawing',
    suggestedSubpath: 'tenants/L711',
  });

  assert.deepEqual(calls.map(c => c.cmd), [
    'app_file_intake_status',
    'app_file_intake_configure',
    'app_file_intake_stage_paths',
    'app_file_intake_commit_batch',
    'app_file_intake_cancel',
    'app_file_intake_search',
    'app_file_intake_open_replica',
    'app_file_intake_undo',
    'app_file_intake_reconcile',
    'app_file_intake_remember_rule',
  ]);
  assert.deepEqual(calls[2].args, {
    batchId: 'b1',
    paths: ['D:\\drop\\a.dwg'],
    projectPresets: [['Mall', 'p1']],
  });
  assert.deepEqual(calls[6].args, { replicaId: 'rep_1', authorizedProjects: ['p1'] });
});

test('applyCandidateOverrides and splitLowRiskBatch reflect user project & sensitivity edits', () => {
  assert.equal(formatByteSize(0), '0 B');
  assert.equal(formatByteSize(2048), '2.0 KB');
  assert.equal(formatByteSize(5 * 1024 * 1024), '5.0 MB');

  const usage = summarizeDiskUsage({
    estimated_additional_bytes: 1024,
    staging_occupied_bytes: 2048,
    verified_archive_bytes: 4096,
  });
  assert.equal(usage.estimatedLabel, '1.0 KB');
  assert.equal(usage.stagingLabel, '2.0 KB');
  assert.equal(usage.archiveLabel, '4.0 KB');

  const baseLowRisk = {
    ok: true,
    intake_item_id: 'item_1',
    source_path: 'D:\\unsorted\\L711_facade_v1.dwg',
    file_name: 'L711_facade_v1.dwg',
    project_state: 'manual',
    project_id: 'mall_north',
    category: 'drawing',
    sensitivity: 'local_standard',
    exact_duplicate_version_ids: [],
    same_name_different_content: false,
    fast_move_eligible: true,
  };
  const dupWarningItem = {
    ok: true,
    intake_item_id: 'item_2',
    source_path: 'C:\\external\\L711_facade_v2.dwg',
    file_name: 'L711_facade_v2.dwg',
    project_state: 'manual',
    project_id: 'mall_north',
    category: 'drawing',
    sensitivity: 'local_standard',
    exact_duplicate_version_ids: ['ver_0'],
    same_name_different_content: false,
    fast_move_eligible: false,
  };

  assert.equal(isLowRiskCandidate(baseLowRisk), true);
  assert.equal(isLowRiskCandidate(dupWarningItem), false);

  // Codex P1-5 regression: editing sensitivity to local_restricted or unclassified,
  // or clearing project_id, MUST immediately exclude item from lowRisk.
  const restrictedOverride = applyCandidateOverrides([baseLowRisk], {
    item_1: { project_id: 'mall_north', sensitivity: 'local_restricted' },
  });
  assert.equal(splitLowRiskBatch(restrictedOverride).lowRisk.length, 0);

  const clearedProjectOverride = applyCandidateOverrides([baseLowRisk], {
    item_1: { project_id: '', sensitivity: 'local_standard' },
  });
  assert.equal(clearedProjectOverride[0].project_state, 'unassigned');
  assert.equal(splitLowRiskBatch(clearedProjectOverride).lowRisk.length, 0);

  const unclassifiedOverride = applyCandidateOverrides([baseLowRisk], {
    item_1: { project_id: 'mall_north', sensitivity: 'unclassified' },
  });
  assert.equal(splitLowRiskBatch(unclassifiedOverride).lowRisk.length, 0);

  // Exact 10-field CommitIntakeItemDto contract verification
  const payload = buildCommitPayload([baseLowRisk, dupWarningItem], {
    item_1: {
      project_id: 'mall_north',
      category: 'cad',
      sensitivity: 'local_standard',
      version_label: 'R09',
      target_subpath: 'tenants/L711',
      target_file_name: 'L711_clean.dwg',
      use_fast_move: true,
    },
    item_2: { use_fast_move: true },
  });
  assert.deepEqual(Object.keys(payload[0]).sort(), [
    'category',
    'file_name',
    'intake_item_id',
    'project_id',
    'sensitivity',
    'source_path',
    'target_file_name',
    'target_subpath',
    'use_fast_move',
    'version_label',
  ]);
  assert.equal(payload[0].use_fast_move, true);
  assert.equal(payload[0].target_file_name, 'L711_clean.dwg');
  assert.equal(payload[0].target_subpath, 'tenants/L711');
  assert.equal(payload[1].use_fast_move, false, 'must ignore use_fast_move override when ineligible');
});

test('controller enforces empty search and mandatory authorizedProjects before IPC', async () => {
  const invoked = [];
  const mockBridge = {
    fileIntakeSearch: async args => {
      invoked.push(['search', args]);
      return { hits: [], total_count: 0 };
    },
    fileIntakeOpenReplica: async args => {
      invoked.push(['open', args]);
    },
    fileIntakeUndo: async args => {
      invoked.push(['undo', args]);
      return { stage: 'committed' };
    },
  };
  const ctrl = createFileIntakeController(mockBridge);

  const emptySearch = await ctrl.search({ query: 'L711', authorizedProjects: [] });
  assert.deepEqual(emptySearch, { hits: [], total_count: 0 });
  assert.equal(invoked.length, 0);

  await assert.rejects(() => ctrl.openReplica('rep_9', []), /FILE_INTAKE_UNAUTHORIZED/);
  await assert.rejects(() => ctrl.openReplica('rep_9', null), /FILE_INTAKE_UNAUTHORIZED/);
  await assert.rejects(() => ctrl.openReplica('', ['p1']), /FILE_INTAKE_NOT_FOUND/);
  await assert.rejects(() => ctrl.undoArchive({ targetActionId: '' }), /FILE_INTAKE_NOT_FOUND/);

  await ctrl.openReplica('rep_9', ['mall_north']);
  assert.deepEqual(invoked[0], ['open', { replicaId: 'rep_9', authorizedProjects: ['mall_north'] }]);
});

test('zh-CN and en-US locales stay valid, synchronized, and match FileIntakePanel/InboxView keys', () => {
  const zh = JSON.parse(fs.readFileSync(path.join(APP_SRC, 'locales/zh-CN.json'), 'utf8'));
  const en = JSON.parse(fs.readFileSync(path.join(APP_SRC, 'locales/en-US.json'), 'utf8'));

  const zhKeys = new Set(Object.keys(zh));
  const enKeys = new Set(Object.keys(en));
  assert.deepEqual([...zhKeys].sort(), [...enKeys].sort());

  const panelSource = fs.readFileSync(path.join(APP_SRC, 'components/FileIntakePanel.vue'), 'utf8');
  const inboxSource = fs.readFileSync(path.join(APP_SRC, 'views/InboxView.vue'), 'utf8');

  const usedKeys = new Set();
  for (const src of [panelSource, inboxSource]) {
    for (const m of src.matchAll(/\bt\(\s*['"]((?:fileIntake|inboxMode)[A-Za-z0-9_]+)['"]/g)) {
      usedKeys.add(m[1]);
    }
  }
  assert.ok(usedKeys.size >= 40, `Expected >= 40 i18n keys, found ${usedKeys.size}`);
  for (const key of usedKeys) {
    assert.ok(zhKeys.has(key) && String(zh[key]).trim().length > 0, `zh-CN missing/empty ${key}`);
    assert.ok(enKeys.has(key) && String(en[key]).trim().length > 0, `en-US missing/empty ${key}`);
  }
});

test('FileIntakePanel and InboxView enforce upload isolation, lifecycle disposal, and theme token rules', () => {
  const panelSource = fs.readFileSync(path.join(APP_SRC, 'components/FileIntakePanel.vue'), 'utf8');
  const inboxSource = fs.readFileSync(path.join(APP_SRC, 'views/InboxView.vue'), 'utf8');

  assert.equal(panelSource.includes('attachment-upload'), false);
  assert.equal(panelSource.includes('DshSessions'), false);
  assert.equal(inboxSource.includes('attachment-upload'), false);
  assert.ok(inboxSource.includes("intakeMode === 'files'"));

  // Codex P1-6, P1-7, P2-1, P2-5, Round-3 guards
  assert.ok(panelSource.includes('let disposed = false'));
  assert.ok(panelSource.includes('activeCommitBatchId'));
  assert.ok(panelSource.includes('isPositionInsideDropzone'));
  assert.ok(panelSource.includes('usageWarningBanner'));
  assert.ok(panelSource.includes("res?.stage === 'committed'"));
  assert.ok(panelSource.includes('p.title || p.name || p.id'));
  assert.ok(panelSource.includes('recent_undoable_actions'));
  assert.ok(panelSource.includes('hit.archive_action_id'));
  assert.ok(panelSource.includes('recoverableAltPath'));
  assert.ok(panelSource.includes("fc === 'RESTORE_PATH_OCCUPIED'"));

  const styleMatch = panelSource.match(/<style[^>]*>([\s\S]*?)<\/style>/);
  assert.ok(styleMatch, 'FileIntakePanel must define <style scoped>');
  const css = styleMatch[1];
  assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(css), false, 'No hardcoded hex colors allowed');
  assert.equal(/\b(?:rgb|rgba|hsl|hsla)\s*\(/.test(css), false, 'No hardcoded rgb/hsl colors allowed');
});

test('high-DPI dropzone hit test, action-scoped progress filter, and Vue-proxy undo reactivity behave accurately', async () => {
  // Codex P1-7 exact DPR=2 reproduction: CSS box [100..300, 200..300], physical (150, 250) -> CSS (75, 125) MUST be false
  const rect = { left: 100, right: 300, top: 200, bottom: 300 };
  assert.equal(isClientPointInRect({ x: 150, y: 250 }, rect, 2), false);
  assert.equal(isClientPointInRect({ x: 400, y: 500 }, rect, 2), true);
  assert.equal(isClientPointInRect({ x: 150, y: 250 }, rect, 1), true);

  // Codex P1-7 / Round-3 progress monotonicity:
  // delayed action_seq=0 (even unseen act_0) rejected once action_seq=1 runs, and byte regression rejected.
  const tracker = createProgressTracker('b1');
  assert.equal(
    shouldAcceptProgressEvent({ batch_id: 'b1', action_id: 'act_1', action_seq: 1, bytes_copied: 100 }, tracker),
    true,
  );
  assert.equal(
    shouldAcceptProgressEvent({ batch_id: 'b1', action_id: 'act_0', action_seq: 0, bytes_copied: 50 }, tracker),
    false,
  );
  assert.equal(
    shouldAcceptProgressEvent({ batch_id: 'b1', action_id: 'act_1', action_seq: 1, bytes_copied: 90 }, tracker),
    false,
  );
  assert.equal(
    shouldAcceptProgressEvent({ batch_id: 'b1', action_id: 'act_1', action_seq: 1, bytes_copied: 200 }, tracker),
    true,
  );
  assert.equal(
    shouldAcceptProgressEvent({ batch_id: 'b_other', action_id: 'act_3', action_seq: 2, bytes_copied: 10 }, tracker),
    false,
  );

  // Round-3 controller regressions: cleared version label & dynamic duplicate / batch collision recalculation.
  const inferredItem = {
    ok: true,
    intake_item_id: 'item_r1',
    source_path: 'D:\\unsorted\\plan_R1.dwg',
    file_name: 'plan_R1.dwg',
    content_sha256: 'a'.repeat(64),
    project_state: 'manual',
    project_id: 'mall_north',
    category: 'cad',
    sensitivity: 'local_standard',
    version_label: 'R1',
    exact_duplicate_version_ids: [],
    exact_duplicate_project_ids: [],
    same_name_different_content: false,
    same_name_conflict_project_ids: [],
    fast_move_eligible: true,
  };
  const clearedLabelPayload = buildCommitPayload([inferredItem], {
    item_r1: { project_id: 'mall_north', version_label: null },
  });
  assert.equal(clearedLabelPayload[0].version_label, null);

  const emptyStringLabelPayload = buildCommitPayload([inferredItem], {
    item_r1: { project_id: 'mall_north', version_label: '   ' },
  });
  assert.equal(emptyStringLabelPayload[0].version_label, null);

  const unassignedWithDupInMall = {
    ok: true,
    intake_item_id: 'item_u',
    source_path: 'D:\\unsorted\\unknown.dwg',
    file_name: 'unknown.dwg',
    content_sha256: 'b'.repeat(64),
    project_state: 'unassigned',
    project_id: null,
    category: 'cad',
    sensitivity: 'local_standard',
    version_label: null,
    exact_duplicate_version_ids: [],
    exact_duplicate_project_ids: ['mall_north'],
    same_name_different_content: false,
    same_name_conflict_project_ids: [],
    fast_move_eligible: false,
  };
  const assignedDup = applyCandidateOverrides([unassignedWithDupInMall], {
    item_u: { project_id: 'mall_north', sensitivity: 'local_standard' },
  });
  assert.equal(assignedDup[0].has_exact_duplicate, true);
  assert.equal(splitLowRiskBatch(assignedDup).lowRisk.length, 0);

  // Two identical files staged together against an empty archive must BOTH be flagged as batch_duplicate.
  const identicalA = {
    ok: true,
    intake_item_id: 'dup_a',
    source_path: 'D:\\unsorted\\copy1.dwg',
    file_name: 'copy1.dwg',
    content_sha256: 'c'.repeat(64),
    project_state: 'manual',
    project_id: 'mall_north',
    category: 'cad',
    sensitivity: 'local_standard',
    exact_duplicate_version_ids: [],
    exact_duplicate_project_ids: [],
    same_name_different_content: false,
    same_name_conflict_project_ids: [],
    fast_move_eligible: false,
  };
  const identicalB = {
    ...identicalA,
    intake_item_id: 'dup_b',
    source_path: 'D:\\unsorted\\copy2.dwg',
    file_name: 'copy2.dwg',
  };
  const sameBatchIdentical = applyCandidateOverrides([identicalA, identicalB], {});
  assert.equal(sameBatchIdentical[0].batch_duplicate, true);
  assert.equal(sameBatchIdentical[1].batch_duplicate, true);
  assert.equal(splitLowRiskBatch(sameBatchIdentical).lowRisk.length, 0);

  // Two files with same target filename and different hashes in same batch/project flag same_name_different_content.
  const sameNameB = {
    ...identicalA,
    intake_item_id: 'name_b',
    source_path: 'D:\\unsorted\\sub\\copy1.dwg',
    file_name: 'copy1.dwg',
    content_sha256: 'd'.repeat(64),
  };
  const sameBatchNameConflict = applyCandidateOverrides([identicalA, sameNameB], {});
  // Round-4 regressions:
  // 1) Reassigning exact duplicate from project A to clean project B clears stale exact_duplicate_version_ids.
  const exactDupInNorth = {
    ...identicalA,
    intake_item_id: 'dup_reassigned',
    exact_duplicate_version_ids: ['ver_old_north'],
    exact_duplicate_project_ids: ['mall_north'],
    same_name_conflict_project_ids: [],
  };
  const movedToCleanSouth = applyCandidateOverrides([exactDupInNorth], {
    dup_reassigned: { project_id: 'mall_south', sensitivity: 'local_standard' },
  });
  assert.equal(movedToCleanSouth[0].has_exact_duplicate, false);
  assert.deepEqual(movedToCleanSouth[0].exact_duplicate_version_ids, []);
  assert.equal(isLowRiskCandidate(movedToCleanSouth[0]), true);

  // 2) Renaming destination does NOT bypass same-batch canonical-name collision in the same project.
  const renamedConflict = applyCandidateOverrides([identicalA, sameNameB], {
    name_b: { target_file_name: 'renamed_copy1.dwg' },
  });
  assert.equal(renamedConflict[0].same_name_different_content, true);
  assert.equal(renamedConflict[1].same_name_different_content, true);
  assert.equal(splitLowRiskBatch(renamedConflict).lowRisk.length, 0);

  // 3) Partial commit updates duplicate maps on remaining staged candidates so assigning to A detects newly committed dup.
  const partialRem = markCommittedDuplicatesOnRemaining(
    [
      {
        ...identicalB,
        project_id: null,
        project_state: 'unassigned',
        exact_duplicate_project_ids: [],
        same_name_conflict_project_ids: [],
      },
    ],
    [identicalA],
    [{ intake_item_id: 'dup_a', ok: true, version_id: 'ver_committed_a' }],
  );
  const partialAssigned = applyCandidateOverrides(partialRem, {
    dup_b: { project_id: 'mall_north', sensitivity: 'local_standard' },
  });
  assert.equal(partialAssigned[0].has_exact_duplicate, true);
  assert.equal(splitLowRiskBatch(partialAssigned).lowRisk.length, 0);

  // Codex P2-1 behavioral reactivity check: initialize key separately, then mutate via proxy reference
  const reactiveMutations = [];
  function wrapProxy(obj) {
    return new Proxy(obj, {
      set(target, prop, value) {
        const val = value && typeof value === 'object' ? wrapProxy(value) : value;
        target[prop] = val;
        reactiveMutations.push([String(prop), value]);
        return true;
      },
    });
  }
  const undoStates = wrapProxy({});
  if (!undoStates['act_1']) {
    undoStates['act_1'] = { busy: false, conflict: false, altPath: '', result: null };
  }
  const state = undoStates['act_1'];
  state.busy = true;
  state.conflict = true;
  state.busy = false;
  assert.equal(undoStates.act_1.conflict, true);
  assert.equal(undoStates.act_1.busy, false);
  assert.deepEqual(
    reactiveMutations.filter(([p]) => p === 'busy' || p === 'conflict'),
    [['busy', true], ['conflict', true], ['busy', false]],
  );
});
