export const MAX_QUEUED_MESSAGES = 10;

function normalizeQueuedItems(rawList) {
  if (!Array.isArray(rawList)) return [];
  return rawList
    .filter(item => item && typeof item === 'object')
    .map(item => ({
      id: String(item.id || `q_${Date.now()}`),
      text: String(item.text || ''),
      attachments: Array.isArray(item.attachments) ? item.attachments : [],
      createdAt: Number(item.createdAt) || Date.now(),
    }))
    .filter(item => item.text.trim() || item.attachments.length > 0);
}

export function loadQueueState(key, storage = null) {
  if (!key) return { items: [], paused: false };
  const store = storage || (typeof localStorage !== 'undefined' ? localStorage : null);
  if (!store || typeof store.getItem !== 'function') return { items: [], paused: false };
  try {
    const raw = store.getItem(key);
    if (!raw) return { items: [], paused: false };
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      return { items: normalizeQueuedItems(parsed), paused: false };
    }
    if (parsed && typeof parsed === 'object') {
      const items = normalizeQueuedItems(parsed.items);
      return {
        items,
        paused: Boolean(parsed.paused) && items.length > 0,
      };
    }
    return { items: [], paused: false };
  } catch {
    return { items: [], paused: false };
  }
}

export function saveQueueState(key, state, storage = null) {
  if (!key) return;
  const store = storage || (typeof localStorage !== 'undefined' ? localStorage : null);
  if (!store) return;
  try {
    const clean = Array.isArray(state?.items) ? state.items.slice(0, MAX_QUEUED_MESSAGES) : [];
    const paused = Boolean(state?.paused) && clean.length > 0;
    if (clean.length === 0) {
      if (typeof store.removeItem === 'function') store.removeItem(key);
      else if (typeof store.setItem === 'function') store.setItem(key, '');
      return;
    }
    if (typeof store.setItem === 'function') {
      const payload = paused ? { items: clean, paused: true } : clean;
      store.setItem(key, JSON.stringify(payload));
    }
  } catch {}
}

export function loadQueuedMessages(key, storage = null) {
  return loadQueueState(key, storage).items;
}

export function saveQueuedMessages(key, list, storage = null) {
  saveQueueState(key, { items: Array.isArray(list) ? list : [], paused: false }, storage);
}

export function enqueueQueuedMessage(list, item, max = MAX_QUEUED_MESSAGES) {
  const prev = Array.isArray(list) ? list : [];
  if (prev.length >= max) {
    throw new Error('QUEUE_LIMIT_REACHED');
  }
  const text = String(item?.text || '').trim();
  const attachments = Array.isArray(item?.attachments) ? item.attachments : [];
  if (!text && attachments.length === 0) return prev;
  const id = String(
    item?.id ||
      (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
        ? crypto.randomUUID()
        : `q_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`),
  );
  return [
    ...prev,
    {
      id,
      text,
      attachments,
      createdAt: Number(item?.createdAt) || Date.now(),
    },
  ];
}

export function removeQueuedMessage(list, id) {
  const prev = Array.isArray(list) ? list : [];
  if (!id) return prev;
  return prev.filter(item => item?.id !== id);
}

export function insertQueuedMessageAt(list, item, index = 0, max = MAX_QUEUED_MESSAGES) {
  const prev = Array.isArray(list) ? list : [];
  if (!item || typeof item !== 'object') return [...prev];
  const text = String(item.text || '').trim();
  const attachments = Array.isArray(item.attachments) ? item.attachments : [];
  if (!text && attachments.length === 0) return [...prev];
  const id = String(item.id || `q_${Date.now()}`);
  const withoutDup = prev.filter(entry => entry?.id !== id);
  const clampedIdx = Math.max(0, Math.min(Number.isFinite(index) ? index : 0, withoutDup.length));
  const cleanItem = {
    id,
    text,
    attachments,
    createdAt: Number(item.createdAt) || Date.now(),
  };
  return [
    ...withoutDup.slice(0, clampedIdx),
    cleanItem,
    ...withoutDup.slice(clampedIdx),
  ].slice(0, max);
}

export function prependQueuedMessages(currentList, failedItems, max = MAX_QUEUED_MESSAGES) {
  const current = Array.isArray(currentList) ? currentList : [];
  const failed = Array.isArray(failedItems) ? failedItems : [];
  const seen = new Set();
  const out = [];
  for (const raw of [...failed, ...current]) {
    if (!raw || typeof raw !== 'object') continue;
    const text = String(raw.text || '').trim();
    const attachments = Array.isArray(raw.attachments) ? raw.attachments : [];
    if (!text && attachments.length === 0) continue;
    const id = String(raw.id || `q_${Date.now()}`);
    if (seen.has(id)) continue;
    seen.add(id);
    out.push({
      id,
      text,
      attachments,
      createdAt: Number(raw.createdAt) || Date.now(),
    });
    if (out.length >= max) break;
  }
  return out;
}

export function takeQueuedMessage(list, id) {
  const prev = Array.isArray(list) ? list : [];
  if (!id) return { item: null, rest: [...prev] };
  const idx = prev.findIndex(item => item?.id === id);
  if (idx < 0) return { item: null, rest: [...prev] };
  return {
    item: prev[idx],
    rest: [...prev.slice(0, idx), ...prev.slice(idx + 1)],
  };
}

export function updateQueuedMessage(list, id, nextText) {
  const prev = Array.isArray(list) ? list : [];
  if (!id) return [...prev];
  const trimmed = String(nextText ?? '').trim();
  const out = [];
  for (const item of prev) {
    if (item?.id !== id) {
      out.push(item);
      continue;
    }
    const attachments = Array.isArray(item.attachments) ? item.attachments : [];
    if (!trimmed && attachments.length === 0) {
      continue;
    }
    out.push({
      ...item,
      text: trimmed,
    });
  }
  return out;
}

export function buildSteerContinuationPrompt(
  selectedText,
  { priorPrompt = '', isChinese = true } = {},
) {
  const cleanSelected = String(selectedText ?? '').trim();
  if (!cleanSelected) return '';
  const cleanPrior = String(priorPrompt ?? '')
    .replace(/\s+/g, ' ')
    .trim();
  const clippedPrior =
    cleanPrior.length > 160 ? `${cleanPrior.slice(0, 159)}…` : cleanPrior;

  if (isChinese) {
    const header = clippedPrior
      ? `[中断并续接] 我刚中断了上一轮执行（原请求：「${clippedPrior}」），请基于当前上下文改为按以下新指令继续处理：`
      : '[中断并续接] 我刚中断了上一轮执行，请基于当前上下文按以下新指令继续处理：';
    return `${header}\n\n${cleanSelected}`;
  }

  const header = clippedPrior
    ? `[Interrupt & Continue] I just stopped the previous turn (earlier request: "${clippedPrior}"). Please continue with context using this updated instruction instead:`
    : '[Interrupt & Continue] I just stopped the previous turn. Please continue with context using this updated instruction instead:';
  return `${header}\n\n${cleanSelected}`;
}

export function coalesceQueuedMessages(list) {
  const items = Array.isArray(list) ? list : [];
  const text = items
    .map(item => String(item?.text || '').trim())
    .filter(Boolean)
    .join('\n\n');
  const attachments = items.flatMap(item =>
    Array.isArray(item?.attachments) ? item.attachments : [],
  );
  return {
    text,
    attachments,
    count: items.length,
  };
}

export function queuePreviewText(list, maxLen = 96) {
  const items = Array.isArray(list) ? list : [];
  const first = items.map(item => String(item?.text || '').trim()).find(Boolean) || '';
  const combined =
    items.length <= 1
      ? first
      : items
          .map(item => String(item?.text || '').trim())
          .filter(Boolean)
          .join(' / ');
  const singleLine = (combined || first).replace(/\s+/g, ' ').trim();
  if (!singleLine) {
    const fileCount = items.reduce(
      (n, item) => n + (Array.isArray(item?.attachments) ? item.attachments.length : 0),
      0,
    );
    return fileCount > 0 ? `[${fileCount}]` : '';
  }
  return singleLine.length > maxLen ? `${singleLine.slice(0, maxLen - 1)}…` : singleLine;
}
