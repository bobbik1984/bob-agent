export const PRIMARY_DESTINATIONS = Object.freeze([
  { id: 'chat', titleKey: 'navChat', navLabelKey: 'navChat' },
  { id: 'schedule', titleKey: 'scheduleViewTitle', navLabelKey: 'navToday' },
  { id: 'inbox', titleKey: 'inboxTitle', navLabelKey: 'inboxTitle' },
  { id: 'knowledge', titleKey: 'knowledgeViewTitle', navLabelKey: 'navKnowledge' },
  { id: 'settings', titleKey: 'settings', navLabelKey: 'navSettings' },
].map(Object.freeze));

export function normalizePrimaryDrawer(drawer) {
  return PRIMARY_DESTINATIONS.find(item => item.id === drawer)?.id ?? 'chat';
}

export function isTopbarSessionConfigVisible({ activeDrawer, settingsOpen, hasRemoteConversation }) {
  return activeDrawer === 'chat' && !settingsOpen && Boolean(hasRemoteConversation);
}
