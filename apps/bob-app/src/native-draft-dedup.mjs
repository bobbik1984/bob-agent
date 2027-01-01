/**
 * Pure, deterministic deduplication for live native drafts (`req-*` + `external-codex-*`)
 * against settled session history (`history.messages`), preventing duplicate progress updates
 * during mid-turn refreshes and turn-completion handoffs while preserving unique suffixes
 * and legitimate non-consecutive repeats.
 */

export function normalizeProgressChunk(value) {
  return String(value ?? '').replace(/\s+/g, ' ').trim();
}

export function splitProgressChunks(text) {
  return String(text ?? '')
    .split(/\n\s*\n/)
    .map(p => p.trim())
    .filter(Boolean);
}

function toTimestampMs(value) {
  return typeof value === 'number' ? value : Date.parse(value) || 0;
}

function extractNormalizedParagraphs(messages) {
  const paras = [];
  for (const m of messages) {
    for (const para of splitProgressChunks(m?.text ?? '')) {
      const pNorm = normalizeProgressChunk(para);
      if (pNorm) paras.push(pNorm);
    }
  }
  return paras;
}

function latestAssistantRunMessages(historyMessages = []) {
  const msgs = Array.isArray(historyMessages) ? historyMessages : [];
  let lastUserIdx = -1;
  for (let i = msgs.length - 1; i >= 0; i--) {
    if (msgs[i]?.role === 'user') {
      lastUserIdx = i;
      break;
    }
  }
  return msgs.slice(lastUserIdx + 1).filter(m => m?.role === 'assistant');
}

function isOrderedParagraphSubsequence(needle, haystack) {
  if (!needle.length || needle.length > haystack.length) return false;
  let pos = 0;
  for (const target of needle) {
    let found = -1;
    for (let i = pos; i < haystack.length; i++) {
      if (haystack[i] === target) {
        found = i;
        break;
      }
    }
    if (found < 0) return false;
    pos = found + 1;
  }
  return true;
}

function countNormalized(items) {
  const map = new Map();
  for (const item of items) {
    map.set(item, (map.get(item) || 0) + 1);
  }
  return map;
}

/**
 * Removes immediate back-to-back duplicate paragraphs within one text block and any paragraph
 * occurrence already present in the latest assistant run of settled history (by exact normalized
 * paragraph count — never by substring matching, so short replies like "OK" after "OK, starting."
 * and non-consecutive legitimate repeats are preserved).
 */
export function stripSettledProgressChunks(text, historyMessages = []) {
  const chunks = splitProgressChunks(text);
  if (!chunks.length) return '';

  const latestParas = extractNormalizedParagraphs(latestAssistantRunMessages(historyMessages));
  const settledBudget = countNormalized(latestParas);

  const kept = [];
  let prevNorm = '';
  for (const chunk of chunks) {
    const norm = normalizeProgressChunk(chunk);
    if (!norm) continue;
    // Collapse immediate back-to-back duplicate paragraphs emitted inside one turn
    if (norm === prevNorm) continue;
    prevNorm = norm;
    // Consume exact settled paragraph occurrences from the current turn's history only
    const remaining = settledBudget.get(norm) || 0;
    if (remaining > 0) {
      settledBudget.set(norm, remaining - 1);
      continue;
    }
    kept.push(chunk);
  }
  return kept.join('\n\n');
}

/**
 * Checks whether `text` is already fully represented in the latest assistant run (after the
 * final user message) as an exact ordered sequence of normalized paragraphs.
 */
export function isNativeTextInHistory(text, historyMessages = []) {
  const chunks = splitProgressChunks(text).map(normalizeProgressChunk).filter(Boolean);
  if (!chunks.length) return false;
  const latestParas = extractNormalizedParagraphs(latestAssistantRunMessages(historyMessages));
  if (!latestParas.length) return false;
  if (isOrderedParagraphSubsequence(chunks, latestParas)) return true;
  return chunks.join(' ') === latestParas.join(' ');
}

/**
 * Selects, deduplicates (against latest-turn history AND across sibling drafts such as owned
 * `req-*` plus `external-codex-*`), and orders live native draft messages for display.
 *
 * Overlapping owned and external drafts are merged by subtracting exact normalized paragraph
 * counts emitted by earlier drafts, so identical external echoes collapse to zero while newer
 * unique suffix paragraphs on an external snapshot are preserved. Non-consecutive repeated
 * paragraphs within a single draft are preserved because cross-draft counts update only after
 * each draft finishes.
 */
export function selectDeduplicatedNativeMessages({
  drafts = {},
  historyMessages = [],
  awaitingReplyId = null,
}) {
  const msgs = Array.isArray(historyMessages) ? historyMessages : [];
  const latestUser = Math.max(
    0,
    ...msgs
      .filter(m => m?.role === 'user')
      .map(m => toTimestampMs(m.created_at || m.createdAt || m.timestamp)),
  );

  const entries = Object.entries(drafts || {});
  // Sort owned drafts ahead of external-codex drafts so owned drafts anchor overlapping progress
  const candidates = entries
    .filter(([id, v]) => {
      if (!v || !v.text || v.unconfirmed) return false;
      const ts = toTimestampMs(v.timestamp);
      if (v.terminal && id !== awaitingReplyId && ts > 0 && ts < latestUser) return false;
      if (isNativeTextInHistory(v.text, msgs)) return false;
      return true;
    })
    .sort(([idA, a], [idB, b]) => {
      const extA = String(idA || '').startsWith('external-codex-') ? 1 : 0;
      const extB = String(idB || '').startsWith('external-codex-') ? 1 : 0;
      if (extA !== extB) return extA - extB;
      return toTimestampMs(a.timestamp) - toTimestampMs(b.timestamp);
    });

  // Track emitted paragraph counts strictly across distinct sibling drafts (never intra-draft)
  const emittedAcrossDrafts = new Map();
  const out = [];
  for (const [id, v] of candidates) {
    const stripped = stripSettledProgressChunks(v.text, msgs);
    if (!stripped) continue;

    // Copy current cross-draft counts as a per-draft subtraction budget
    const subtractBudget = new Map(emittedAcrossDrafts);
    const uniqueChunks = [];
    const thisDraftCounts = new Map();

    for (const chunk of splitProgressChunks(stripped)) {
      const norm = normalizeProgressChunk(chunk);
      if (!norm) continue;
      thisDraftCounts.set(norm, (thisDraftCounts.get(norm) || 0) + 1);
      const avail = subtractBudget.get(norm) || 0;
      if (avail > 0) {
        subtractBudget.set(norm, avail - 1);
        continue;
      }
      uniqueChunks.push(chunk);
    }

    // Update cross-draft baseline AFTER processing this draft so non-consecutive repeats inside
    // one draft are preserved while overlapping copies in sibling drafts are subtracted.
    for (const [norm, count] of thisDraftCounts.entries()) {
      const prev = emittedAcrossDrafts.get(norm) || 0;
      if (count > prev) emittedAcrossDrafts.set(norm, count);
    }

    const finalText = uniqueChunks.join('\n\n').trim();
    if (!finalText) continue;
    out.push({ ...v, id, text: finalText });
  }
  return out.sort((a, b) => toTimestampMs(a.timestamp) - toTimestampMs(b.timestamp));
}
