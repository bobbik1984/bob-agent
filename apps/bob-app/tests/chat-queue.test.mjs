import test from 'node:test';
import assert from 'node:assert/strict';
import {
  MAX_QUEUED_MESSAGES,
  coalesceQueuedMessages,
  enqueueQueuedMessage,
  loadQueuedMessages,
  queuePreviewText,
  removeQueuedMessage,
  saveQueuedMessages,
} from '../src/chat-queue.mjs';

function makeStorage() {
  const map = new Map();
  return {
    getItem: k => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: k => map.delete(k),
  };
}

test('enqueueQueuedMessage, coalesceQueuedMessages, removeQueuedMessage, and preview', () => {
  let list = [];
  list = enqueueQueuedMessage(list, { id: 'q1', text: 'First follow-up' });
  list = enqueueQueuedMessage(list, {
    id: 'q2',
    text: 'Second follow-up',
    attachments: [{ name: 'a.txt', size: 12 }],
  });
  assert.equal(list.length, 2);

  const preview = queuePreviewText(list);
  assert.equal(preview, 'First follow-up / Second follow-up');

  const merged = coalesceQueuedMessages(list);
  assert.equal(merged.text, 'First follow-up\n\nSecond follow-up');
  assert.equal(merged.attachments.length, 1);
  assert.equal(merged.count, 2);

  list = removeQueuedMessage(list, 'q1');
  assert.equal(list.length, 1);
  assert.equal(list[0].id, 'q2');
});

test('queue persistence roundtrip handles clear and enforces max size', () => {
  const store = makeStorage();
  let list = [];
  for (let i = 0; i < MAX_QUEUED_MESSAGES; i++) {
    list = enqueueQueuedMessage(list, { id: `q-${i}`, text: `msg ${i}` });
  }
  assert.throws(() => enqueueQueuedMessage(list, { text: 'overflow' }), /QUEUE_LIMIT_REACHED/);
  saveQueuedMessages('bob-main-queue:c1', list, store);

  const loaded = loadQueuedMessages('bob-main-queue:c1', store);
  assert.equal(loaded.length, MAX_QUEUED_MESSAGES);
  assert.equal(loaded[0].text, 'msg 0');

  saveQueuedMessages('bob-main-queue:c1', [], store);
  assert.deepEqual(loadQueuedMessages('bob-main-queue:c1', store), []);
});
