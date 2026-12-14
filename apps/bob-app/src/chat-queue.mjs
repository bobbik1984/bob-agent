export const MAX_QUEUED_MESSAGES = 10;

export function loadQueuedMessages(key, storage = null) {
  if (!key) return [];
  const store = storage || (typeof localStorage !== 'undefined' ? localStorage : null);
  if (!store || typeof store.getItem !== 'function') return [];
  try {
    const raw = store.getItem(key);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(item => item && typeof item === 'object')
      .map(item => ({
        id: String(item.id || `q_${Date.now()}`),
        text: String(item.text || ''),
        attachments: Array.isArray(item.attachments) ? item.attachments : [],
        createdAt: Number(item.createdAt) || Date.now(),
      }))
      .filter(item => item.text.trim() || item.attachments.length > 0);
  } catch {
    return [];
  }
}

export function saveQueuedMessages(key, list, storage = null) {
  if (!key) return;
  const store = storage || (typeof localStorage !== 'undefined' ? localStorage : null);
  if (!store) return;
  try {
    const clean = Array.isArray(list) ? list : [];
    if (clean.length === 0) {
      if (typeof store.removeItem === 'function') store.removeItem(key);
      else if (typeof store.setItem === 'function') store.setItem(key, '');
      return;
    }
    if (typeof store.setItem === 'function') {
      store.setItem(key, JSON.stringify(clean.slice(0, MAX_QUEUED_MESSAGES)));
    }
  } catch {}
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
