import { extractGdriveFileId } from './message-markdown.mjs';
import { artifactPath } from './artifact-path.mjs';

const MEDIA_EXTS = new Set(['png', 'jpg', 'jpeg', 'webp', 'gif', 'svg', 'mp4', 'mov', 'webm', 'mkv']);
const DOC_EXTS = new Set([
  'html', 'htm', 'pdf', 'docx', 'doc', 'xlsx', 'xls', 'csv', 'pptx', 'ppt',
  'md', 'txt', 'json', 'yaml', 'yml', 'idml', 'zip', 'tar', 'gz', 'tgz',
  'blend', 'glb', 'gltf', 'fbx', 'obj', 'dwg', 'dxf', 'skp', '3dm', 'apk',
]);
const CODE_EXTS = new Set(['js', 'mjs', 'ts', 'vue', 'py', 'rs', 'go', 'sh', 'ps1', 'css', 'sql']);

const MD_LINK_RE = /(!?)\[([^\]\n]*)\]\((?:<([^>\n]+)>|([^\s)]+))\)/g;
const BARE_GDRIVE_RE = /https?:\/\/drive(?:\.usercontent)?\.google\.com\/(?:file\/d\/[A-Za-z0-9_-]{10,128}(?:\/[^\s)<]*)?|(?:open|uc|download)\?[^\s)<]+)/g;

function getExt(pathOrName) {
  const clean = String(pathOrName || '').split(/[?#]/)[0];
  const base = clean.split('/').pop() || clean;
  const dot = base.lastIndexOf('.');
  if (dot <= 0 || dot === base.length - 1) return '';
  return base.slice(dot + 1).toLowerCase();
}

function isPlausibleFilePath(raw) {
  const s = String(raw || '').trim();
  if (!s || s.length > 320 || /[\r\n`]/.test(s) || /^[-*#]/.test(s)) return false;
  if (/^https?:\/\//i.test(s)) return false;
  const ext = getExt(s);
  if (!ext || (!MEDIA_EXTS.has(ext) && !DOC_EXTS.has(ext) && !CODE_EXTS.has(ext))) return false;
  if (/\s{2,}/.test(s) || /[。，！？；：]/.test(s)) return false;
  return true;
}

function baseName(raw) {
  const clean = String(raw || '').replace(/\\/g, '/').replace(/\/+$/, '');
  return clean.split('/').pop() || clean;
}

function categoryForExt(ext) {
  if (MEDIA_EXTS.has(ext)) return 'media';
  if (DOC_EXTS.has(ext)) return 'docs';
  return 'code';
}

export function extractSessionArtifacts(messages = []) {
  const byKey = new Map();
  const order = [];

  function upsert(item) {
    const prev = byKey.get(item.key);
    if (!prev) {
      byKey.set(item.key, { ...item, touches: 1 });
      order.push(item.key);
      return;
    }
    prev.touches += 1;
    if ((item.messageSequence || 0) >= (prev.messageSequence || 0)) {
      prev.messageSequence = item.messageSequence;
      prev.timestamp = item.timestamp || prev.timestamp;
      if (item.label && (!prev.label || prev.label.startsWith('Google Drive'))) {
        prev.label = item.label;
      }
    }
  }

  for (const m of messages) {
    if (!m || m.role === 'user') continue;
    const seq = m.sequence ?? null;
    const ts = m.created_at || m.createdAt || m.timestamp || null;
    const text = String(m.text || '');

    // 1. Markdown links (Google Drive or local files)
    for (const match of text.matchAll(MD_LINK_RE)) {
      const label = (match[2] || '').trim();
      const rawUrl = (match[3] || match[4] || '').trim();
      if (!rawUrl) continue;
      const gdriveId = extractGdriveFileId(rawUrl);
      if (gdriveId) {
        upsert({
          key: `gdrive:${gdriveId}`,
          kind: 'gdrive',
          category: 'gdrive',
          fileId: gdriveId,
          url: rawUrl,
          name: label && label !== rawUrl ? label : `Google Drive · ${gdriveId.slice(0, 8)}`,
          label: label && label !== rawUrl ? label : '',
          ext: getExt(label) || 'drive',
          messageSequence: seq,
          timestamp: ts,
        });
        continue;
      }
      const normalizedPath = artifactPath(rawUrl);
      if (isPlausibleFilePath(normalizedPath)) {
        const ext = getExt(normalizedPath);
        upsert({
          key: `file:${normalizedPath}`,
          kind: 'file',
          category: categoryForExt(ext),
          path: normalizedPath,
          name: baseName(normalizedPath),
          label: label && label !== rawUrl ? label : '',
          ext,
          messageSequence: seq,
          timestamp: ts,
        });
      }
    }

    // 2. Bare Google Drive URLs
    for (const match of text.matchAll(BARE_GDRIVE_RE)) {
      const rawUrl = match[0].replace(/[.,;!?，。；！？]+$/, '');
      const gdriveId = extractGdriveFileId(rawUrl);
      if (!gdriveId) continue;
      upsert({
        key: `gdrive:${gdriveId}`,
        kind: 'gdrive',
        category: 'gdrive',
        fileId: gdriveId,
        url: rawUrl,
        name: `Google Drive · ${gdriveId.slice(0, 8)}`,
        label: '',
        ext: 'drive',
        messageSequence: seq,
        timestamp: ts,
      });
    }

    // 3. Explicit file_references from session history
    if (Array.isArray(m.file_references)) {
      for (const rawPath of m.file_references) {
        const normalizedPath = artifactPath(rawPath);
        if (!isPlausibleFilePath(normalizedPath)) continue;
        const ext = getExt(normalizedPath);
        upsert({
          key: `file:${normalizedPath}`,
          kind: 'file',
          category: categoryForExt(ext),
          path: normalizedPath,
          name: baseName(normalizedPath),
          label: '',
          ext,
          messageSequence: seq,
          timestamp: ts,
        });
      }
    }
  }

  return order
    .map(k => byKey.get(k))
    .filter(Boolean)
    .sort((a, b) => (b.messageSequence || 0) - (a.messageSequence || 0));
}
