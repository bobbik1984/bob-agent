import assert from 'node:assert/strict';
import test from 'node:test';
import { switchToRemoteHome } from '../src/home-mode.mjs';
import { useModelHub } from '../src/composables/useModelHub.mjs';

function createMemoryStorage() {
  const map = new Map();
  return {
    getItem: k => (map.has(k) ? map.get(k) : null),
    setItem: (k, v) => map.set(k, String(v)),
    removeItem: k => map.delete(k),
  };
}

test('loadModelHub prefers authoritative remote bob-online registry over stale local cache without wiping remoteNodes', async () => {
  const prevStorage = globalThis.localStorage;
  globalThis.localStorage = createMemoryStorage();
  try {
    switchToRemoteHome({
      origin: 'https://bob-online.example.com',
      label: 'bob-online',
      nodeId: 'vps2',
    });

    const staleLocal = {
      registry: {
        providers: [
          { id: 'gemini', name: 'Google Gemini', models: [{ id: 'models/gemini-2.5-flash', name: 'Old 2.5', visible: true }] },
        ],
      },
      state: {
        active_roles: { main: { provider_id: 'gemini', model_id: 'models/gemini-2.5-flash' }, flash: null },
        remote_nodes: [{ id: 'vps3', name: 'VPS3', enabled: true }],
      },
    };
    const authRemote = {
      registry: {
        providers: [
          {
            id: 'gemini',
            name: 'Google Gemini',
            models: [
              { id: 'gemini-4-carbon', name: 'Gemini 4 Carbon', visible: true },
              { id: 'gemini-4-neon', name: 'Gemini 4 Neon', visible: true },
              { id: 'gemini-4-hydrogen', name: 'Gemini 4 Hydrogen', visible: true },
            ],
          },
        ],
      },
      state: {
        active_roles: { main: { provider_id: 'gemini', model_id: 'gemini-4-carbon' }, flash: { provider_id: 'gemini', model_id: 'gemini-4-hydrogen' } },
      },
    };

    const appliedRegistries = [];
    const ctx = {
      t: k => k,
      available: true,
      getProviderLogo: () => '',
      modelHub: null,
      activeDrawer: { value: 'chat' },
      kernelBridge: {
        modelHubGet: async () => staleLocal,
        modelHubRemoteSnapshot: async () => authRemote,
        modelsDiscover: async () => authRemote,
      },
    };

    const hubApi = useModelHub(ctx);
    // Skip auto-discover network side-effect during loadModelHub by seeding timestamp
    globalThis.localStorage.setItem('bob-models-last-discover-at-v2', String(Date.now()));
    await hubApi.loadModelHub();
    appliedRegistries.push(hubApi.modelHub.value.registry.providers[0].models.map(m => m.id));

    assert.deepEqual(appliedRegistries[0], ['gemini-4-carbon', 'gemini-4-neon', 'gemini-4-hydrogen']);
    assert.equal(hubApi.modelHub.value.state.active_roles.main.model_id, 'gemini-4-carbon');
    assert.equal(hubApi.modelHub.value.state.remote_nodes.length, 1);
    assert.equal(hubApi.modelHub.value.state.remote_nodes[0].id, 'vps3');
  } finally {
    globalThis.localStorage = prevStorage;
  }
});

test('loadModelHub({ skipAutoDiscover: true }) never triggers modelsDiscover even when discover TTL is missing', async () => {
  const prevStorage = globalThis.localStorage;
  globalThis.localStorage = createMemoryStorage();
  try {
    let discoverCalls = 0;
    const ctx = {
      t: k => k,
      available: true,
      getProviderLogo: () => '',
      modelHub: null,
      activeDrawer: { value: 'chat' },
      kernelBridge: {
        modelHubGet: async () => ({
          registry: {
            providers: [
              { id: 'gemini', name: 'Google Gemini', models: [{ id: 'gemini-4-neon', name: 'Gemini 4 Neon', visible: true }] },
            ],
          },
          state: { active_roles: { main: { provider_id: 'gemini', model_id: 'gemini-4-neon' }, flash: null }, remote_nodes: [] },
        }),
        modelsDiscover: async () => {
          discoverCalls += 1;
          return null;
        },
      },
    };
    const hubApi = useModelHub(ctx);
    await hubApi.loadModelHub({ skipAutoDiscover: true });
    assert.equal(discoverCalls, 0);
  } finally {
    globalThis.localStorage = prevStorage;
  }
});

test('discoverLatestModels reports newly discovered models and offline guidance clearly', async () => {
  const prevStorage = globalThis.localStorage;
  globalThis.localStorage = createMemoryStorage();
  try {
    let discoverPayload = {
      registry: {
        providers: [
          {
            id: 'gemini',
            name: 'Google Gemini',
            models: [
              { id: 'gemini-4-neon', name: 'Gemini 4 Neon', visible: true },
              { id: 'gemini-helium', name: 'gemini-helium', visible: true, discovered: true },
            ],
          },
        ],
      },
      configured_keys: { gemini: true },
      catalogSyncEnabled: false,
    };
    const ctx = {
      t: (k, vars) => (vars ? `${k}:${JSON.stringify(vars)}` : k),
      available: true,
      getProviderLogo: () => '',
      modelHub: null,
      activeDrawer: { value: 'chat' },
      kernelBridge: {
        modelHubGet: async () => ({
          registry: {
            providers: [
              { id: 'gemini', name: 'Google Gemini', models: [{ id: 'gemini-4-neon', name: 'Gemini 4 Neon', visible: true }] },
            ],
          },
          configured_keys: { gemini: true },
          catalogSyncEnabled: false,
        }),
        modelsDiscover: async () => discoverPayload,
      },
    };
    const hubApi = useModelHub(ctx);
    await hubApi.loadModelHub({ skipAutoDiscover: true });

    // 1. Discovers new versionless model
    await hubApi.discoverLatestModels(null);
    assert.equal(hubApi.discoverFeedbackTone.value, 'success');
    assert.match(hubApi.discoverFeedback.value, /discoverReceiptFound.*gemini-helium/);

    // 2. Subsequent click with no new models reports up-to-date probed count
    await hubApi.discoverLatestModels(null);
    assert.equal(hubApi.discoverFeedbackTone.value, 'info');
    assert.match(hubApi.discoverFeedback.value, /discoverReceiptUpToDateProbed.*"count":1/);

    // 3. Offline with zero configured keys gives actionable guidance
    discoverPayload = {
      ...discoverPayload,
      configured_keys: { gemini: false },
      catalogSyncEnabled: false,
    };
    await hubApi.discoverLatestModels(null);
    assert.equal(hubApi.discoverFeedbackTone.value, 'warn');
    assert.equal(hubApi.discoverFeedback.value, 'discoverReceiptNeedKeyOrCatalog');
  } finally {
    globalThis.localStorage = prevStorage;
  }
});
