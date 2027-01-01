import test from 'node:test';
import assert from 'node:assert/strict';
import {
  isNativeTextInHistory,
  selectDeduplicatedNativeMessages,
  stripSettledProgressChunks,
} from '../src/native-draft-dedup.mjs';

test('suppresses external-codex duplicate draft when owned request completes on the same turn', () => {
  const historyMessages = [
    { role: 'user', text: 'Continue V09', timestamp: 1000 },
  ];
  const progressText = '已连上 bobbik-pc，确认有 GTX 1660 Ti 和 Blender 4.2.9。\n\n修正后，三把椅子都朝向桌心。';
  const drafts = {
    'req-owned-1': {
      status: 'completed',
      active: false,
      terminal: true,
      timestamp: 2000,
      text: progressText,
    },
    'external-codex-abc-turn1': {
      status: 'completed',
      active: false,
      terminal: true,
      timestamp: 2050,
      text: progressText,
    },
  };
  const visible = selectDeduplicatedNativeMessages({
    drafts,
    historyMessages,
    awaitingReplyId: null,
  });
  assert.equal(visible.length, 1);
  assert.equal(visible[0].id, 'req-owned-1');
  assert.equal(visible[0].text, progressText);
});

test('deduplicates already-settled middle/later progress paragraphs even when an earlier chunk differs', () => {
  const historyMessages = [
    { role: 'user', text: 'Check chairs', timestamp: 1000 },
    { role: 'assistant', text: '第一组行为对照已经跑通，160 号椅两次被使用。', timestamp: 1500 },
    { role: 'assistant', text: '第二张图由 GTX 1660 Ti 渲染完成。', timestamp: 1800 },
  ];
  const draftText = [
    '略有不同的开头提示文本',
    '第一组行为对照已经跑通，160 号椅两次被使用。',
    '第二张图由 GTX 1660 Ti 渲染完成。',
    '正在验证 X1T 上的 Godot 4.3 渲染输出。',
  ].join('\n\n');

  const stripped = stripSettledProgressChunks(draftText, historyMessages);
  assert.equal(
    stripped,
    '略有不同的开头提示文本\n\n正在验证 X1T 上的 Godot 4.3 渲染输出。',
  );
});

test('collapses repeated identical paragraphs within a single draft and across sibling drafts', () => {
  const historyMessages = [{ role: 'user', text: 'Go', timestamp: 1000 }];
  const drafts = {
    'req-1': {
      active: true,
      terminal: false,
      timestamp: 1100,
      text: '步骤一完成。\n\n步骤一完成。\n\n步骤二完成。',
    },
    'req-2': {
      active: true,
      terminal: false,
      timestamp: 1200,
      text: '步骤二完成。\n\n步骤三完成。',
    },
  };
  const visible = selectDeduplicatedNativeMessages({ drafts, historyMessages });
  assert.equal(visible.length, 2);
  assert.equal(visible[0].text, '步骤一完成。\n\n步骤二完成。');
  assert.equal(visible[1].text, '步骤三完成。');
});

test('preserves short current reply when previous turn contains it as a substring', () => {
  const historyMessages = [
    { role: 'user', text: 'Start task', timestamp: 1000 },
    { role: 'assistant', text: 'OK, starting.', timestamp: 1200 },
    { role: 'user', text: 'Confirmed?', timestamp: 2000 },
  ];
  assert.equal(isNativeTextInHistory('OK', historyMessages), false);
  const visible = selectDeduplicatedNativeMessages({
    drafts: {
      'req-2': { active: true, terminal: false, timestamp: 2100, text: 'OK' },
    },
    historyMessages,
  });
  assert.equal(visible.length, 1);
  assert.equal(visible[0].text, 'OK');
});

test('preserves unique suffix from external-codex draft when owned draft only has prefix', () => {
  const historyMessages = [{ role: 'user', text: 'Run job', timestamp: 1000 }];
  const visible = selectDeduplicatedNativeMessages({
    drafts: {
      'req-owned': { active: true, terminal: false, timestamp: 1100, text: 'Paragraph A' },
      'external-codex-1': {
        active: true,
        terminal: false,
        timestamp: 1200,
        text: 'Paragraph A\n\nParagraph B',
      },
    },
    historyMessages,
  });
  assert.equal(visible.length, 2);
  assert.equal(visible[0].text, 'Paragraph A');
  assert.equal(visible[1].text, 'Paragraph B');
});

test('preserves legitimate non-consecutive repeated paragraphs within a single draft', () => {
  const historyMessages = [{ role: 'user', text: 'Verify twice', timestamp: 1000 }];
  const visible = selectDeduplicatedNativeMessages({
    drafts: {
      'req-1': {
        active: true,
        terminal: false,
        timestamp: 1100,
        text: 'Done\n\nChecking again\n\nDone',
      },
    },
    historyMessages,
  });
  assert.equal(visible.length, 1);
  assert.equal(visible[0].text, 'Done\n\nChecking again\n\nDone');
});
