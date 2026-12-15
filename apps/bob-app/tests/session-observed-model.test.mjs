import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  buildHarnessModelOptions,
  resolveModelLabel,
  resolveEffortLabel,
} from '../src/harness-models.mjs';

test('observed session model and effort resolve labels and inject missing observed option', () => {
  assert.equal(resolveModelLabel('codex', 'gpt-6.3-astra'), 'GPT-6.3-Astra');
  assert.equal(resolveModelLabel('codex', 'gpt-6-luna'), 'gpt-6-luna');
  assert.equal(
    resolveEffortLabel('high', k => ({ effortHigh: '思考: 高' }[k] || k)),
    '高',
  );
  assert.equal(
    resolveEffortLabel('xhigh', k => ({ effortXHigh: 'Effort: X-High' }[k] || k)),
    'X-High',
  );

  const opts = buildHarnessModelOptions('codex', null, '模型: 默认（当前 GPT-6.3-Astra）', 'gpt-6-luna');
  assert.equal(opts[0].value, '');
  assert.equal(opts[0].label, '模型: 默认（当前 GPT-6.3-Astra）');
  assert.ok(opts.some(o => o.value === 'gpt-6-luna'));
});

test('observed model locale keys stay symmetric between zh-CN and en-US', () => {
  const zh = JSON.parse(readFileSync(new URL('../src/locales/zh-CN.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../src/locales/en-US.json', import.meta.url), 'utf8'));
  for (const k of ['modelNodeDefaultObserved', 'effortNodeDefaultObserved']) {
    assert.ok(typeof zh[k] === 'string' && zh[k].length > 0, `missing zh key ${k}`);
    assert.ok(typeof en[k] === 'string' && en[k].length > 0, `missing en key ${k}`);
  }
});
