export const STARRED_MODELS_STORAGE_KEY = 'bob.starredModels.v1';

const IMAGE_EXT_RE = /\.(?:png|jpe?g|webp|gif|bmp|avif|svg)(?:[?#].*)?$/i;

/**
 * Decide whether a plain user chat bubble should collapse behind a "Show more" toggle.
 * Keeps long pasted briefs/specs compact on both mobile and desktop screens.
 */
export function shouldCollapseUserMessage(content, { maxLines = 4, maxChars = 260 } = {}) {
  const text = String(content || '').trim();
  if (!text) return false;
  const lines = text.split(/\r?\n/);
  if (lines.length > maxLines) return true;
  if (text.length > maxChars) return true;
  return false;
}

/**
 * Format elapsed seconds as compact m:ss (e.g. 0:24, 2:05) for the slim live status bar.
 */
export function formatElapsedTimer(totalSeconds) {
  const safe = Math.max(0, Math.floor(Number(totalSeconds) || 0));
  const mins = Math.floor(safe / 60);
  const secs = String(safe % 60).padStart(2, '0');
  return `${mins}:${secs}`;
}

/**
 * Canonical storage key for a starred (provider, model) pair.
 */
export function starredModelKey(providerId, modelId) {
  const p = String(providerId || '').trim();
  const m = String(modelId || '').trim();
  if (!p || !m) return '';
  return `${p}::${m}`;
}

export function loadStarredModels(storage = globalThis?.localStorage) {
  try {
    const raw = storage?.getItem?.(STARRED_MODELS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return [...new Set(parsed.map(x => String(x || '').trim()).filter(Boolean))];
  } catch {
    return [];
  }
}

export function saveStarredModels(keys, storage = globalThis?.localStorage) {
  const clean = [...new Set((keys || []).map(x => String(x || '').trim()).filter(Boolean))];
  try {
    storage?.setItem?.(STARRED_MODELS_STORAGE_KEY, JSON.stringify(clean));
  } catch {}
  return clean;
}

export function toggleStarredModel(keys, providerId, modelId) {
  const target = starredModelKey(providerId, modelId);
  if (!target) return Array.isArray(keys) ? [...keys] : [];
  const next = new Set((keys || []).map(x => String(x || '').trim()).filter(Boolean));
  if (next.has(target)) {
    next.delete(target);
  } else {
    next.add(target);
  }
  return [...next];
}

/**
 * Stable sort placing starred models ahead of non-starred models while keeping original order inside each tier.
 */
export function sortModelsWithStarred(models, providerId, starredList) {
  if (!Array.isArray(models) || models.length <= 1) return Array.isArray(models) ? [...models] : [];
  const starredSet = starredList instanceof Set ? starredList : new Set(starredList || []);
  if (starredSet.size === 0) return [...models];
  return models
    .map((model, idx) => ({
      model,
      idx,
      starred: starredSet.has(starredModelKey(providerId, model?.id)),
    }))
    .sort((a, b) => {
      if (a.starred !== b.starred) return a.starred ? -1 : 1;
      return a.idx - b.idx;
    })
    .map(entry => entry.model);
}

/**
 * Determine whether a URL/label looks like an image attachment suitable for Photo Stack / Lightbox.
 */
export function isImageMediaReference(url, label = '') {
  return IMAGE_EXT_RE.test(String(url || '')) || IMAGE_EXT_RE.test(String(label || ''));
}

export function shouldUsePhotoStack(items) {
  return Array.isArray(items) && items.length >= 2;
}

/**
 * Return a safe shareable URL suitable for clipboard copy, stripping/rejecting any
 * URL carrying authentication query parameters (such as relay ?token=...).
 */
export function sanitizeShareableMediaUrl(rawUrl) {
  const text = String(rawUrl || '').trim();
  if (!text) return '';
  try {
    const parsed = new URL(text);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return '';
    if (parsed.searchParams.has('token') || parsed.searchParams.has('access_token') || parsed.searchParams.has('auth')) {
      return '';
    }
    if (/\/api\/gdrive\/(?:stream|thumb)\b/i.test(parsed.pathname)) {
      return '';
    }
    return parsed.toString();
  } catch {
    return '';
  }
}

/**
 * Append a compare prompt to an existing composer draft without overwriting unsent text.
 */
export function appendComparePrompt(existingDraft, promptText) {
  const prev = String(existingDraft || '');
  const add = String(promptText || '').trim();
  if (!add) return prev;
  if (!prev.trim()) return add;
  const sep = prev.endsWith('\n') ? '' : '\n';
  return `${prev}${sep}${add}`;
}

function pad2(n) {
  return String(n).padStart(2, '0');
}

function formatLocalDate(d) {
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
}

function formatLocalDateTime(d) {
  return `${formatLocalDate(d)}T${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function parseLocalDateTime(value) {
  const m = /^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2}))?/.exec(String(value || '').trim());
  if (!m) return null;
  const dt = new Date(
    Number(m[1]),
    Number(m[2]) - 1,
    Number(m[3]),
    m[4] !== undefined ? Number(m[4]) : 9,
    m[5] !== undefined ? Number(m[5]) : 0,
    0,
    0,
  );
  return Number.isNaN(dt.getTime()) ? null : dt;
}

/**
 * Compute consistent date/time fields when clicking a quick-date pill in ScheduleView.
 * - 'week' always stays within the current calendar week (Mon..Sun).
 * - For events, preserves existing time-of-day and duration, shifting start & end together.
 */
export function computeQuickSchedulePatch({ kind = 'todo', preset = 'today', dueDate = '', deadline = '', now = new Date() } = {}) {
  if (preset === 'none') {
    return {
      dueDate: '',
      deadline: '',
      startDateOnly: kind === 'todo',
      dueDateOnly: kind === 'todo',
    };
  }

  const base = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 0, 0, 0, 0);
  const targetDay = new Date(base);
  if (preset === 'tomorrow') {
    targetDay.setDate(targetDay.getDate() + 1);
  } else if (preset === 'week') {
    // Current week (Monday=1..Sunday=0): Mon-Thu -> this Friday; Fri-Sat -> this Sunday; Sun -> today.
    const dow = base.getDay();
    if (dow >= 1 && dow <= 4) {
      targetDay.setDate(targetDay.getDate() + (5 - dow));
    } else if (dow === 5 || dow === 6) {
      targetDay.setDate(targetDay.getDate() + (7 - dow));
    }
  }

  if (kind === 'todo') {
    return {
      dueDate,
      deadline: formatLocalDate(targetDay),
      dueDateOnly: true,
    };
  }

  // Event: always timed (startDateOnly=false, dueDateOnly=false).
  // Shift an existing valid end time by the same duration, or leave optional end empty for new events.
  const prevStart = parseLocalDateTime(dueDate);
  const prevEnd = deadline ? parseLocalDateTime(deadline) : null;
  const hasPrevTime = Boolean(prevStart && /T\d{2}:\d{2}/.test(String(dueDate || '')));
  const nextStart = new Date(
    targetDay.getFullYear(),
    targetDay.getMonth(),
    targetDay.getDate(),
    hasPrevTime ? prevStart.getHours() : 9,
    hasPrevTime ? prevStart.getMinutes() : 0,
    0,
    0,
  );
  let nextDeadline = '';
  if (prevStart && prevEnd && prevEnd.getTime() > prevStart.getTime()) {
    const durationMs = prevEnd.getTime() - prevStart.getTime();
    nextDeadline = formatLocalDateTime(new Date(nextStart.getTime() + durationMs));
  }
  return {
    dueDate: formatLocalDateTime(nextStart),
    deadline: nextDeadline,
    startDateOnly: false,
    dueDateOnly: false,
  };
}

const VISUAL_FACET_RE = /(门头|设计|视觉|参考图|效果图|灯光|材质|立面|photo|image|design|facade|render|visual|3d|webp|png|jpg)/i;
const QUOTE_FACET_RE = /(报价|招商|免租|租金|合同|条款|条件|修订|版本|quote|lease|rent|contract|version|pricing)/i;

/**
 * Filter knowledge notes by WP-P1 quick facet chip ('all' | 'visual' | 'quote').
 */
export function filterKnowledgeNotesByFacet(notes, facet = 'all') {
  const list = Array.isArray(notes) ? notes : [];
  if (!facet || facet === 'all') return list;
  const rx = facet === 'visual' ? VISUAL_FACET_RE : facet === 'quote' ? QUOTE_FACET_RE : null;
  if (!rx) return list;
  return list.filter(note => {
    const haystack = [
      note?.title || '',
      note?.body_markdown || note?.body || '',
      Array.isArray(note?.tags) ? note.tags.join(' ') : '',
    ].join(' ');
    return rx.test(haystack);
  });
}

/**
 * Determine whether a touch gesture on the calendar grid is a deliberate
 * horizontal swipe to step forward (+1) or backward (-1) in dates.
 * Returns 1 (swipe left -> next period), -1 (swipe right -> previous period), or 0.
 */
export function resolveCalendarSwipeStep({
  dx = 0,
  dy = 0,
  durationMs = 400,
  viewportWidth = 0,
  minDistance = 48,
  flickDistance = 30,
  flickMaxMs = 260,
  flickVelocity = 0.32,
  axisRatio = 1.35,
} = {}) {
  const absX = Math.abs(Number(dx) || 0);
  const absY = Math.abs(Number(dy) || 0);
  const dt = Math.max(0, Number(durationMs) || 0);
  const vpW = Math.max(0, Number(viewportWidth) || 0);
  if (absX < flickDistance) return 0;
  if (absX < absY * axisRatio) return 0;
  const distanceThreshold = vpW > 0 ? Math.max(minDistance, Math.round(vpW * 0.24)) : minDistance;
  const velocityTriggered = vpW > 0 && absX >= flickDistance && absX / Math.max(1, dt) >= flickVelocity;
  const triggered = absX >= distanceThreshold || (absX >= flickDistance && dt <= flickMaxMs) || velocityTriggered;
  if (!triggered) return 0;
  return dx < 0 ? 1 : -1;
}

export const POCKET_ORB_STORAGE_KEY = 'bob.pocketOrb.v1';

/**
 * Clamp the floating Pocket Orb coordinates inside the safe touch area
 * (clearing Android system edge-back zones, topbar, and bottom navigation).
 */
export function clampPocketOrbPosition({
  x = 0,
  y = 0,
  viewportWidth = 390,
  viewportHeight = 844,
  orbSize = 48,
  margin = 14,
  topMin = 68,
  bottomReserve = 128,
} = {}) {
  const vw = Math.max(orbSize + margin * 2, Number(viewportWidth) || 390);
  const vh = Math.max(topMin + bottomReserve + orbSize, Number(viewportHeight) || 844);
  const minX = margin;
  const maxX = Math.max(minX, vw - orbSize - margin);
  const minY = topMin;
  const maxY = Math.max(minY, vh - orbSize - bottomReserve);
  return {
    x: Math.round(Math.max(minX, Math.min(maxX, Number(x) || minX))),
    y: Math.round(Math.max(minY, Math.min(maxY, Number(y) || minY))),
  };
}

/**
 * Resolve final left/right side docking and clamped Y coordinate after releasing the Pocket Orb.
 */
export function resolvePocketOrbDock({
  x = 0,
  y = 0,
  viewportWidth = 390,
  viewportHeight = 844,
  orbSize = 48,
  margin = 14,
  topMin = 68,
  bottomReserve = 128,
} = {}) {
  const clamped = clampPocketOrbPosition({
    x,
    y,
    viewportWidth,
    viewportHeight,
    orbSize,
    margin,
    topMin,
    bottomReserve,
  });
  const vw = Math.max(orbSize + margin * 2, Number(viewportWidth) || 390);
  return {
    isRight: clamped.x + orbSize / 2 >= vw / 2,
    y: clamped.y,
  };
}

export function loadPocketOrbPosition({
  storage = globalThis?.localStorage,
  viewportHeight = globalThis?.innerHeight || 844,
} = {}) {
  const defaultY = Math.round(Math.max(120, Math.min(viewportHeight - 176, viewportHeight * 0.66)));
  try {
    const raw = storage?.getItem?.(POCKET_ORB_STORAGE_KEY);
    if (!raw) return { isRight: true, y: defaultY };
    const parsed = JSON.parse(raw);
    const isRight = parsed?.isRight !== false;
    const rawY = Number(parsed?.y);
    const clamped = clampPocketOrbPosition({
      x: 14,
      y: Number.isFinite(rawY) ? rawY : defaultY,
      viewportHeight,
    });
    return { isRight, y: clamped.y };
  } catch {
    return { isRight: true, y: defaultY };
  }
}

export function savePocketOrbPosition(pos, storage = globalThis?.localStorage) {
  const clean = {
    isRight: pos?.isRight !== false,
    y: Math.round(Number(pos?.y) || 160),
  };
  try {
    storage?.setItem?.(POCKET_ORB_STORAGE_KEY, JSON.stringify(clean));
  } catch {}
  return clean;
}
