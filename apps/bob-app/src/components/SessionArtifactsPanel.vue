<script setup>
import { computed, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { getBobNodeSessionToken, isBobNodeRuntime } from '../http-bridge.mjs';
import { openExternalUrl } from '../external-links.mjs';

const props = defineProps({
  artifacts: { type: Array, default: () => [] },
  open: { type: Boolean, default: false },
});

const emit = defineEmits(['close', 'preview-file', 'jump-message', 'quote-file', 'review-html']);

function isHtmlArtifact(item) {
  if (!item || item.kind !== 'file') return false;
  const ext = String(item.ext || '').toLowerCase();
  if (ext === 'html' || ext === 'htm') return true;
  return /\.html?$/i.test(String(item.path || item.name || ''));
}
const { t } = useI18n();
const activeTab = ref('all');

const tabs = computed(() => {
  const counts = { all: props.artifacts.length, media: 0, docs: 0, gdrive: 0, code: 0 };
  for (const item of props.artifacts) {
    if (counts[item.category] !== undefined) counts[item.category] += 1;
  }
  const out = [{ id: 'all', label: t('artifactsFilterAll'), count: counts.all }];
  if (counts.media) out.push({ id: 'media', label: t('artifactsFilterMedia'), count: counts.media });
  if (counts.gdrive) out.push({ id: 'gdrive', label: t('artifactsFilterDrive'), count: counts.gdrive });
  if (counts.docs) out.push({ id: 'docs', label: t('artifactsFilterDocs'), count: counts.docs });
  if (counts.code) out.push({ id: 'code', label: t('artifactsFilterCode'), count: counts.code });
  return out;
});

const filtered = computed(() => {
  if (activeTab.value === 'all') return props.artifacts;
  return props.artifacts.filter(item => item.category === activeTab.value);
});

function gdriveUrls(fileId) {
  if (typeof window === 'undefined' || !fileId) return null;
  const token = getBobNodeSessionToken();
  let origin = '';
  if (isBobNodeRuntime()) {
    origin = window.location.origin;
  } else {
    try {
      const saved = localStorage.getItem('bob_web_host_url') || localStorage.getItem('bob_online_base_url') || '';
      if (/^https?:\/\//i.test(saved)) origin = saved.replace(/\/+$/, '');
    } catch {}
  }
  if (!isBobNodeRuntime() && !origin) return null;
  const qs = `id=${encodeURIComponent(fileId)}` + (token ? `&token=${encodeURIComponent(token)}` : '');
  return {
    thumb: `${origin}/api/gdrive/thumb?${qs}`,
    stream: `${origin}/api/gdrive/stream?${qs}`,
    download: `${origin}/api/gdrive/stream?${qs}&download=1`,
  };
}

function shortPath(p) {
  const s = String(p || '').replace(/\\/g, '/');
  const parts = s.split('/').filter(Boolean);
  if (parts.length <= 2) return s;
  return '…/' + parts.slice(-2).join('/');
}

function formatTime(ts) {
  if (!ts) return '';
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return '';
  const pad = n => String(n).padStart(2, '0');
  const now = new Date();
  const md = `${pad(d.getMonth() + 1)}/${pad(d.getDate())}`;
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (d.getFullYear() !== now.getFullYear()) return `${d.getFullYear()}/${md} ${hm}`;
  return `${md} ${hm}`;
}

function onOpenArtifact(item) {
  if (item.kind === 'gdrive') {
    const urls = gdriveUrls(item.fileId);
    void openExternalUrl(urls?.stream || item.url);
    return;
  }
  emit('preview-file', { path: item.path, messageSequence: item.messageSequence });
}
</script>

<template>
  <div v-if="open" class="artifacts-drawer-backdrop" @click="$emit('close')" />
  <aside
    v-if="open"
    class="session-artifacts-panel"
    role="complementary"
    :aria-label="t('artifactsPanelTitle')"
  >
    <header class="artifacts-panel-head">
      <div class="artifacts-panel-title-wrap">
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
          <polyline points="14 2 14 8 20 8" />
        </svg>
        <strong class="artifacts-panel-title">{{ t('artifactsPanelTitle') }}</strong>
        <span class="artifacts-panel-count">{{ artifacts.length }}</span>
      </div>
      <button
        type="button"
        class="artifacts-panel-close"
        :title="t('artifactsPanelClose')"
        :aria-label="t('artifactsPanelClose')"
        @click="$emit('close')"
      >
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M18 6 6 18" />
          <path d="m6 6 12 12" />
        </svg>
      </button>
    </header>

    <div v-if="tabs.length > 2" class="artifacts-filter-tabs" role="tablist">
      <button
        v-for="tab in tabs"
        :key="tab.id"
        type="button"
        role="tab"
        class="artifacts-filter-tab"
        :class="{ active: activeTab === tab.id }"
        :aria-selected="activeTab === tab.id"
        @click="activeTab = tab.id"
      >
        <span>{{ tab.label }}</span>
        <small>{{ tab.count }}</small>
      </button>
    </div>

    <div class="artifacts-panel-list">
      <p v-if="!filtered.length" class="artifacts-panel-empty">{{ t('artifactsPanelEmpty') }}</p>
      <div
        v-for="item in filtered"
        :key="item.key"
        class="artifact-item-card"
      >
        <button
          type="button"
          class="artifact-item-main"
          :title="item.path || item.url || item.name"
          @click="onOpenArtifact(item)"
        >
          <span class="artifact-item-thumb" :class="item.category">
            <img
              v-if="item.kind === 'gdrive' && gdriveUrls(item.fileId)"
              :src="gdriveUrls(item.fileId).thumb"
              :alt="item.name"
              loading="lazy"
              @error="$event.target.style.display = 'none'"
            />
            <span class="artifact-ext-badge">{{ (item.ext || 'FILE').toUpperCase().slice(0, 4) }}</span>
          </span>
          <span class="artifact-item-info">
            <span class="artifact-item-name">{{ item.label || item.name }}</span>
            <span class="artifact-item-meta">
              <span class="artifact-item-path">{{ item.kind === 'gdrive' ? t('artifactsDriveBadge') : shortPath(item.path) }}</span>
              <span v-if="formatTime(item.timestamp)" class="artifact-item-time">· {{ formatTime(item.timestamp) }}</span>
            </span>
          </span>
        </button>
        <div class="artifact-item-actions">
          <a
            v-if="item.kind === 'gdrive' && gdriveUrls(item.fileId)"
            class="artifact-act-btn"
            :href="gdriveUrls(item.fileId).download"
            target="_blank"
            rel="noopener noreferrer"
            :title="t('gdriveDownloadOriginal')"
            :aria-label="t('gdriveDownloadOriginal')"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
              <polyline points="7 10 12 15 17 10" />
              <line x1="12" y1="15" x2="12" y2="3" />
            </svg>
          </a>
          <button
            v-if="isHtmlArtifact(item)"
            type="button"
            class="artifact-act-btn"
            :title="t('htmlGuardSendToReviewBtn')"
            :aria-label="t('htmlGuardSendToReviewBtn')"
            @click.stop="$emit('review-html', { path: item.path, name: item.name, messageSequence: item.messageSequence })"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M9 11l3 3L22 4" />
              <path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11" />
            </svg>
          </button>
          <button
            v-if="item.kind === 'file'"
            type="button"
            class="artifact-act-btn"
            :title="t('quoteFeedbackBtn')"
            :aria-label="t('quoteFeedbackBtn')"
            @click.stop="$emit('quote-file', { path: item.path, name: item.name })"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
            </svg>
          </button>
          <button
            v-if="item.messageSequence != null"
            type="button"
            class="artifact-act-btn"
            :title="t('artifactsJumpMessage')"
            :aria-label="t('artifactsJumpMessage')"
            @click.stop="$emit('jump-message', item.messageSequence)"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="7" y1="17" x2="17" y2="7" />
              <polyline points="7 7 17 7 17 17" />
            </svg>
          </button>
        </div>
      </div>
    </div>
  </aside>
</template>
