/**
 * Pure presentation helpers for InboxView (collecting sparks, filtering by project,
 * and grouping into scannable single-column sections matching ScheduleView's Todo tab).
 */

export function getSparkText(item) {
  return String(item?.content || item?.content_ref || item?.contentRef || '');
}

export function getSparkTitle(item) {
  const text = getSparkText(item).trim();
  if (!text) return '';
  const nonEmpty = text
    .split('\n')
    .map(l => l.trim())
    .filter(Boolean);
  return (nonEmpty[0] || text).slice(0, 120);
}

export function getSparkBody(item) {
  const text = getSparkText(item).trim();
  if (!text) return '';
  const nonEmpty = text
    .split('\n')
    .map(l => l.trim())
    .filter(Boolean);
  if (nonEmpty.length > 1) {
    return nonEmpty.slice(1).join(' ').slice(0, 200);
  }
  return '';
}

export function isInboxConvertedToTodo(item) {
  return (
    item?.triage_status === 'sorted' &&
    (item?.destination_kind === 'todo' || item?.destination_kind === 'calendar')
  );
}

export function isInboxImplemented(item) {
  return (
    item?.triage_status === 'sorted' &&
    (item?.resolution_status === 'implemented' || item?.resolution_status === 'wont_do')
  );
}

function buildKnownProjectLookup(items = [], activeProjects = []) {
  const byKey = new Map();
  const byTitleLower = new Map();

  for (const p of Array.isArray(activeProjects) ? activeProjects : []) {
    if (!p?.id) continue;
    const label = String(p.title || p.id).trim();
    const entry = { key: String(p.id), label: label || String(p.id) };
    byKey.set(entry.key, entry);
    byTitleLower.set(entry.label.toLowerCase(), entry);
    byTitleLower.set(entry.key.toLowerCase(), entry);
  }

  for (const item of Array.isArray(items) ? items : []) {
    if (item?.destination_kind !== 'project_todo') continue;
    const rawRef = String(item.destination_ref_id || '').trim();
    const rawLabel = String(item.destination_label || '').trim();
    if (!rawRef && !rawLabel) continue;
    const matched =
      (rawRef && byKey.get(rawRef)) ||
      (rawLabel && byTitleLower.get(rawLabel.toLowerCase())) ||
      (rawRef && byTitleLower.get(rawRef.toLowerCase()));
    if (!matched) {
      const key = rawRef || rawLabel;
      const label = rawLabel || rawRef;
      const entry = { key, label };
      byKey.set(key, entry);
      if (label) byTitleLower.set(label.toLowerCase(), entry);
      byTitleLower.set(key.toLowerCase(), entry);
    }
  }

  return { byKey, byTitleLower };
}

export function getInboxProjectBucket(item, activeProjects = [], lookup = null) {
  const resolvedLookup = lookup || buildKnownProjectLookup([item], activeProjects);
  if (item?.destination_kind === 'project_todo') {
    const rawRef = String(item.destination_ref_id || '').trim();
    const rawLabel = String(item.destination_label || '').trim();
    const matched =
      (rawRef && resolvedLookup.byKey.get(rawRef)) ||
      (rawLabel && resolvedLookup.byTitleLower.get(rawLabel.toLowerCase())) ||
      (rawRef && resolvedLookup.byTitleLower.get(rawRef.toLowerCase()));
    if (matched) return matched;
    if (rawRef || rawLabel) {
      return { key: rawRef || rawLabel, label: rawLabel || rawRef };
    }
  }
  if (isInboxConvertedToTodo(item)) {
    const rawRef = String(item.destination_ref_id || '').trim();
    const rawLabel = String(item.destination_label || '').trim();
    if (rawRef && !rawRef.startsWith('inbox-todo-')) {
      const matched = resolvedLookup.byKey.get(rawRef) || resolvedLookup.byTitleLower.get(rawRef.toLowerCase());
      if (matched) return matched;
      return { key: rawRef, label: rawLabel || rawRef };
    }
    if (rawLabel) {
      const matched = resolvedLookup.byTitleLower.get(rawLabel.toLowerCase());
      if (matched) return matched;
    }
  }
  return { key: '__unassigned__', label: '' };
}

export function extractInboxProjectFilters(items = [], activeProjects = []) {
  const list = Array.isArray(items) ? items : [];
  const lookup = buildKnownProjectLookup(list, activeProjects);
  const projectMap = new Map();
  let unassignedCount = 0;

  for (const item of list) {
    const bucket = getInboxProjectBucket(item, activeProjects, lookup);
    if (bucket.key === '__unassigned__') {
      unassignedCount += 1;
    } else {
      if (!projectMap.has(bucket.key)) {
        projectMap.set(bucket.key, { key: bucket.key, label: bucket.label, count: 0 });
      }
      projectMap.get(bucket.key).count += 1;
    }
  }

  const projects = [...projectMap.values()].sort(
    (a, b) => b.count - a.count || a.label.localeCompare(b.label),
  );

  return {
    total: list.length,
    unassignedCount,
    projects,
  };
}

export function buildInboxSections(
  items = [],
  { filter = 'all', projectKey = '__all__', activeProjects = [] } = {},
) {
  const sortedByTime = [...(Array.isArray(items) ? items : [])].sort(
    (a, b) => (b.created_at || 0) - (a.created_at || 0),
  );
  const lookup = buildKnownProjectLookup(sortedByTime, activeProjects);

  const scoped = sortedByTime.filter(item => {
    if (!projectKey || projectKey === '__all__') return true;
    const bucket = getInboxProjectBucket(item, activeProjects, lookup);
    return bucket.key === projectKey;
  });

  if (!scoped.length) return [];

  if (filter === 'unsorted') {
    const unsorted = scoped.filter(
      item => item.triage_status === 'unsorted' || !item.triage_status,
    );
    return unsorted.length
      ? [
          {
            key: 'unsorted',
            kind: 'unsorted',
            title: '',
            showHeader: true,
            collapsed: false,
            archived: false,
            items: unsorted,
          },
        ]
      : [];
  }

  if (filter === 'later') {
    const later = scoped.filter(
      item => item.triage_status === 'sorted' && item.destination_kind === 'keep',
    );
    return later.length
      ? [
          {
            key: 'later',
            kind: 'later',
            title: '',
            showHeader: true,
            collapsed: false,
            archived: false,
            items: later,
          },
        ]
      : [];
  }

  const sections = [];
  const unsorted = [];
  const converted = [];
  const implemented = [];
  const projectGroups = new Map();

  for (const item of scoped) {
    if (item.triage_status === 'unsorted' || !item.triage_status) {
      if (filter === 'all') unsorted.push(item);
      continue;
    }
    if (filter === 'sorted' && item.destination_kind === 'keep') {
      continue;
    }
    if (isInboxImplemented(item)) {
      implemented.push(item);
      continue;
    }
    if (isInboxConvertedToTodo(item)) {
      converted.push(item);
      continue;
    }

    const bucket = getInboxProjectBucket(item, activeProjects, lookup);
    if (!projectGroups.has(bucket.key)) {
      projectGroups.set(bucket.key, {
        key: bucket.key,
        projectId: bucket.key === '__unassigned__' ? null : bucket.key,
        title: bucket.label,
        isUnassigned: bucket.key === '__unassigned__',
        items: [],
      });
    }
    projectGroups.get(bucket.key).items.push(item);
  }

  if (unsorted.length) {
    sections.push({
      key: 'unsorted',
      kind: 'unsorted',
      title: '',
      showHeader: true,
      collapsed: false,
      archived: false,
      items: unsorted,
    });
  }

  const orderedGroups = [...projectGroups.values()].sort((a, b) => {
    if (a.isUnassigned !== b.isUnassigned) return a.isUnassigned ? 1 : -1;
    return b.items.length - a.items.length || a.title.localeCompare(b.title);
  });

  for (const group of orderedGroups) {
    sections.push({
      key: `project:${group.key}`,
      kind: 'project',
      projectId: group.projectId,
      title: group.title,
      isUnassigned: group.isUnassigned,
      showHeader: !projectKey || projectKey === '__all__',
      collapsed: false,
      archived: false,
      items: group.items,
    });
  }

  if (converted.length) {
    sections.push({
      key: 'converted',
      kind: 'converted',
      title: '',
      showHeader: true,
      collapsed: true,
      archived: true,
      items: converted,
    });
  }

  if (implemented.length) {
    sections.push({
      key: 'implemented',
      kind: 'implemented',
      title: '',
      showHeader: true,
      collapsed: true,
      archived: true,
      items: implemented,
    });
  }

  return sections;
}
