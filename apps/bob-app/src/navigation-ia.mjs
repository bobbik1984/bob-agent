export const PRIMARY_DESTINATIONS = Object.freeze([
  { id: 'chat', titleKey: 'navChat', navLabelKey: 'navChat' },
  { id: 'schedule', titleKey: 'scheduleViewTitle', navLabelKey: 'navToday' },
  { id: 'knowledge', titleKey: 'navKnowledge', navLabelKey: 'navKnowledge' },
].map(Object.freeze));

export function normalizePrimaryDrawer(drawer) {
  if (drawer === 'inbox') return 'knowledge';
  return PRIMARY_DESTINATIONS.find(item => item.id === drawer)?.id ?? 'chat';
}

export function isTopbarSessionConfigVisible({ activeDrawer, settingsOpen, hasRemoteConversation }) {
  return activeDrawer === 'chat' && !settingsOpen && Boolean(hasRemoteConversation);
}
