import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { rowHarnessLabel, resolveRemoteSessionTitle } from '../src/conversation-directory.mjs';
import { HARNESS_FALLBACK_MODELS, buildHarnessModelOptions } from '../src/harness-models.mjs';
import { getProviderLogo } from '../src/layout-mode.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const srcDir = path.resolve(__dirname, '../src');

test('Grok CLI harness is registered across directory labels, fallback models, logos, and session UI', () => {
  assert.equal(rowHarnessLabel({ remote: true, harness: 'grok' }), 'Grok');
  assert.equal(
    resolveRemoteSessionTitle({ 'vps3::grok:01a2bd30-09d2-71e2': 'Grok 3D Review' }, 'other', 'grok:01a2bd30-09d2-71e2'),
    'Grok 3D Review',
  );
  assert.ok(Array.isArray(HARNESS_FALLBACK_MODELS.grok) && HARNESS_FALLBACK_MODELS.grok.length >= 2);
  const opts = buildHarnessModelOptions('grok', [], 'Node default');
  assert.ok(opts.some(o => o.value === 'grok-4.7'));
  assert.ok(opts.some(o => o.value === 'grok-4.7-build-fast'));
  assert.equal(getProviderLogo('grok'), '/logos/grok.png');

  const dshSrc = fs.readFileSync(path.join(srcDir, 'components/DshSessions.vue'), 'utf8');
  assert.match(dshSrc, /sid\.startsWith\('grok:'\)/);
  assert.match(dshSrc, /grok --resume/);

  const chatSrc = fs.readFileSync(path.join(srcDir, 'composables/useChatSession.mjs'), 'utf8');
  assert.match(chatSrc, /grok:'Grok'/);
  assert.match(chatSrc, /'grok'/);
});
