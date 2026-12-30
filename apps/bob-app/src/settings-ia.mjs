export const SETTINGS_SECTIONS = Object.freeze([
  Object.freeze({
    id: 'model',
    tabLabelKey: 'tabModel',
    mobileLabelKey: 'settingsMenuModels',
    groupId: 'smart_connect',
  }),
  Object.freeze({
    id: 'connection',
    tabLabelKey: 'tabConnection',
    mobileLabelKey: 'settingsMenuNodes',
    groupId: 'smart_connect',
  }),
  Object.freeze({
    id: 'workspace',
    tabLabelKey: 'tabWorkspace',
    mobileLabelKey: 'tabWorkspace',
    groupId: 'work_auto',
  }),
  Object.freeze({
    id: 'tasks',
    tabLabelKey: 'tabTasks',
    mobileLabelKey: 'settingsMenuAssistantAuto',
    groupId: 'work_auto',
  }),
  Object.freeze({
    id: 'privacy',
    tabLabelKey: 'tabPrivacy',
    mobileLabelKey: 'privacyTrustTitle',
    groupId: 'privacy_security',
  }),
  Object.freeze({
    id: 'plugins',
    tabLabelKey: 'tabPlugins',
    mobileLabelKey: 'tabPlugins',
    groupId: 'extensions_system',
  }),
  Object.freeze({
    id: 'appearance',
    tabLabelKey: 'tabAppearance',
    mobileLabelKey: 'settingsMenuAppearanceLang',
    groupId: 'extensions_system',
  }),
]);

export const SETTINGS_SECTION_IDS = Object.freeze(SETTINGS_SECTIONS.map(s => s.id));

export const SETTINGS_MOBILE_GROUPS = Object.freeze([
  Object.freeze({
    id: 'smart_connect',
    headingKey: 'settingsGroupBrainNodes',
    sectionIds: Object.freeze(['model', 'connection']),
  }),
  Object.freeze({
    id: 'work_auto',
    headingKey: 'settingsGroupWorkAuto',
    sectionIds: Object.freeze(['workspace', 'tasks']),
  }),
  Object.freeze({
    id: 'privacy_security',
    headingKey: 'settingsGroupTrustPrivacy',
    sectionIds: Object.freeze(['privacy']),
  }),
  Object.freeze({
    id: 'extensions_system',
    headingKey: 'settingsGroupAssistantSystem',
    sectionIds: Object.freeze(['plugins', 'appearance']),
  }),
]);

const SECTION_SET = new Set(SETTINGS_SECTION_IDS);
const VIEW_SET = new Set(['home', 'provider', 'about']);

export function normalizeSettingsTab(tab) {
  return SECTION_SET.has(tab) ? tab : 'model';
}

export function normalizeSettingsView(view) {
  return VIEW_SET.has(view) ? view : 'home';
}

export function getSettingsSection(tab) {
  const id = normalizeSettingsTab(tab);
  return SETTINGS_SECTIONS.find(s => s.id === id) || SETTINGS_SECTIONS[0];
}

export function resolveSettingsTopbarTitleKey({
  settingsOpen = false,
  activeDrawer = 'chat',
  settingsView = 'home',
  settingsTab = 'model',
  settingsMobileRoot = false,
  isCompact = false,
} = {}) {
  if (!settingsOpen && activeDrawer !== 'settings') return null;
  const view = normalizeSettingsView(settingsView);
  if (view === 'provider') return 'directModelProvider';
  if (view === 'about') return 'aboutFooterTitle';
  if (isCompact) {
    if (settingsMobileRoot) return 'settings';
    return getSettingsSection(settingsTab).mobileLabelKey;
  }
  return 'settings';
}
