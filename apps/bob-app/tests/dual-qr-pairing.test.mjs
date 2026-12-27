import test from 'node:test';
import assert from 'node:assert/strict';
import { extractPairingCode, parseOnboardingHash } from '../src/qr-image-decoder.mjs';
import {
  BOB_PREFILL_PAIR_KEY,
  BOB_PREFILL_SETUP_KEY,
  consumeOnboardingHashFromLocation,
  consumeStoredOnboardingPrefill,
} from '../src/http-bridge.mjs';

test('extractPairingCode accepts both legacy bob://pair and dual web https://.../#pair URLs', () => {
  const legacy = 'Scan: bob://pair?u=https%3A%2F%2Fbob.example.com&p=qr1&c=code123';
  assert.equal(
    extractPairingCode(legacy),
    'bob://pair?u=https%3A%2F%2Fbob.example.com&p=qr1&c=code123',
  );

  const webDual = 'Open https://demo.trycloudflare.com/#pair=p=qr_boot_1&c=AbCd1234&r=web_host now';
  assert.equal(
    extractPairingCode(webDual),
    'https://demo.trycloudflare.com/#pair=p=qr_boot_1&c=AbCd1234&r=web_host',
  );

  assert.equal(extractPairingCode('https://example.com/no-pair'), null);
});

test('parseOnboardingHash and consumeOnboardingHashFromLocation stash & scrub sensitive fragments', () => {
  assert.deepEqual(parseOnboardingHash('#setup=654321'), {
    setupCode: '654321',
    pairUri: '',
  });
  assert.deepEqual(parseOnboardingHash('#pair=p=qr1&c=abc'), {
    setupCode: '',
    pairUri: '#pair=p=qr1&c=abc',
  });

  const stored = new Map();
  let replacedUrl = null;
  const fakeWin = {
    location: {
      origin: 'https://demo.trycloudflare.com',
      pathname: '/',
      search: '',
      hash: '#setup=123456',
    },
    sessionStorage: {
      setItem: (k, v) => stored.set(k, v),
      getItem: k => stored.get(k) ?? null,
      removeItem: k => stored.delete(k),
    },
    history: {
      replaceState: (_state, _title, url) => {
        replacedUrl = url;
      },
    },
  };

  const res1 = consumeOnboardingHashFromLocation(fakeWin);
  assert.equal(res1.setupCode, '123456');
  assert.equal(stored.get(BOB_PREFILL_SETUP_KEY), '123456');
  assert.equal(replacedUrl, '/');

  fakeWin.location.hash = '#pair=p=qr2&c=xyz';
  const res2 = consumeOnboardingHashFromLocation(fakeWin);
  assert.equal(res2.pairUri, 'https://demo.trycloudflare.com/#pair=p=qr2&c=xyz');
  assert.equal(
    stored.get(BOB_PREFILL_PAIR_KEY),
    'https://demo.trycloudflare.com/#pair=p=qr2&c=xyz',
  );

  const consumed = consumeStoredOnboardingPrefill(fakeWin);
  assert.equal(consumed.setupCode, '123456');
  assert.equal(consumed.pairUri, 'https://demo.trycloudflare.com/#pair=p=qr2&c=xyz');
  assert.equal(stored.get(BOB_PREFILL_SETUP_KEY), undefined);
  assert.equal(stored.get(BOB_PREFILL_PAIR_KEY), undefined);
});
