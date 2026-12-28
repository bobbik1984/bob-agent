#!/usr/bin/env node
/**
 * Build Windows Dual Editions from a compiled `bob-app.exe`:
 *   1. Portable ZIP: `dist-windows/Bob-Portable-<version>-x64.zip`
 *      (contains `Bob.exe`, `portable.flag`, `README-Portable.txt`)
 *   2. Branded Setup payload: `apps/bob-installer/src-tauri/payload.zip`
 *      (embedded into `Bob-Setup-<version>-x64.exe` via `include_bytes!`)
 *
 * Usage:
 *   node scripts/build-windows-packages.mjs [--prepare-only | --collect-installer]
 */
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const ROOT = path.resolve(__dirname, '..');

const appPkg = JSON.parse(
  fs.readFileSync(path.join(ROOT, 'apps', 'bob-app', 'package.json'), 'utf8'),
);
const VERSION = appPkg.version || '1.0.2';

const OUT_DIR = path.join(ROOT, 'dist-windows');
const resolveReleaseExe = (crateDir, exeName) => {
  const localPath = path.join(crateDir, 'target', 'release', exeName);
  if (fs.existsSync(localPath)) return localPath;
  if (process.env.CARGO_TARGET_DIR) {
    const envPath = path.join(process.env.CARGO_TARGET_DIR, 'release', exeName);
    if (fs.existsSync(envPath)) return envPath;
  }
  return localPath;
};
const APP_EXE = resolveReleaseExe(path.join(ROOT, 'apps', 'bob-app', 'src-tauri'), 'bob-app.exe');
const INSTALLER_EXE = resolveReleaseExe(path.join(ROOT, 'apps', 'bob-installer', 'src-tauri'), 'bob-installer.exe');
const PAYLOAD_ZIP = path.join(ROOT, 'apps', 'bob-installer', 'src-tauri', 'payload.zip');
const PORTABLE_ZIP = path.join(OUT_DIR, `Bob-Portable-${VERSION}-x64.zip`);
const SETUP_EXE = path.join(OUT_DIR, `Bob-Setup-${VERSION}-x64.exe`);

function zipDirectory(sourceDir, destinationZip) {
  fs.mkdirSync(path.dirname(destinationZip), { recursive: true });
  if (fs.existsSync(destinationZip)) fs.rmSync(destinationZip, { force: true });
  const psScript = [
    'Add-Type -AssemblyName System.IO.Compression.FileSystem',
    `[System.IO.Compression.ZipFile]::CreateFromDirectory('${sourceDir.replace(/'/g, "''")}', '${destinationZip.replace(/'/g, "''")}', [System.IO.Compression.CompressionLevel]::Optimal, $false)`,
  ].join('; ');
  execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', psScript], {
    stdio: 'inherit',
  });
}

const mode = process.argv[2] || '--prepare-only';

if (mode === '--prepare-only') {
  if (!fs.existsSync(APP_EXE)) {
    console.error(`Missing compiled desktop binary: ${APP_EXE}`);
    process.exit(1);
  }
  fs.mkdirSync(OUT_DIR, { recursive: true });

  // 1. Build Portable ZIP (Bob.exe + portable.flag + README-Portable.txt)
  const portableStage = path.join(OUT_DIR, '_stage_portable');
  fs.rmSync(portableStage, { recursive: true, force: true });
  fs.mkdirSync(portableStage, { recursive: true });
  fs.copyFileSync(APP_EXE, path.join(portableStage, 'Bob.exe'));
  fs.writeFileSync(
    path.join(portableStage, 'portable.flag'),
    'Bob Portable Mode: SQLite, vault, and WebView2 data stay inside ./bob-data.\n',
    'utf8',
  );
  fs.writeFileSync(
    path.join(portableStage, 'README-Portable.txt'),
    [
      `Bob Agent v${VERSION} — Windows 绿色免安装版 (Portable)`,
      '',
      '使用方式：',
      '1. 解压到任意文件夹，直接双击 Bob.exe 即可运行（无需安装、不写注册表）。',
      '2. 只要保留同级目录的 portable.flag，所有对话、待办、票夹、密钥库与 WebView2 缓存都会保存在同级 ./bob-data/ 文件夹中。',
      '3. 需要备份或换电脑时，直接复制整个文件夹即可；删除文件夹即零残留卸载。',
      '',
    ].join('\r\n'),
    'utf8',
  );
  zipDirectory(portableStage, PORTABLE_ZIP);
  fs.rmSync(portableStage, { recursive: true, force: true });
  console.log(`Built portable package: ${PORTABLE_ZIP} (${(fs.statSync(PORTABLE_ZIP).size / 1048576).toFixed(2)} MB)`);

  // 2. Build embedded installer payload.zip (Bob.exe)
  const payloadStage = path.join(OUT_DIR, '_stage_payload');
  fs.rmSync(payloadStage, { recursive: true, force: true });
  fs.mkdirSync(payloadStage, { recursive: true });
  fs.copyFileSync(APP_EXE, path.join(payloadStage, 'Bob.exe'));
  zipDirectory(payloadStage, PAYLOAD_ZIP);
  fs.rmSync(payloadStage, { recursive: true, force: true });
  console.log(`Built installer payload: ${PAYLOAD_ZIP} (${(fs.statSync(PAYLOAD_ZIP).size / 1048576).toFixed(2)} MB)`);
} else if (mode === '--collect-installer') {
  if (!fs.existsSync(INSTALLER_EXE)) {
    console.error(`Missing compiled installer binary: ${INSTALLER_EXE}`);
    process.exit(1);
  }
  fs.mkdirSync(OUT_DIR, { recursive: true });
  fs.copyFileSync(INSTALLER_EXE, SETUP_EXE);
  console.log(`Collected branded installer: ${SETUP_EXE} (${(fs.statSync(SETUP_EXE).size / 1048576).toFixed(2)} MB)`);
} else {
  console.error(`Unknown mode: ${mode}`);
  process.exit(1);
}
