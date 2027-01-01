import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  shouldRouteCommandToRemoteHome,
} from '../src/home-mode.mjs';

const APP_ROOT = path.resolve(import.meta.dirname, '..');

test('ActionCard.vue renders offload_result cards, inline video preview, blob lifecycle, and CSS variables', () => {
  const sfc = fs.readFileSync(path.join(APP_ROOT, 'src/components/ActionCard.vue'), 'utf8');
  assert.match(sfc, /kind\.value !== 'orchestration_review' && kind\.value !== 'offload_result'/);
  assert.match(sfc, /art\.kind === 'video'/);
  assert.match(sfc, /<video[\s\S]*controls[\s\S]*playsinline/);
  assert.match(sfc, /cardOrchLoadVideo/);
  assert.match(sfc, /cardOffloadArtifactsTitle/);
  assert.match(sfc, /cardOrchPreviewUnavailable/);
  assert.match(sfc, /previewGeneration/);
  assert.match(sfc, /URL\.revokeObjectURL/);
  assert.match(sfc, /\.orch-artifact-video\s*\{[\s\S]*var\(--bg-tertiary\)/);
  assert.doesNotMatch(sfc, /\.orch-artifact-video\s*\{[^}]*#[0-9a-fA-F]{3,6}/);
});

test('Remote Home routing accepts all new offload, cluster status, and orchestration commands', () => {
  for (const cmd of [
    'app_cluster_compute_status',
    'app_node_project_status',
    'app_offload_run',
    'app_offload_list',
    'app_offload_get',
    'app_offload_media',
    'app_orchestration_list',
  ]) {
    assert.equal(
      shouldRouteCommandToRemoteHome(cmd),
      true,
      `expected ${cmd} to route to Remote Home`,
    );
  }
});

test('useJarvisHome.mjs, kernel-bridge.mjs, and tauri.conf.json expose offload RPCs and media CSP', () => {
  const bridge = fs.readFileSync(path.join(APP_ROOT, 'src/kernel-bridge.mjs'), 'utf8');
  for (const method of [
    'clusterComputeStatus:',
    'nodeProjectStatus:',
    'offloadRun:',
    'offloadList:',
    'offloadGet:',
    'offloadMedia:',
  ]) {
    assert.ok(bridge.includes(method), `kernel-bridge.mjs missing ${method}`);
  }

  const jarvis = fs.readFileSync(path.join(APP_ROOT, 'src/composables/useJarvisHome.mjs'), 'utf8');
  assert.match(jarvis, /\/api\/offload\/media\//);
  assert.match(jarvis, /ctx\.kernelBridge[\s\S]{0,40}\.offloadMedia/);
  assert.match(jarvis, /data:video\//);

  const tauriConf = JSON.parse(
    fs.readFileSync(path.join(APP_ROOT, 'src-tauri/tauri.conf.json'), 'utf8'),
  );
  assert.match(tauriConf.app.security.csp, /media-src 'self' data: blob:/);
});

test('zh-CN and en-US locales define offload and video preview strings', () => {
  for (const locale of ['zh-CN.json', 'en-US.json']) {
    const json = JSON.parse(
      fs.readFileSync(path.join(APP_ROOT, 'src/locales', locale), 'utf8'),
    );
    assert.ok(json.cardOrchLoadVideo, `${locale} missing cardOrchLoadVideo`);
    assert.ok(json.cardOffloadArtifactsTitle, `${locale} missing cardOffloadArtifactsTitle`);
    assert.ok(json.cardOrchPreviewUnavailable, `${locale} missing cardOrchPreviewUnavailable`);
  }
});
