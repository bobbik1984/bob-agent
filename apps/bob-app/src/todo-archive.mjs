// Existing records have no completion timestamp; updated_at is the legacy fallback.
export function todoSections(items) {
  const active = [], years = new Map();
  for (const item of items) {
    if (item.status !== 'completed') { active.push(item); continue; }
    const value = item.completed_at ?? item.updated_at;
    const ms = Number(value);
    const date = new Date(Number.isFinite(ms) && ms > 0 ? ms : NaN);
    const year = Number.isNaN(date.getTime()) ? 'unknown' : String(date.getFullYear());
    if (!years.has(year)) years.set(year, []);
    years.get(year).push(item);
  }
  const groups = [...years].sort(([a], [b]) => a === 'unknown' ? 1 : b === 'unknown' ? -1 : Number(b) - Number(a))
    .map(([key, items]) => ({ key, items: [...items].sort((a,b) => Number(b.completed_at ?? b.updated_at ?? 0) - Number(a.completed_at ?? a.updated_at ?? 0)) }));
  return [
    { key: 'active', archived: false, count: active.length, groups: [{ key: 'active', items: active }] },
    { key: 'completed', archived: true, count: items.length - active.length, groups },
  ];
}

const DATE_ONLY_RE = /^(\d{4})-(\d{2})-(\d{2})$/;
const MS_PER_DAY = 24 * 60 * 60 * 1000;

function parseDateOnlyParts(raw) {
  const m = DATE_ONLY_RE.exec(String(raw ?? '').trim());
  if (!m) return null;
  const year = Number(m[1]);
  const month = Number(m[2]);
  const day = Number(m[3]);
  const check = new Date(year, month - 1, day);
  if (
    check.getFullYear() !== year ||
    check.getMonth() !== month - 1 ||
    check.getDate() !== day
  ) {
    return null;
  }
  return { year, month, day, dateStr: m[0], dayStartMs: check.getTime() };
}

function localDayStartMs(date) {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

function pad2(n) {
  return String(n).padStart(2, '0');
}

export function resolveTodoAnchorDate(item) {
  if (!item || typeof item !== 'object') return null;
  const candidates = [
    { boundary: 'due', dateStr: item.timing?.due_date ?? item.due_date, at: item.end_at },
    { boundary: 'start', dateStr: item.timing?.start_date ?? item.start_date, at: item.start_at },
  ];
  for (const c of candidates) {
    const parsed = parseDateOnlyParts(c.dateStr);
    if (parsed) {
      return {
        boundary: c.boundary,
        isDateOnly: true,
        dateStr: parsed.dateStr,
        dayStartMs: parsed.dayStartMs,
        year: parsed.year,
        month: parsed.month,
        day: parsed.day,
        ms: parsed.dayStartMs,
        timeText: '',
      };
    }
    const ms = Number(c.at);
    if (Number.isFinite(ms) && ms > 0) {
      const d = new Date(ms);
      if (!Number.isNaN(d.getTime())) {
        const year = d.getFullYear();
        const month = d.getMonth() + 1;
        const day = d.getDate();
        const hh = d.getHours();
        const mm = d.getMinutes();
        return {
          boundary: c.boundary,
          isDateOnly: false,
          dateStr: `${year}-${pad2(month)}-${pad2(day)}`,
          dayStartMs: localDayStartMs(d),
          year,
          month,
          day,
          ms,
          timeText: hh === 0 && mm === 0 ? '' : `${pad2(hh)}:${pad2(mm)}`,
        };
      }
    }
  }
  return null;
}

export function formatRelativeTodoDate(item, now = Date.now()) {
  const anchor = resolveTodoAnchorDate(item);
  if (!anchor) {
    return { bucket: null, daysDiff: null, shortDate: '', timeText: '', dateStr: '' };
  }
  const nowDate = new Date(Number.isFinite(Number(now)) ? Number(now) : Date.now());
  const todayStart = localDayStartMs(nowDate);
  const daysDiff = Math.round((anchor.dayStartMs - todayStart) / MS_PER_DAY);
  const bucket =
    daysDiff < 0
      ? 'overdue'
      : daysDiff === 0
        ? 'today'
        : daysDiff === 1
          ? 'tomorrow'
          : 'upcoming';
  const sameYear = anchor.year === nowDate.getFullYear();
  const shortDate = sameYear
    ? `${pad2(anchor.month)}/${pad2(anchor.day)}`
    : `${anchor.year}/${pad2(anchor.month)}/${pad2(anchor.day)}`;
  return {
    bucket,
    daysDiff,
    shortDate,
    timeText: anchor.timeText,
    dateStr: anchor.dateStr,
    sortMs: anchor.ms,
    boundary: anchor.boundary,
  };
}

function isCancelledStatus(status) {
  return status === 'cancelled' || status === 'canceled';
}

function isCompletedStatus(status) {
  return status === 'completed' || status === 'done';
}

function isHighSignalItem(item) {
  const pri = String(item?.priority || '').trim().toUpperCase();
  const st = String(item?.status || '').trim().toLowerCase();
  return pri === 'P1' || st === 'in_progress' || st === '进行中';
}

function itemRecencyMs(item) {
  const ua = Number(item?.updated_at);
  if (Number.isFinite(ua) && ua > 0) return ua;
  const ca = Number(item?.created_at);
  if (Number.isFinite(ca) && ca > 0) return ca;
  return 0;
}

export function todoPrioritySections(items, now = Date.now(), { staleDays = 30 } = {}) {
  const list = Array.isArray(items) ? items : [];
  const effectiveNow = Number.isFinite(Number(now)) ? Number(now) : Date.now();
  const staleCutoffMs = staleDays * MS_PER_DAY;

  const overdue = [];
  const today = [];
  const upcoming = [];
  const focus = [];
  const backlog = [];
  const completed = [];
  const cancelled = [];

  for (const item of list) {
    if (!item || typeof item !== 'object') continue;
    if (isCompletedStatus(item.status)) {
      completed.push(item);
      continue;
    }
    if (isCancelledStatus(item.status)) {
      cancelled.push(item);
      continue;
    }
    const rel = formatRelativeTodoDate(item, effectiveNow);
    if (rel.bucket === 'overdue') {
      overdue.push({ item, sortKey: rel.sortMs });
    } else if (rel.bucket === 'today') {
      today.push({ item, sortKey: rel.sortMs });
    } else if (rel.bucket === 'tomorrow' || rel.bucket === 'upcoming') {
      upcoming.push({ item, sortKey: rel.sortMs });
    } else {
      const recency = itemRecencyMs(item);
      const isStale = recency > 0 && effectiveNow - recency > staleCutoffMs;
      if (isHighSignalItem(item) || !isStale) {
        focus.push({ item, high: isHighSignalItem(item) ? 1 : 0, recency });
      } else {
        backlog.push({ item, recency });
      }
    }
  }

  overdue.sort((a, b) => a.sortKey - b.sortKey);
  today.sort((a, b) => a.sortKey - b.sortKey);
  upcoming.sort((a, b) => a.sortKey - b.sortKey);
  focus.sort((a, b) => b.high - a.high || b.recency - a.recency);
  backlog.sort((a, b) => b.recency - a.recency);

  const years = new Map();
  for (const item of completed) {
    const value = item.completed_at ?? item.updated_at;
    const ms = Number(value);
    const date = new Date(Number.isFinite(ms) && ms > 0 ? ms : NaN);
    const year = Number.isNaN(date.getTime()) ? 'unknown' : String(date.getFullYear());
    if (!years.has(year)) years.set(year, []);
    years.get(year).push(item);
  }
  const archiveGroups = [...years]
    .sort(([a], [b]) => (a === 'unknown' ? 1 : b === 'unknown' ? -1 : Number(b) - Number(a)))
    .map(([key, grpItems]) => ({
      key,
      items: [...grpItems].sort(
        (a, b) =>
          Number(b.completed_at ?? b.updated_at ?? 0) -
          Number(a.completed_at ?? a.updated_at ?? 0),
      ),
    }));
  if (cancelled.length > 0) {
    archiveGroups.push({
      key: 'cancelled',
      items: [...cancelled].sort((a, b) => itemRecencyMs(b) - itemRecencyMs(a)),
    });
  }

  return [
    {
      key: 'overdue',
      archived: false,
      collapsed: false,
      count: overdue.length,
      groups: [{ key: 'overdue', items: overdue.map(x => x.item) }],
    },
    {
      key: 'today',
      archived: false,
      collapsed: false,
      count: today.length,
      groups: [{ key: 'today', items: today.map(x => x.item) }],
    },
    {
      key: 'upcoming',
      archived: false,
      collapsed: false,
      count: upcoming.length,
      groups: [{ key: 'upcoming', items: upcoming.map(x => x.item) }],
    },
    {
      key: 'focus',
      archived: false,
      collapsed: false,
      count: focus.length,
      groups: [{ key: 'focus', items: focus.map(x => x.item) }],
    },
    {
      key: 'backlog',
      archived: false,
      collapsed: true,
      count: backlog.length,
      groups: [{ key: 'backlog', items: backlog.map(x => x.item) }],
    },
    {
      key: 'archived',
      archived: true,
      collapsed: true,
      count: completed.length + cancelled.length,
      groups: archiveGroups,
    },
  ];
}
