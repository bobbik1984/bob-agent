import assert from 'node:assert/strict';
import test from 'node:test';
import { classifyUniversalDrop } from '../src/quick-todo-parser.mjs';

const PROJECTS = [
  { id: 'proj-bob', title: 'bob-agent', status: 'active' },
  { id: 'proj-mall', title: 'IndoorMap', status: 'active' },
];
const NOW = new Date('2026-12-27T09:00:00+08:00');

test('classifyUniversalDrop auto-classifies prefix-free todos, ideas, and links without hijacking chat', () => {
  // 1. Prefix-free natural reminder -> todo with extracted date & time
  const r1 = classifyUniversalDrop('明天下午3点提醒我复核报价单', { now: NOW, projects: PROJECTS });
  assert.equal(r1.intent, 'todo');
  assert.equal(r1.todo.dateLabel, '2026-12-28 15:00');
  assert.match(r1.todo.title, /复核报价单/);

  // 2. Prefix-free reminder without time -> todo
  const r2 = classifyUniversalDrop('别忘了买猫粮', { now: NOW, projects: PROJECTS });
  assert.equal(r2.intent, 'todo');
  assert.equal(r2.todo.title, '买猫粮');

  // 3. Prefix-free dev idea -> idea linked to project
  const r3 = classifyUniversalDrop('有个想法，可以给 bob-agent 加上语音输入', { now: NOW, projects: PROJECTS });
  assert.equal(r3.intent, 'idea');
  assert.equal(r3.projectId, 'proj-bob');

  // 4. Bare YouTube link -> link triage
  const r4 = classifyUniversalDrop('https://www.youtube.com/watch?v=dQw4w9WgXcQ', { now: NOW, projects: PROJECTS });
  assert.equal(r4.intent, 'link');
  assert.equal(r4.url, 'https://www.youtube.com/watch?v=dQw4w9WgXcQ');
  assert.equal(r4.suggestedKind, 'read_later');

  // 5. GitHub link with action note -> link suggesting todo + matched project
  const r5 = classifyUniversalDrop('参考这个给 bob-agent 加上 HTML 复验 https://github.com/example/html-guard', {
    now: NOW,
    projects: PROJECTS,
  });
  assert.equal(r5.intent, 'link');
  assert.equal(r5.suggestedKind, 'todo');
  assert.equal(r5.projectId, 'proj-bob');

  // 6. Normal questions & discussions MUST NOT be hijacked
  assert.equal(classifyUniversalDrop('为什么这里会报错？', { now: NOW, projects: PROJECTS }).intent, 'chat');
  assert.equal(classifyUniversalDrop('帮我对比一下这两个方案的优缺点', { now: NOW, projects: PROJECTS }).intent, 'chat');
  assert.equal(
    classifyUniversalDrop('帮我分析一下这篇文章的核心观点是什么？ https://example.com/post', {
      now: NOW,
      projects: PROJECTS,
    }).intent,
    'chat',
  );
});
