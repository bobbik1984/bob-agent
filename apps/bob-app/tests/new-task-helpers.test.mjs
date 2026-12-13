import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildHarnessEffortOptions,
  buildHarnessModelOptions,
  deriveConversationTitle,
  isAbsoluteWorkspacePath,
  mapCreationErrorKey,
  splitParentAndSlug,
} from '../src/harness-models.mjs';

test('deriveConversationTitle strips headings and prefixes from first line', () => {
  assert.equal(
    deriveConversationTitle('# 项目任务: Winter Shelter 从零重构\n请由 Bob Online 负责推进', 'winter'),
    'Winter Shelter 从零重构',
  );
  assert.equal(
    deriveConversationTitle('   \nTask: Build offline sync engine\nmore details', 'sync'),
    'Build offline sync engine',
  );
  assert.equal(deriveConversationTitle('', 'D:\\Code\\winter'), 'winter');
});

test('isAbsoluteWorkspacePath and splitParentAndSlug distinguish short names vs absolute paths', () => {
  assert.equal(isAbsoluteWorkspacePath('winter'), false);
  assert.equal(isAbsoluteWorkspacePath('projects/winter'), false);
  assert.equal(isAbsoluteWorkspacePath('/home/ubuntu/winter'), true);
  assert.equal(isAbsoluteWorkspacePath('~/winter'), true);
  assert.equal(isAbsoluteWorkspacePath('D:\\Code\\winter'), true);

  assert.deepEqual(splitParentAndSlug('/home/ubuntu/winter'), {
    parentDir: '/home/ubuntu',
    slug: 'winter',
  });
  assert.deepEqual(splitParentAndSlug('D:\\winter'), {
    parentDir: 'D:\\',
    slug: 'winter',
  });
  assert.equal(splitParentAndSlug('winter'), null);
});

test('mapCreationErrorKey maps structured backend errors cleanly', () => {
  assert.equal(mapCreationErrorKey(new Error('HOST_PATH_EMPTY')).key, 'createWorkspaceRequired');
  assert.equal(mapCreationErrorKey(new Error('HOST_DIR_NOT_FOUND')).key, 'createWorkspaceNotFound');
  assert.equal(mapCreationErrorKey(new Error('BOOTSTRAP_SLUG_INVALID')).key, 'createBootstrapFailed');
  assert.equal(mapCreationErrorKey(new Error('HARNESS_EXECUTABLE_MISSING')).key, 'createToolExecutableMissing');
  assert.equal(mapCreationErrorKey(new Error('NODE_NOT_PAIRED_BOB_NODE: x1t')).key, 'createNodeNotPaired');
});

test('buildHarnessModelOptions uses curated SSOT codex models and removes stale ones', () => {
  const codexOpts = buildHarnessModelOptions('codex', null, 'Default');
  const ids = codexOpts.map(o => o.value);
  assert.ok(ids.includes('gpt-6.3-astra'));
  assert.ok(ids.includes('gpt-6.2-sol'));
  assert.ok(!ids.includes('gpt-6.2-astra'));
  assert.ok(!ids.includes('gpt-6-sol'));

  const efforts = buildHarnessEffortOptions('codex', 'gpt-6.3-astra', null, 'Default');
  assert.ok(efforts.some(e => e.value === 'xhigh'));
});
