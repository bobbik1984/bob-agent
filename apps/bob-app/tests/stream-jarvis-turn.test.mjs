import assert from 'node:assert/strict';
import { test, afterEach } from 'node:test';
import { streamJarvisTurn } from '../src/http-bridge.mjs';

const originalFetch = globalThis.fetch;
const originalWindow = globalThis.window;

afterEach(() => {
  globalThis.fetch = originalFetch;
  if (originalWindow === undefined) delete globalThis.window;
  else globalThis.window = originalWindow;
});

function stream(data, onEvent) {
  globalThis.window = { __BOB_NODE_RUNTIME__: true };
  globalThis.fetch = async () => new Response(data, { headers: { 'Content-Type': 'text/event-stream' } });
  return streamJarvisTurn({}, onEvent);
}

const frame = evt => `data: ${JSON.stringify(evt)}\r\n\r\n`;
const done = { type: 'done', reply: 'hello' };

test('done returns the wire event and forwards deltas', async () => {
  const seen = [];
  const delta = { type: 'delta', delta: 'hello' };
  assert.deepEqual(await stream(frame(delta) + frame(done), evt => seen.push(evt)), done);
  assert.deepEqual(seen, [delta, done]);
});

for (const event of [{ type: 'approval_request' }, { type: 'approval_required' }, { event: 'suspended' }]) {
  test(`${event.type || event.event} suspends cleanly`, async () => {
    assert.deepEqual(await stream(frame(event)), { ok: true, suspended: true, event });
  });
}

test('done or error supersedes a pending approval', async () => {
  const approval = frame({ event: 'approval_request' });
  assert.deepEqual(await stream(approval + frame(done)), done);
  await assert.rejects(stream(approval + frame({ event: 'error', code: 'DENIED' })), /DENIED/);
});

test('cancelled resolves explicitly', async () => {
  const event = { event: 'cancelled' };
  assert.deepEqual(await stream(frame(event)), { ok: true, cancelled: true, event });
});

test('error rejects with the server error', async () => {
  await assert.rejects(stream(frame({ type: 'error', error: 'TURN_FAILED' })), /TURN_FAILED/);
});

test('delta followed by EOF is interrupted', async () => {
  await assert.rejects(stream(frame({ type: 'delta' })), /STREAM_INTERRUPTED/);
});

test('missing body is interrupted', async () => {
  await assert.rejects(stream(null), /STREAM_INTERRUPTED/);
});

test('malformed data is a protocol error', async () => {
  await assert.rejects(stream('data: {oops}\n\n'), /STREAM_PROTOCOL_ERROR/);
});

test('callback exceptions propagate unchanged', async () => {
  const failure = new Error('callback failed');
  await assert.rejects(stream(frame(done), () => { throw failure; }), error => error === failure);
});
