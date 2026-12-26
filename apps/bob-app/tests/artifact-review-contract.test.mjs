import assert from 'node:assert/strict';
import test from 'node:test';
import {
  buildOnlineOperationPayload,
  buildTaskReviewVersions,
} from '../src/artifact-review-contract.mjs';
import { createKernelBridge } from '../src/kernel-bridge.mjs';
import { useOnlineWorkNode } from '../src/composables/useOnlineWorkNode.mjs';

test('buildTaskReviewVersions shows a single V1 draft instead of fabricating identical V1/V2', () => {
  const singleDraft = buildTaskReviewVersions(
    { id: 't-1', title: 'open-day.html', initial_output: '<h1>Draft 1</h1>' },
    {},
  );
  assert.equal(singleDraft.length, 1);
  assert.equal(singleDraft[0].versionLabel, 'V1');
  assert.equal(singleDraft[0].textContent, '<h1>Draft 1</h1>');

  const twoDrafts = buildTaskReviewVersions(
    {
      id: 't-2',
      title: 'open-day.html',
      parent_version_id: 'exec-t2-v1',
      latest_artifact_version_id: 'exec-t2-v2',
      initial_output: '<h1>Saturday</h1>',
      latest_output: '<h1>RSVP</h1>',
    },
    {},
  );
  assert.equal(twoDrafts.length, 2);
  assert.equal(twoDrafts[0].id, 'exec-t2-v1');
  assert.equal(twoDrafts[1].id, 'exec-t2-v2');
  assert.notEqual(twoDrafts[0].textContent, twoDrafts[1].textContent);
});

test('useOnlineWorkNode + kernelBridge preserve distinct versionId, verdict, note, and annotations', async () => {
  const calls = [];
  const bridge = createKernelBridge(
    (cmd, args) => {
      calls.push({ cmd, args });
      return Promise.resolve({ status: 'completed' });
    },
    () => true,
  );

  const online = useOnlineWorkNode({
    available: true,
    kernelBridge: bridge,
    modelHub: { value: { state: { remote_nodes: [] } } },
    loadModelHub: async () => {},
    reload: async () => {},
  });
  online.onlineState.origin = 'https://bob-online.example.com';
  online.onlineState.selectedProjectId = 'proj-open-day';

  await online.handleOnlineSubmitOperation({
    kind: 'review',
    operationKind: 'review',
    verdict: 'approved',
    projectId: 'proj-open-day',
    taskId: 'task-open-day',
    versionId: 'exec-v1',
    note: 'Checked V1',
  });
  await online.handleOnlineSubmitOperation({
    kind: 'review',
    operationKind: 'review',
    verdict: 'approved',
    projectId: 'proj-open-day',
    taskId: 'task-open-day',
    versionId: 'exec-v2',
    note: 'Checked V2',
  });

  const reviewCalls = calls.filter(c => c.cmd === 'app_online_submit_operation');
  assert.equal(reviewCalls.length, 2);
  assert.equal(reviewCalls[0].args.operationKind, 'review');
  assert.equal(reviewCalls[0].args.versionId, 'exec-v1');
  assert.equal(reviewCalls[0].args.verdict, 'approved');
  assert.equal(reviewCalls[0].args.note, 'Checked V1');
  assert.equal(reviewCalls[1].args.versionId, 'exec-v2');
  assert.equal(reviewCalls[1].args.note, 'Checked V2');
  assert.notEqual(reviewCalls[0].args.requestId, reviewCalls[1].args.requestId);

  const revReq = buildOnlineOperationPayload({
    operationKind: 'revise',
    taskId: 'task-open-day',
    parentVersionId: 'exec-v2',
    artifactPath: 'open-day.html',
    prompt: 'Remove unconfirmed date',
    annotations: [{ id: 'a1', comment: 'Change Saturday to RSVP' }],
  });
  assert.equal(revReq.artifactPath, 'open-day.html');
  assert.equal(revReq.annotations.length, 1);
});
