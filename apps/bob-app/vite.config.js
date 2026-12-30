import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { execSync } from 'node:child_process';

const scope = createHash('sha256').update(process.cwd()).digest('hex').slice(0, 16);

let appVersion = '1.0.2';
try {
  const pkg = JSON.parse(readFileSync(new URL('./package.json', import.meta.url), 'utf8'));
  if (pkg?.version) appVersion = String(pkg.version);
} catch {}

let gitSha = '';
try {
  gitSha = String(execSync('git rev-parse --short HEAD', { stdio: ['ignore', 'pipe', 'ignore'] }) || '').trim();
} catch {}

export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  define: {
    __BOB_APP_VERSION__: JSON.stringify(appVersion),
    __BOB_GIT_SHA__: JSON.stringify(gitSha),
  },
  cacheDir: process.env.BOB_VITE_CACHE_DIR || join(tmpdir(), 'bob-app-vite-cache', scope),
  server: { strictPort: true },
  build: { outDir: process.env.BOB_FRONTEND_DIST || 'dist', emptyOutDir: true },
});
