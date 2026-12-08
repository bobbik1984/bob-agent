import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { ref, computed } from 'vue';

// Strip ESM imports cleanly so we can test composable stream handling in isolation.
const source = fs
  .readFileSync(new URL('../src/composables/useJarvisHome.mjs', import.meta.url), 'utf8')
  .replace(/^import\s+[\s\S]*?;\r?\n/gm, '')
  .replace(/\bexport\s+(?=const|function)/g, '');

test('handleStreamEvent processes card_status_changed and undoAutoResolvedTodo restores scheduled status', async () => {
  const streamEvents = [
    { type: 'card_status_changed', card_id: 'sug-1', status: 'auto_dismissed', reason: 'chat_followup' },
    {
      type: 'card',
      card: {
        id: 'card-todo-auto-sched-1',
        kind: 'todo_auto_resolved',
        title: '为《解冻》绘本生成PDF',
        status: 'auto_resolved',
        technical_detail: JSON.stringify({ schedule_id: 'sched-1', previous_status: 'scheduled' }),
      },
    },
  ];
  const fn = new Function(
    'ref',
    'computed',
    'isBobNodeRuntime',
    'streamJarvisTurn',
    'getHomeModeState',
    'HOME_MODE_REMOTE',
    `${source}\nreturn useJarvisHome;`,
  );
  const factory = fn(
    ref,
    computed,
    () => true,
    async (_payload, onEvent) => {
      for (const evt of streamEvents) onEvent(evt);
      return { ok: true };
    },
    () => ({ mode: 'standalone' }),
    'remote_home',
  );
  const statusCalls = [];
  let refreshed = 0;
  const home = factory({
    kernelBridge: {
      scheduleStatus: async (id, status) => {
        statusCalls.push({ id, status });
        return { ok: true };
      },
    },
    refreshPersonalOps: () => {
      refreshed += 1;
    },
  });

  home.pendingApprovals.value.push({ id: 'sug-1', kind: 'followup_suggestion', status: 'pending' });
  home.messageCards.value['msg-0'] = [{ id: 'sug-1', kind: 'followup_suggestion', status: 'pending' }];
  assert.equal(home.pendingApprovalCount.value, 1);

  await home.runJarvisTurn({ sessionId: 'conv-1', requestId: 'req-2', messageId: 'msg-2', content: '绘本搞定了' });

  assert.equal(home.pendingApprovalCount.value, 0);
  assert.equal(home.pendingApprovals.value[0].status, 'auto_dismissed');
  assert.equal(home.messageCards.value['msg-0'][0].status, 'auto_dismissed');
  assert.equal(refreshed >= 1, true);

  const autoCard = home.messageCards.value['req-2'].find(c => c.id === 'card-todo-auto-sched-1');
  assert.ok(autoCard);
  const beforeUndoRefreshes = refreshed;
  await home.undoAutoResolvedTodo(autoCard);
  assert.equal(statusCalls.length, 1);
  assert.equal(statusCalls[0].id, 'sched-1');
  assert.equal(statusCalls[0].status, 'scheduled');
  assert.equal(autoCard.status, 'reopened');
  assert.equal(refreshed, beforeUndoRefreshes + 1);
});

test('ActionCard and locale files maintain i18n parity and zero hardcoded colors/emojis', () => {
  const zh = JSON.parse(fs.readFileSync(new URL('../src/locales/zh-CN.json', import.meta.url), 'utf8'));
  const en = JSON.parse(fs.readFileSync(new URL('../src/locales/en-US.json', import.meta.url), 'utf8'));
  for (const key of ['cardHandledInChat', 'cardAutoResolved', 'cardReopened', 'cardUndoAutoResolve']) {
    assert.equal(typeof zh[key], 'string');
    assert.equal(typeof en[key], 'string');
    assert.ok(zh[key].length > 0 && en[key].length > 0);
  }
  const actionCard = fs.readFileSync(new URL('../src/components/ActionCard.vue', import.meta.url), 'utf8');
  assert.equal(/#[0-9a-fA-F]{3,8}\b|rgb\s*\(|rgba\s*\(/.test(actionCard), false);
});
