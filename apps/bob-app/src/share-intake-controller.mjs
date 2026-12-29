// Pure state & envelope controller for WP-P1.4 Android low-friction share intake.
// Enforces GENOME §07.4 / BOB-D-025 privacy boundaries: never auto-saves, never auto-uploads,
// and keeps `once` share handoffs purely in memory (never written to SQLite drafts).

export const SHARE_INTAKE_MAX_ITEMS = 10;
export const SHARE_INTAKE_MAX_FILE_BYTES = 25 * 1024 * 1024;
export const SHARE_INTAKE_MAX_TEXT_BYTES = 64 * 1024;
export const SHARE_DELEGATION_SAVED = 'saved';
export const SHARE_DELEGATION_ONCE = 'once';
export const SHARE_ITEM_KINDS = Object.freeze(['text', 'url', 'image', 'file']);
export const SHARE_INTAKE_WINDOW_EVENT = 'bob:share-intake-received';

export function sanitizeShareFilename(raw) {
  const noNul = String(raw ?? '').replace(/\u0000/g, '_');
  const parts = noNul.split(/[\\/]/);
  const tail = parts[parts.length - 1] || '';
  const cleaned = tail
    .replace(/[\u0000-\u001F\u007F<>:"/\\|?*]/g, '_')
    .trim()
    .replace(/^\.+|\.+$/g, '')
    .replace(/\.\./g, '_')
    .trim()
    .replace(/^\.+|\.+$/g, '');
  if (!cleaned || /^[_.\s]+$/.test(cleaned)) {
    return 'shared_item';
  }
  if (cleaned.length <= 120) {
    return cleaned;
  }
  const dot = cleaned.lastIndexOf('.');
  if (dot > 0 && cleaned.length - dot > 1 && cleaned.length - dot <= 16) {
    const ext = cleaned.slice(dot);
    return `${cleaned.slice(0, 120 - ext.length)}${ext}`;
  }
  return cleaned.slice(0, 120);
}

export function formatShareByteSize(bytes) {
  const num = Number(bytes);
  if (!Number.isFinite(num) || num <= 0) return '0 B';
  if (num < 1024) return `${Math.round(num)} B`;
  if (num < 1024 * 1024) return `${(num / 1024).toFixed(1)} KB`;
  return `${(num / (1024 * 1024)).toFixed(1)} MB`;
}

export function validateShareIntakePayload(raw) {
  if (!raw || typeof raw !== 'object') {
    throw new Error('SHARE_INTAKE_INVALID_BATCH');
  }
  const batchId = String(raw.batch_id ?? '').trim();
  if (
    !batchId ||
    batchId.length > 128 ||
    batchId.includes('\u0000') ||
    batchId.includes('/') ||
    batchId.includes('\\') ||
    batchId.includes('..')
  ) {
    throw new Error('SHARE_INTAKE_INVALID_BATCH');
  }
  if (!Array.isArray(raw.items) || raw.items.length === 0) {
    throw new Error('SHARE_INTAKE_EMPTY_BATCH');
  }
  if (raw.items.length > SHARE_INTAKE_MAX_ITEMS) {
    throw new Error('SHARE_INTAKE_TOO_MANY_ITEMS');
  }

  const items = raw.items.map((item, idx) => {
    if (!item || typeof item !== 'object') {
      throw new Error('SHARE_INTAKE_INVALID_ITEM');
    }
    const kind = String(item.kind ?? '').trim();
    if (!SHARE_ITEM_KINDS.includes(kind)) {
      throw new Error('SHARE_INTAKE_INVALID_KIND');
    }
    const sizeBytes = Number(item.size_bytes ?? 0);
    if (!Number.isFinite(sizeBytes) || sizeBytes < 0 || sizeBytes > SHARE_INTAKE_MAX_FILE_BYTES) {
      throw new Error('SHARE_INTAKE_FILE_TOO_LARGE');
    }
    const textContent =
      item.text_content === null || item.text_content === undefined
        ? null
        : String(item.text_content);
    if (textContent !== null) {
      if (textContent.includes('\u0000')) {
        throw new Error('SHARE_INTAKE_INVALID_TEXT');
      }
      if (new TextEncoder().encode(textContent).length > SHARE_INTAKE_MAX_TEXT_BYTES) {
        throw new Error('SHARE_INTAKE_TEXT_TOO_LARGE');
      }
    }
    const stagedPath =
      item.staged_path === null || item.staged_path === undefined
        ? null
        : String(item.staged_path);
    if (stagedPath !== null) {
      if (stagedPath.includes('\u0000') || /(^|[\\/])\.\.([\\/]|$)/.test(stagedPath)) {
        throw new Error('SHARE_INTAKE_INVALID_PATH');
      }
    }
    const mimeType =
      String(item.mime_type ?? '').trim() ||
      (kind === 'text' || kind === 'url' ? 'text/plain' : 'application/octet-stream');
    const itemId = String(item.item_id ?? '').trim() || `item-${idx + 1}`;
    return {
      item_id: itemId,
      kind,
      mime_type: mimeType,
      display_name: sanitizeShareFilename(item.display_name || itemId),
      text_content: textContent,
      staged_path: stagedPath,
      size_bytes: Math.floor(sizeBytes),
    };
  });

  return {
    batch_id: batchId,
    received_at_ms: Number(raw.received_at_ms) || 0,
    source_hint: String(raw.source_hint ?? '').trim() || 'android_share_sheet',
    items,
  };
}

export function buildSharePreviewSummary(payload) {
  if (!payload || !Array.isArray(payload.items) || payload.items.length === 0) {
    return null;
  }
  const items = payload.items.map(item => {
    const rawText = typeof item.text_content === 'string' ? item.text_content.trim() : '';
    const previewText = rawText.length > 140 ? `${rawText.slice(0, 140)}…` : rawText;
    return {
      item_id: item.item_id,
      kind: item.kind,
      mime_type: item.mime_type,
      display_name: item.display_name,
      preview_text: previewText,
      size_bytes: item.size_bytes,
      size_label: formatShareByteSize(item.size_bytes),
    };
  });
  const kinds = Array.from(new Set(items.map(i => i.kind)));
  return {
    batch_id: payload.batch_id,
    count: items.length,
    kinds,
    primaryItem: items[0],
    items,
  };
}

export function buildEphemeralShareDraft(payload, receipt = null) {
  const fromReceipt =
    typeof receipt?.ephemeral_prompt_text === 'string'
      ? receipt.ephemeral_prompt_text.trim()
      : '';
  if (fromReceipt) return fromReceipt;
  const items = Array.isArray(payload?.items) ? payload.items : [];
  return items
    .map(item => {
      const txt = typeof item.text_content === 'string' ? item.text_content.trim() : '';
      if (txt) return txt;
      return `[${item.display_name} · ${item.mime_type} · ${formatShareByteSize(item.size_bytes)}]`;
    })
    .filter(Boolean)
    .join('\n');
}

/**
 * Pure in-memory ephemeral buffer for "Just this once" (`once`) share handoffs.
 * Never persists to SQLite, localStorage, or conversation drafts; clears on send,
 * cancel, conversation switch, or session dispose.
 */
export function createEphemeralShareBuffer() {
  let current = null;
  return {
    get: () => current,
    set(entry) {
      const text = String(entry?.text ?? '').trim();
      if (!text) {
        current = null;
        return null;
      }
      current = {
        batchId: String(entry?.batchId ?? '').trim() || 'ephemeral',
        text,
        summaryLabel: String(entry?.summaryLabel ?? '').trim() || text.slice(0, 48),
        itemCount: Math.max(1, Number(entry?.itemCount) || 1),
        ephemeralPaths: Array.isArray(entry?.ephemeralPaths) ? [...entry.ephemeralPaths] : [],
      };
      return current;
    },
    clear() {
      current = null;
    },
    composeForTurn(draftText = '') {
      const cleanDraft = String(draftText ?? '').trim();
      const ephemeralText = current ? current.text : '';
      return [cleanDraft, ephemeralText].filter(Boolean).join('\n\n');
    },
  };
}

/**
 * Race-safe listener subscription for foreground Android share notifications
 * (`window` custom event dispatched by ShareIntakePlugin.kt + optional Tauri event).
 * Guarantees that if `dispose()` runs before an async Tauri `listen()` settles,
 * the returned `unlisten` handle is invoked immediately upon resolution.
 */
export function subscribeShareIntakeEvent({
  win = null,
  listenFn = null,
  onReceive = () => {},
} = {}) {
  let disposed = false;
  let unlistenTauri = null;

  const handler = () => {
    if (!disposed) onReceive();
  };

  if (win && typeof win.addEventListener === 'function') {
    win.addEventListener(SHARE_INTAKE_WINDOW_EVENT, handler);
  }

  if (typeof listenFn === 'function') {
    try {
      Promise.resolve(listenFn('share_intake_received', handler))
        .then(unlisten => {
          if (typeof unlisten !== 'function') return;
          if (disposed) {
            unlisten();
          } else {
            unlistenTauri = unlisten;
          }
        })
        .catch(() => {});
    } catch {}
  }

  return function dispose() {
    if (disposed) return;
    disposed = true;
    if (win && typeof win.removeEventListener === 'function') {
      win.removeEventListener(SHARE_INTAKE_WINDOW_EVENT, handler);
    }
    if (typeof unlistenTauri === 'function') {
      const fn = unlistenTauri;
      unlistenTauri = null;
      fn();
    }
  };
}

export function createShareIntakeController({
  bridge,
  onSaved = null,
  onUseOnce = null,
  onDiscarded = null,
  onChange = null,
} = {}) {
  const state = {
    pending: null,
    summary: null,
    selectedProjectId: '',
    busy: false,
    error: null,
    statusNotice: null,
  };

  let checking = false;
  let recheckRequested = false;

  function scheduleRecheckIfNeeded() {
    if (recheckRequested && !checking && !state.busy) {
      recheckRequested = false;
      void checkPending();
    }
  }

  function snapshot() {
    return {
      pending: state.pending,
      summary: state.summary,
      selectedProjectId: state.selectedProjectId,
      busy: state.busy,
      error: state.error,
      statusNotice: state.statusNotice,
    };
  }

  function emit() {
    if (typeof onChange === 'function') {
      onChange(snapshot());
    }
  }

  function setSelectedProjectId(projectId) {
    state.selectedProjectId = String(projectId ?? '').trim();
    emit();
  }

  function clearStatusNotice() {
    if (state.statusNotice !== null) {
      state.statusNotice = null;
      emit();
    }
  }

  async function checkPending() {
    if (checking || state.busy) {
      recheckRequested = true;
      return state.pending;
    }
    if (!bridge || typeof bridge.shareIntakePeek !== 'function') return null;
    if (typeof bridge.available === 'function' && !bridge.available()) return null;
    checking = true;
    try {
      const raw = await bridge.shareIntakePeek();
      if (!raw) {
        if (state.pending !== null) {
          state.pending = null;
          state.summary = null;
          state.error = null;
          emit();
        }
        return null;
      }
      const validated = validateShareIntakePayload(raw);
      const isNewBatch = state.pending?.batch_id !== validated.batch_id;
      state.pending = validated;
      state.summary = buildSharePreviewSummary(validated);
      state.error = null;
      if (isNewBatch) {
        state.selectedProjectId = '';
      }
      emit();
      return validated;
    } catch (err) {
      state.error = String(err?.message || err || 'SHARE_INTAKE_PEEK_FAILED');
      emit();
      return null;
    } finally {
      checking = false;
      scheduleRecheckIfNeeded();
    }
  }

  async function chooseSave({ projectId } = {}) {
    if (state.busy || !state.pending) return null;
    const batch = state.pending;
    const chosenProject =
      projectId !== undefined ? String(projectId ?? '').trim() : state.selectedProjectId;
    let succeeded = false;
    state.busy = true;
    state.error = null;
    emit();
    try {
      const receipt = await bridge.shareIntakeConsume({
        batchId: batch.batch_id,
        delegationMode: SHARE_DELEGATION_SAVED,
        projectId: chosenProject || null,
        allowCloudLlm: false,
      });
      if (receipt?.sent_to_cloud === true || receipt?.sync_eligible === true) {
        throw new Error('SHARE_INTAKE_UNEXPECTED_CLOUD_EGRESS');
      }
      state.pending = null;
      state.summary = null;
      state.selectedProjectId = '';
      state.statusNotice = {
        kind: SHARE_DELEGATION_SAVED,
        batchId: batch.batch_id,
        savedCount: Array.isArray(receipt?.saved_capture_ids)
          ? receipt.saved_capture_ids.length
          : batch.items.length,
        sentToCloud: false,
      };
      succeeded = true;
      emit();
      if (typeof onSaved === 'function') {
        await onSaved(receipt, batch);
      }
      return receipt;
    } catch (err) {
      // Keep `state.pending` intact on failure so the user can retry or discard!
      state.error = String(err?.message || err || 'SHARE_INTAKE_SAVE_FAILED');
      emit();
      throw err;
    } finally {
      state.busy = false;
      emit();
      if (succeeded) {
        recheckRequested = true;
      }
      scheduleRecheckIfNeeded();
    }
  }

  async function chooseOnce() {
    if (state.busy || !state.pending) return null;
    const batch = state.pending;
    const prevSummary = state.summary;
    let succeeded = false;
    state.busy = true;
    state.error = null;
    emit();
    try {
      const receipt = await bridge.shareIntakeConsume({
        batchId: batch.batch_id,
        delegationMode: SHARE_DELEGATION_ONCE,
        projectId: null,
        allowCloudLlm: false,
      });
      if (receipt?.sent_to_cloud === true || receipt?.sync_eligible === true) {
        throw new Error('SHARE_INTAKE_UNEXPECTED_CLOUD_EGRESS');
      }
      const text = buildEphemeralShareDraft(batch, receipt);
      const summaryLabel = prevSummary?.primaryItem?.display_name || batch.items[0]?.display_name || '';
      const itemCount = batch.items.length;
      const ephemeralPaths = Array.isArray(receipt?.ephemeral_paths) ? [...receipt.ephemeral_paths] : [];
      state.pending = null;
      state.summary = null;
      state.selectedProjectId = '';
      state.statusNotice = {
        kind: SHARE_DELEGATION_ONCE,
        batchId: batch.batch_id,
        savedCount: 0,
        sentToCloud: false,
      };
      succeeded = true;
      emit();
      if (typeof onUseOnce === 'function') {
        await onUseOnce({ text, receipt, batch, summaryLabel, itemCount, ephemeralPaths });
      }
      return { text, receipt, summaryLabel, itemCount, ephemeralPaths };
    } catch (err) {
      state.error = String(err?.message || err || 'SHARE_INTAKE_ONCE_FAILED');
      emit();
      throw err;
    } finally {
      state.busy = false;
      emit();
      if (succeeded) {
        recheckRequested = true;
      }
      scheduleRecheckIfNeeded();
    }
  }

  async function chooseDiscard() {
    if (state.busy || !state.pending) return null;
    const batch = state.pending;
    let succeeded = false;
    state.busy = true;
    state.error = null;
    emit();
    try {
      const receipt = await bridge.shareIntakeDiscard({
        batchId: batch.batch_id,
      });
      state.pending = null;
      state.summary = null;
      state.selectedProjectId = '';
      state.statusNotice = null;
      succeeded = true;
      emit();
      if (typeof onDiscarded === 'function') {
        await onDiscarded(receipt, batch);
      }
      return receipt;
    } catch (err) {
      state.error = String(err?.message || err || 'SHARE_INTAKE_DISCARD_FAILED');
      emit();
      throw err;
    } finally {
      state.busy = false;
      emit();
      if (succeeded) {
        recheckRequested = true;
      }
      scheduleRecheckIfNeeded();
    }
  }

  return {
    snapshot,
    setSelectedProjectId,
    clearStatusNotice,
    checkPending,
    chooseSave,
    chooseOnce,
    chooseDiscard,
  };
}
