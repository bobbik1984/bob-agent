// Pure assistant-first home startup, workspace panel toggle, and summary helpers (`WP-UX1`).

export const WORKSPACE_PANELS_STORAGE_KEY = 'bob.workspace-panels.v1';

export function loadWorkspacePanelsPref(storage = globalThis.localStorage) {
  try {
    return storage?.getItem(WORKSPACE_PANELS_STORAGE_KEY) === '1';
  } catch {
    return false;
  }
}

export function saveWorkspacePanelsPref(open, storage = globalThis.localStorage) {
  try {
    storage?.setItem(WORKSPACE_PANELS_STORAGE_KEY, open ? '1' : '0');
    return true;
  } catch {
    return false;
  }
}

export function resolveAssistantFirstStartup({
  assistantConversationId = null,
  selectedLocalId = null,
  catalog = null,
  savedRemoteRaw = null,
  remoteNodes = [],
} = {}) {
  const initialSessionId = assistantConversationId || selectedLocalId || null;
  let resumeTarget = null;

  if (savedRemoteRaw) {
    try {
      const saved =
        typeof savedRemoteRaw === 'string' ? JSON.parse(savedRemoteRaw) : savedRemoteRaw;
      const node = (remoteNodes || []).find(
        n => n && n.id === saved?.nodeId && n.enabled !== false,
      );
      if (node && saved?.session?.id) {
        resumeTarget = {
          kind: 'remote',
          node,
          session: saved.session,
          title: saved.session.title || node.name || saved.session.id,
        };
      }
    } catch {
      // Ignore malformed stored remote session pointer
    }
  }

  if (!resumeTarget && selectedLocalId && selectedLocalId !== assistantConversationId) {
    const conv = (catalog?.conversations || []).find(
      c => c && c.id === selectedLocalId && !c.archived_at,
    );
    if (conv) {
      resumeTarget = {
        kind: 'local',
        id: conv.id,
        title: conv.title || conv.id,
      };
    }
  }

  return {
    initialSessionId,
    resumeTarget,
  };
}

export function shouldShowDesktopWorkspacePanels({
  isCompact = false,
  activeDrawer = 'chat',
  settingsOpen = false,
  isMainAssistant = true,
  hasRemoteConversation = false,
  userExpanded = false,
} = {}) {
  if (isCompact || activeDrawer !== 'chat' || settingsOpen) {
    return false;
  }
  if (hasRemoteConversation || !isMainAssistant) {
    return true;
  }
  return Boolean(userExpanded);
}

function localCivilDateString(d) {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

export function countTodayPendingTodos(schedules = [], now = new Date()) {
  const todayStr = localCivilDateString(now);
  let totalPending = 0;
  let dueToday = 0;
  for (const item of schedules || []) {
    if (
      !item ||
      item.kind !== 'todo' ||
      item.status === 'completed' ||
      item.status === 'done' ||
      item.status === 'cancelled'
    ) {
      continue;
    }
    const dueCivil = item.timing?.due_date || item.timing?.start_date || null;
    const dueAtMs = Number(item.end_at || item.start_at || 0);
    const isToday =
      dueCivil === todayStr ||
      (dueAtMs > 0 && localCivilDateString(new Date(dueAtMs)) === todayStr);
    totalPending += 1;
    if (isToday) {
      dueToday += 1;
    }
  }
  return { totalPending, dueToday };
}
