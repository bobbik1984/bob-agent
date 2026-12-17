<script setup>
import { computed, inject, nextTick, onMounted, onUnmounted, ref } from 'vue';
import ConversationDirectory from './ConversationDirectory.vue';

const {
  t,
  brandLogo,
  catalog,
  sessionId,
  assistantConversationId,
  remoteConversation,
  openAssistant,
  selectConversation,
  selectRemoteConversation,
  deleteLocalConversation,
  renameLocalConversation,
  startCreateConversation,
  toggleWorkspacePanels,
  activityText,
  modelHub,
  directorySyncRevision,
  directoryCreationRevision,
} = inject('bobAppShell');

const searchInput = ref(null);
const query = ref('');
const panelTab = ref('quick'); // 'quick' | 'directory'
const renamingConvId = ref(null);
const renameDraft = ref('');
const actionBusyId = ref(null);
const actionError = ref('');

const connectedRemoteNodes = computed(() =>
  (modelHub?.value?.state?.remote_nodes || []).filter(n => n && n.enabled !== false),
);

const projectTitleById = computed(() => {
  const map = new Map();
  for (const p of catalog?.value?.projects || []) {
    if (p?.id && p.title) map.set(p.id, p.title);
  }
  return map;
});

const showMainAssistant = computed(() => {
  const q = query.value.trim().toLocaleLowerCase();
  if (!q) return true;
  const label = String(t('defaultAssistant') || '').toLocaleLowerCase();
  return label.includes(q) || 'agent'.includes(q);
});

const flatSessions = computed(() => {
  const q = query.value.trim().toLocaleLowerCase();
  const mainId = assistantConversationId?.value;
  const items = (catalog?.value?.conversations || [])
    .filter(c => c && c.id && c.id !== mainId && !c.archived_at)
    .map(c => {
      const projTitle =
        c.project_id && c.project_id !== 'proj-default'
          ? projectTitleById.value.get(c.project_id) || ''
          : '';
      return {
        ...c,
        projTitle,
      };
    })
    .sort((a, b) => (Number(b.updated_at) || 0) - (Number(a.updated_at) || 0) || String(a.id).localeCompare(String(b.id)));

  if (!q) return items;
  return items.filter(
    item =>
      String(item.title || '').toLocaleLowerCase().includes(q) ||
      String(item.projTitle || '').toLocaleLowerCase().includes(q),
  );
});

function close() {
  toggleWorkspacePanels?.();
}

function handlePickAssistant() {
  close();
  void openAssistant?.();
}

function handlePickConversation(convId) {
  close();
  void selectConversation?.(convId);
}

function handlePickRemoteConversation(target) {
  close();
  void selectRemoteConversation?.(target);
}

function handleCreateNew() {
  close();
  startCreateConversation?.();
}

function handleCreateInProject(projId) {
  close();
  startCreateConversation?.(projId);
}

function beginRename(conv) {
  actionError.value = '';
  renamingConvId.value = conv.id;
  renameDraft.value = String(conv.title || '');
}

function cancelRename() {
  renamingConvId.value = null;
  renameDraft.value = '';
}

async function submitRename(convId) {
  const clean = renameDraft.value.trim();
  if (!clean || actionBusyId.value) return;
  actionBusyId.value = convId;
  actionError.value = '';
  try {
    await renameLocalConversation?.(convId, clean);
    cancelRename();
  } catch {
    actionError.value = t('ux2SwitcherActionError');
  } finally {
    actionBusyId.value = null;
  }
}

async function handleDelete(convId) {
  if (actionBusyId.value) return;
  actionBusyId.value = convId;
  actionError.value = '';
  try {
    await deleteLocalConversation?.(convId);
  } catch {
    actionError.value = t('ux2SwitcherActionError');
  } finally {
    actionBusyId.value = null;
  }
}

function handleGlobalKeydown(event) {
  if (event.key === 'Escape') {
    event.preventDefault();
    if (renamingConvId.value) cancelRename();
    else close();
  }
}

onMounted(() => {
  if (typeof document !== 'undefined') {
    document.addEventListener('keydown', handleGlobalKeydown);
  }
  if (remoteConversation?.value) {
    panelTab.value = 'directory';
  }
  void nextTick().then(() => searchInput.value?.focus());
});

onUnmounted(() => {
  if (typeof document !== 'undefined') {
    document.removeEventListener('keydown', handleGlobalKeydown);
  }
});
</script>

<template>
  <div class="ux2-switcher-backdrop" @click.self="close">
    <div
      class="ux2-switcher-panel"
      :class="{ wide: panelTab === 'directory' }"
      role="dialog"
      :aria-label="t('conversations')"
    >
      <div class="ux2-switcher-head">
        <input
          ref="searchInput"
          v-model="query"
          type="search"
          class="ux2-switcher-search"
          :placeholder="t('ux2SessionSearchPlaceholder')"
        />
        <div class="ux2-switcher-tabs" role="tablist">
          <button
            type="button"
            class="ux2-switcher-tab"
            :class="{ active: panelTab === 'quick' }"
            role="tab"
            :aria-selected="panelTab === 'quick'"
            @click="panelTab = 'quick'"
          >
            {{ t('ux2SwitcherTabQuick') }}
          </button>
          <button
            type="button"
            class="ux2-switcher-tab"
            :class="{ active: panelTab === 'directory' }"
            role="tab"
            :aria-selected="panelTab === 'directory'"
            @click="panelTab = 'directory'"
          >
            {{ t('ux2SwitcherTabDirectory') }}
          </button>
        </div>
        <button
          type="button"
          class="ux2-switcher-add"
          :aria-label="t('newConversation')"
          :title="t('newConversation')"
          @click="handleCreateNew"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M12 5v14M5 12h14" />
          </svg>
        </button>
      </div>

      <p v-if="actionError" class="ux2-switcher-error" role="alert">{{ actionError }}</p>

      <div v-if="showMainAssistant" class="ux2-switcher-pinned">
        <button
          type="button"
          class="ux2-switcher-row ux2-switcher-main"
          :class="{ active: !remoteConversation && (!sessionId || sessionId === assistantConversationId) }"
          @click="handlePickAssistant"
        >
          <img :src="brandLogo" alt="" class="ux2-switcher-logo" />
          <span class="ux2-switcher-row-body">
            <strong class="ux2-switcher-row-title">{{ t('defaultAssistant') }}</strong>
            <small class="ux2-switcher-row-meta">{{ t('defaultAssistantDesc') }}</small>
          </span>
        </button>
      </div>

      <div v-if="panelTab === 'quick'" class="ux2-switcher-list" role="listbox" :aria-label="t('conversations')">
        <div
          v-for="conv in flatSessions"
          :key="conv.id"
          class="ux2-switcher-row-wrap"
        >
          <form
            v-if="renamingConvId === conv.id"
            class="ux2-switcher-rename-form"
            @submit.prevent="submitRename(conv.id)"
          >
            <input v-model="renameDraft" type="text" class="ux2-switcher-search" required />
            <button type="submit" class="mini-ghost-btn" :disabled="!renameDraft.trim() || actionBusyId === conv.id">
              {{ t('save') }}
            </button>
            <button type="button" class="mini-ghost-btn" @click="cancelRename">
              {{ t('cancel') }}
            </button>
          </form>

          <div
            v-else
            class="ux2-switcher-row"
            :class="{ active: !remoteConversation && sessionId === conv.id }"
          >
            <button
              type="button"
              class="ux2-switcher-row-hit"
              @click="handlePickConversation(conv.id)"
            >
              <span class="ux2-switcher-row-body">
                <strong class="ux2-switcher-row-title">{{ conv.title || conv.id }}</strong>
                <small class="ux2-switcher-row-meta">
                  <span v-if="conv.projTitle" class="ux2-switcher-proj">{{ conv.projTitle }}</span>
                  <span>{{ activityText?.(conv) }}</span>
                </small>
              </span>
            </button>
            <div class="ux2-row-actions">
              <button
                type="button"
                class="ux2-row-icon-btn"
                :aria-label="t('rename')"
                :title="t('rename')"
                @click.stop="beginRename(conv)"
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" />
                </svg>
              </button>
              <button
                type="button"
                class="ux2-row-icon-btn danger"
                :disabled="actionBusyId === conv.id"
                :aria-label="t('delete')"
                :title="t('delete')"
                @click.stop="handleDelete(conv.id)"
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6" />
                </svg>
              </button>
            </div>
          </div>
        </div>

        <button
          v-if="connectedRemoteNodes.length"
          type="button"
          class="ux2-switcher-remote-hint"
          @click="panelTab = 'directory'"
        >
          <span>{{ t('ux2BrowseRemoteSessions', { count: connectedRemoteNodes.length }) }}</span>
        </button>

        <p v-if="!showMainAssistant && !flatSessions.length" class="ux2-switcher-empty">
          {{ t('ux2NoMatchingSessions') }}
        </p>
      </div>

      <div v-else class="ux2-switcher-dir-wrap">
        <ConversationDirectory
          :nodes="modelHub?.state?.remote_nodes || []"
          :catalog="catalog"
          :sync-revision="directorySyncRevision"
          :creation-revision="directoryCreationRevision"
          :search="query"
          :mode="connectedRemoteNodes.length ? 'device' : 'project'"
          :delete-local="deleteLocalConversation"
          :rename-local="renameLocalConversation"
          @create-in-project="handleCreateInProject"
          @select-local="handlePickConversation"
          @select-remote="handlePickRemoteConversation"
        />
      </div>
    </div>
  </div>
</template>

<style scoped>
.ux2-switcher-backdrop {
  position: fixed;
  inset: 0;
  z-index: 55;
  background: transparent;
}

.ux2-switcher-panel {
  position: fixed;
  top: 3rem;
  left: 4.5rem;
  width: min(25rem, calc(100vw - 5.5rem));
  max-height: min(32rem, calc(100vh - 5rem));
  display: flex;
  flex-direction: column;
  background: var(--bg-primary);
  border: 1px solid var(--line);
  border-radius: var(--radius-card);
  box-shadow: var(--shadow-lg);
  overflow: hidden;
}

.ux2-switcher-panel.wide {
  width: min(30rem, calc(100vw - 5.5rem));
}

.ux2-switcher-head {
  display: flex;
  align-items: center;
  gap: 0.4rem;
  padding: 0.55rem 0.65rem;
  border-bottom: 1px solid var(--line);
  background: var(--bg-secondary);
}

.ux2-switcher-search {
  flex: 1;
  min-width: 0;
  padding: 0.38rem 0.6rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-primary);
  color: var(--text-primary);
  font-size: var(--text-sm);
}

.ux2-switcher-tabs {
  display: inline-flex;
  padding: 0.14rem;
  gap: 0.12rem;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-primary);
  flex-shrink: 0;
}

.ux2-switcher-tab {
  border: none;
  border-radius: var(--radius-sm);
  padding: 0.2rem 0.48rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
  background: transparent;
  cursor: pointer;
}

.ux2-switcher-tab.active {
  background: var(--accent-soft);
  color: var(--accent-primary);
  font-weight: 600;
}

.ux2-switcher-add {
  width: 2rem;
  height: 2rem;
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: 1px solid var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-primary);
  color: var(--text-primary);
  cursor: pointer;
}

.ux2-switcher-add:hover {
  border-color: var(--accent-primary);
  background: var(--accent-soft);
}

.ux2-switcher-add svg {
  width: 0.95rem;
  height: 0.95rem;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.8;
  stroke-linecap: round;
}

.ux2-switcher-error {
  margin: 0;
  padding: 0.35rem 0.7rem;
  font-size: var(--text-xs);
  color: var(--error-text);
  background: var(--error-soft);
  border-bottom: 1px solid var(--line);
}

.ux2-switcher-pinned {
  padding: 0.45rem 0.5rem 0.4rem;
  border-bottom: 1px solid var(--line);
  flex-shrink: 0;
}

.ux2-switcher-list,
.ux2-switcher-dir-wrap {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 0.35rem;
  display: flex;
  flex-direction: column;
  gap: 0.2rem;
}

.ux2-switcher-divider {
  height: 1px;
  background: var(--line);
  margin: 0.2rem 0.35rem;
}

.ux2-switcher-row {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 0.5rem;
  padding: 0.42rem 0.55rem;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-primary);
  text-align: left;
}

.ux2-switcher-main {
  cursor: pointer;
}

.ux2-switcher-row:hover {
  background: var(--bg-secondary);
}

.ux2-switcher-row.active {
  background: var(--accent-soft);
  border-color: var(--accent-primary);
}

.ux2-switcher-row-hit {
  flex: 1;
  min-width: 0;
  border: none;
  padding: 0;
  background: transparent;
  color: inherit;
  text-align: left;
  cursor: pointer;
}

.ux2-row-actions {
  display: inline-flex;
  align-items: center;
  gap: 0.15rem;
  opacity: 0;
  transition: opacity 0.12s ease;
  flex-shrink: 0;
}

.ux2-switcher-row:hover .ux2-row-actions,
.ux2-switcher-row:focus-within .ux2-row-actions {
  opacity: 1;
}

.ux2-row-icon-btn {
  width: 1.55rem;
  height: 1.55rem;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}

.ux2-row-icon-btn:hover {
  background: var(--bg-tertiary);
  color: var(--text-primary);
}

.ux2-row-icon-btn.danger:hover {
  background: var(--error-soft);
  color: var(--error-text);
}

.ux2-row-icon-btn svg {
  width: 0.8rem;
  height: 0.8rem;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.ux2-switcher-rename-form {
  display: flex;
  align-items: center;
  gap: 0.35rem;
  padding: 0.3rem 0.4rem;
}

.ux2-switcher-logo {
  width: 1.6rem;
  height: 1.6rem;
  object-fit: contain;
  flex-shrink: 0;
}

.ux2-switcher-row-body {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 0.12rem;
}

.ux2-switcher-row-title {
  display: block;
  font-size: var(--text-sm);
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ux2-switcher-row-meta {
  display: flex;
  align-items: center;
  gap: 0.45rem;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}

.ux2-switcher-proj {
  padding: 0.04rem 0.35rem;
  border-radius: var(--radius-sm);
  background: var(--bg-tertiary);
  color: var(--text-secondary);
  max-width: 10rem;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.ux2-switcher-remote-hint {
  margin-top: 0.25rem;
  padding: 0.45rem 0.65rem;
  border: 1px dashed var(--line);
  border-radius: var(--radius-md);
  background: var(--bg-secondary);
  color: var(--text-secondary);
  font-size: var(--text-xs);
  text-align: center;
  cursor: pointer;
}

.ux2-switcher-remote-hint:hover {
  border-color: var(--accent-primary);
  color: var(--accent-primary);
}

.ux2-switcher-empty {
  margin: 0;
  padding: 1.25rem 0.75rem;
  text-align: center;
  font-size: var(--text-xs);
  color: var(--text-secondary);
}
</style>
