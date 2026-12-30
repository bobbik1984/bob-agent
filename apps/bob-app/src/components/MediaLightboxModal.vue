<script setup>
import { computed, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { getBobNodeSessionToken } from '../http-bridge.mjs';
import { sanitizeShareableMediaUrl } from '../mobile-ux-helpers.mjs';

const props = defineProps({
  open: { type: Boolean, default: false },
  items: { type: Array, default: () => [] },
  initialIndex: { type: Number, default: 0 },
  canCompare: { type: Boolean, default: true },
});

const emit = defineEmits(['close', 'compare']);
const { t } = useI18n();

const activeIdx = ref(0);
const copied = ref(false);
const activeFullBlob = ref({ key: '', url: '' });
const blobThumbMap = ref({});
const fullErrorMap = ref({});
let copiedTimer = null;
let copyGeneration = 0;
let thumbGeneration = 0;
let fullGeneration = 0;
let thumbAbortCtrl = null;
let fullAbortCtrl = null;

function itemKey(item, idx) {
  return `${item?.id || 'media'}-${idx}`;
}

function revokeObjectUrlSafe(url) {
  const revoke = globalThis.URL?.revokeObjectURL;
  if (typeof revoke === 'function' && typeof url === 'string' && url.startsWith('blob:')) {
    revoke(url);
  }
}

function revokeActiveFullBlob() {
  fullGeneration += 1;
  if (fullAbortCtrl) {
    try { fullAbortCtrl.abort(); } catch {}
    fullAbortCtrl = null;
  }
  if (activeFullBlob.value.url) {
    revokeObjectUrlSafe(activeFullBlob.value.url);
    activeFullBlob.value = { key: '', url: '' };
  }
}

function revokeAllBlobs() {
  revokeActiveFullBlob();
  thumbGeneration += 1;
  if (thumbAbortCtrl) {
    try { thumbAbortCtrl.abort(); } catch {}
    thumbAbortCtrl = null;
  }
  for (const url of Object.values(blobThumbMap.value)) {
    revokeObjectUrlSafe(url);
  }
  blobThumbMap.value = {};
  fullErrorMap.value = {};
}

async function fetchAsBlobUrl(url, signal) {
  const cleanUrl = String(url || '').trim();
  if (!cleanUrl || typeof globalThis.fetch !== 'function' || typeof globalThis.URL?.createObjectURL !== 'function') {
    return '';
  }
  const token = getBobNodeSessionToken();
  const headers = token ? { Authorization: `Bearer ${token}` } : {};
  const res = await globalThis.fetch(cleanUrl, { headers, signal });
  if (!res.ok) throw new Error(`HTTP_${res.status}`);
  const blob = await res.blob();
  return globalThis.URL.createObjectURL(blob);
}

async function hydrateThumbnails() {
  thumbGeneration += 1;
  if (thumbAbortCtrl) {
    try { thumbAbortCtrl.abort(); } catch {}
    thumbAbortCtrl = null;
  }
  for (const url of Object.values(blobThumbMap.value)) {
    revokeObjectUrlSafe(url);
  }
  blobThumbMap.value = {};

  if (!props.open || !Array.isArray(props.items) || props.items.length <= 1) return;
  const gen = thumbGeneration;
  thumbAbortCtrl = typeof AbortController === 'function' ? new AbortController() : null;
  const signal = thumbAbortCtrl?.signal;

  await Promise.all(
    props.items.map(async (item, idx) => {
      const target = item?.fetchThumbUrl || '';
      if (!target) return;
      const key = itemKey(item, idx);
      try {
        const objUrl = await fetchAsBlobUrl(target, signal);
        if (gen === thumbGeneration && objUrl) {
          blobThumbMap.value = { ...blobThumbMap.value, [key]: objUrl };
        } else if (objUrl) {
          revokeObjectUrlSafe(objUrl);
        }
      } catch {}
    }),
  );
}

async function loadActiveFullImage(idx) {
  revokeActiveFullBlob();
  if (!props.open || !Array.isArray(props.items) || !props.items.length) return;
  const item = props.items[idx];
  if (!item) return;
  const key = itemKey(item, idx);
  const srcTarget = item.fetchSrcUrl || '';
  if (!srcTarget) return;

  const nextErrs = { ...fullErrorMap.value };
  delete nextErrs[key];
  fullErrorMap.value = nextErrs;

  const gen = fullGeneration;
  fullAbortCtrl = typeof AbortController === 'function' ? new AbortController() : null;
  const signal = fullAbortCtrl?.signal;
  try {
    const objUrl = await fetchAsBlobUrl(srcTarget, signal);
    if (gen === fullGeneration && props.open && objUrl) {
      activeFullBlob.value = { key, url: objUrl };
    } else if (objUrl) {
      revokeObjectUrlSafe(objUrl);
    }
  } catch {
    if (gen === fullGeneration && props.open) {
      fullErrorMap.value = { ...fullErrorMap.value, [key]: true };
    }
  }
}

function clearCopiedState() {
  copyGeneration += 1;
  if (copiedTimer) {
    clearTimeout(copiedTimer);
    copiedTimer = null;
  }
  copied.value = false;
}

watch(
  () => [props.open, props.initialIndex, props.items],
  ([isOpen, idx]) => {
    if (!isOpen) {
      clearCopiedState();
      revokeAllBlobs();
      return;
    }
    const max = Math.max(0, (props.items?.length || 1) - 1);
    activeIdx.value = Math.min(max, Math.max(0, Number(idx) || 0));
    clearCopiedState();
    fullErrorMap.value = {};
    void hydrateThumbnails();
    void loadActiveFullImage(activeIdx.value);
  },
  { immediate: true },
);

const currentItem = computed(() => (props.items || [])[activeIdx.value] || null);
const totalCount = computed(() => (props.items || []).length);
const safeShareUrl = computed(() => sanitizeShareableMediaUrl(currentItem.value?.shareUrl));
const activeKey = computed(() => (currentItem.value ? itemKey(currentItem.value, activeIdx.value) : ''));

const activeHasError = computed(() => Boolean(activeKey.value && fullErrorMap.value[activeKey.value]));

const activeRenderSrc = computed(() => {
  if (!currentItem.value) return '';
  if (activeFullBlob.value.key === activeKey.value && activeFullBlob.value.url) {
    return activeFullBlob.value.url;
  }
  return sanitizeShareableMediaUrl(currentItem.value.publicSrcUrl);
});

function resolveSafeThumbSrc(item, idx) {
  if (!item) return '';
  const key = itemKey(item, idx);
  if (blobThumbMap.value[key]) return blobThumbMap.value[key];
  return sanitizeShareableMediaUrl(item.publicThumbUrl || item.publicSrcUrl);
}

function markActiveError() {
  if (!activeKey.value) return;
  fullErrorMap.value = { ...fullErrorMap.value, [activeKey.value]: true };
}

function selectIndex(idx) {
  const max = Math.max(0, totalCount.value - 1);
  const next = Math.min(max, Math.max(0, Number(idx) || 0));
  activeIdx.value = next;
  clearCopiedState();
  void loadActiveFullImage(next);
}

function step(delta) {
  if (totalCount.value <= 1) return;
  selectIndex((activeIdx.value + delta + totalCount.value) % totalCount.value);
}

async function copyCurrentUrl() {
  const url = safeShareUrl.value;
  const writeText = globalThis.navigator?.clipboard?.writeText;
  if (!url || typeof writeText !== 'function') return;
  const gen = ++copyGeneration;
  try {
    await writeText.call(globalThis.navigator.clipboard, url);
    if (gen !== copyGeneration || !props.open) return;
    if (copiedTimer) clearTimeout(copiedTimer);
    copied.value = true;
    copiedTimer = setTimeout(() => {
      if (gen === copyGeneration) copied.value = false;
      copiedTimer = null;
    }, 1800);
  } catch {}
}

function handleCompare() {
  if (!currentItem.value || !props.canCompare) return;
  emit('compare', { item: currentItem.value, index: activeIdx.value });
  emit('close');
}

function handleKeydown(event) {
  if (!props.open) return;
  if (event.key === 'Escape') {
    event.preventDefault();
    emit('close');
  } else if (event.key === 'ArrowLeft') {
    event.preventDefault();
    step(-1);
  } else if (event.key === 'ArrowRight') {
    event.preventDefault();
    step(1);
  }
}

watch(
  () => props.open,
  isOpen => {
    if (typeof window === 'undefined') return;
    window.removeEventListener('keydown', handleKeydown);
    if (isOpen) window.addEventListener('keydown', handleKeydown);
  },
  { immediate: true },
);

onUnmounted(() => {
  clearCopiedState();
  revokeAllBlobs();
  if (typeof window !== 'undefined') {
    window.removeEventListener('keydown', handleKeydown);
  }
});
</script>

<template>
  <Teleport to="body">
    <div
      v-if="open && currentItem"
      class="media-lightbox-backdrop"
      role="dialog"
      aria-modal="true"
      :aria-label="currentItem.title || t('mediaLightboxTitle')"
      @click.self="emit('close')"
    >
      <div class="media-lightbox-shell">
        <header class="media-lightbox-header">
          <button
            type="button"
            class="media-lightbox-icon-btn"
            :aria-label="t('close')"
            @click="emit('close')"
          >
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>

          <div class="media-lightbox-title-group">
            <strong class="media-lightbox-title">{{ currentItem.title || t('mediaLightboxTitle') }}</strong>
            <span class="media-lightbox-counter">{{ activeIdx + 1 }} / {{ totalCount }}</span>
          </div>

          <div class="media-lightbox-actions">
            <button
              v-if="safeShareUrl"
              type="button"
              class="media-lightbox-text-btn"
              @click="copyCurrentUrl"
            >
              {{ t(copied ? 'copied' : 'copyLinkBtn') }}
            </button>
            <a
              v-if="safeShareUrl"
              class="media-lightbox-text-btn"
              :href="safeShareUrl"
              target="_blank"
              rel="noopener noreferrer"
            >
              {{ t('gdrivePreviewOriginal') }}
            </a>
          </div>
        </header>

        <div class="media-lightbox-stage">
          <button
            v-if="totalCount > 1"
            type="button"
            class="media-lightbox-nav prev"
            :aria-label="t('mediaLightboxPrev')"
            @click="step(-1)"
          >
            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="m15 18-6-6 6-6" />
            </svg>
          </button>

          <div v-if="activeHasError" class="media-lightbox-fallback" role="status">
            <p>{{ t('mediaLightboxLoadError') }}</p>
            <a
              v-if="safeShareUrl"
              class="media-lightbox-text-btn"
              :href="safeShareUrl"
              target="_blank"
              rel="noopener noreferrer"
            >
              {{ t('gdrivePreviewOriginal') }}
            </a>
          </div>
          <img
            v-else-if="activeRenderSrc"
            class="media-lightbox-img"
            :src="activeRenderSrc"
            :alt="currentItem.title || t('mediaLightboxTitle')"
            @error="markActiveError"
          />
          <div v-else class="media-lightbox-fallback" role="status">
            <p>{{ t('loading') }}</p>
          </div>

          <button
            v-if="totalCount > 1"
            type="button"
            class="media-lightbox-nav next"
            :aria-label="t('mediaLightboxNext')"
            @click="step(1)"
          >
            <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="m9 18 6-6-6-6" />
            </svg>
          </button>
        </div>

        <footer class="media-lightbox-footer">
          <div v-if="totalCount > 1" class="media-lightbox-thumbs" role="tablist">
            <button
              v-for="(item, idx) in items"
              :key="itemKey(item, idx)"
              type="button"
              class="media-lightbox-thumb"
              :class="{ active: idx === activeIdx }"
              :aria-selected="idx === activeIdx"
              @click="selectIndex(idx)"
            >
              <img
                v-if="resolveSafeThumbSrc(item, idx)"
                :src="resolveSafeThumbSrc(item, idx)"
                :alt="item.title || ''"
                loading="lazy"
              />
            </button>
          </div>
          <button
            v-if="canCompare"
            type="button"
            class="media-lightbox-compare-btn"
            @click="handleCompare"
          >
            {{ t('mediaLightboxCompareBtn', { index: activeIdx + 1 }) }}
          </button>
        </footer>
      </div>
    </div>
  </Teleport>
</template>
