<script setup>
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';

const props = defineProps({
  mood: {
    type: String,
    default: 'idle',
    validator: val => ['idle', 'thinking', 'speaking', 'needs_human'].includes(val),
  },
  size: {
    type: String,
    default: 'hero',
    validator: val => ['hero', 'compact'].includes(val),
  },
  interactive: {
    type: Boolean,
    default: true,
  },
  badgeCount: {
    type: Number,
    default: 0,
  },
});

const emit = defineEmits(['activate']);
const { t } = useI18n();
const canvasRef = ref(null);

const sizeClass = computed(() => (props.size === 'compact' ? 'orb-compact size-compact' : 'orb-hero size-hero'));

const moodClass = computed(() => {
  switch (props.mood) {
    case 'thinking':
      return 'mood-thinking';
    case 'speaking':
      return 'mood-speaking';
    case 'needs_human':
      return 'mood-needs_human mood-needs-human';
    case 'idle':
    default:
      return 'mood-idle';
  }
});

const ariaLabel = computed(() => {
  let label = '';
  switch (props.mood) {
    case 'thinking':
      label = t('jarvisOrbThinking');
      break;
    case 'speaking':
      label = t('jarvisOrbSpeaking');
      break;
    case 'needs_human':
      label = t('jarvisOrbNeedsHuman');
      break;
    case 'idle':
    default:
      label = t('jarvisOrbIdle');
      break;
  }
  if (props.badgeCount > 0) {
    label += ` (${props.badgeCount})`;
  }
  return label;
});

function makeFibSphere(count) {
  const pts = [];
  const golden = Math.PI * (3 - Math.sqrt(5));
  for (let i = 0; i < count; i++) {
    const y = 1 - (i / Math.max(1, count - 1)) * 2;
    const r = Math.sqrt(Math.max(0, 1 - y * y));
    const theta = golden * i;
    pts.push({ x: Math.cos(theta) * r, y, z: Math.sin(theta) * r });
  }
  return pts;
}

const FIB_HERO = makeFibSphere(64);
const FIB_COMPACT = makeFibSphere(28);

let rafId = 0;
let resizeObserver = null;
let themeObserver = null;
let motionQuery = null;
let colorQuery = null;
let lastTs = 0;
let simTime = 0;

function drawSphere(t) {
  const canvas = canvasRef.value;
  if (!canvas || typeof window === 'undefined') return;
  const rect = canvas.getBoundingClientRect();
  const w = rect.width;
  const h = rect.height;
  if (!w || !h) return;

  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const tw = Math.round(w * dpr);
  const th = Math.round(h * dpr);
  if (canvas.width !== tw || canvas.height !== th) {
    canvas.width = tw;
    canvas.height = th;
  }

  const ctx = canvas.getContext('2d');
  if (!ctx) return;

  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);

  const isCompact = props.size === 'compact';
  const pts = isCompact ? FIB_COMPACT : FIB_HERO;
  const cx = w / 2;
  const cy = h / 2;
  const baseR = Math.min(w, h) * 0.42;

  const mood = props.mood;
  const speed = mood === 'thinking' ? 1.55 : mood === 'speaking' ? 0.95 : mood === 'needs_human' ? 0.18 : 0.32;
  const ay = t * speed;
  const ax = 0.38 + Math.sin(t * 0.35) * 0.14;
  const cosY = Math.cos(ay);
  const sinY = Math.sin(ay);
  const cosX = Math.cos(ax);
  const sinX = Math.sin(ax);
  const contract = mood === 'thinking' ? 0.86 + 0.08 * Math.sin(t * 4.2) : 1.0;

  const projected = [];
  for (let i = 0; i < pts.length; i++) {
    const p = pts[i];
    const x1 = p.x * cosY - p.z * sinY;
    const z1 = p.x * sinY + p.z * cosY;
    const y2 = p.y * cosX - z1 * sinX;
    const z2 = p.y * sinX + z1 * cosX;
    const radial = mood === 'speaking' ? contract + 0.09 * Math.sin(t * 6.5 - p.y * 4.0) : contract;
    projected.push({
      x: cx + x1 * baseR * radial,
      y: cy + y2 * baseR * radial,
      z: z2,
    });
  }
  projected.sort((a, b) => a.z - b.z);

  const dotColor = getComputedStyle(canvas).color;
  const maxDot = isCompact ? 1.75 : 2.9;
  const minDot = isCompact ? 0.75 : 1.05;

  ctx.fillStyle = dotColor;
  for (let i = 0; i < projected.length; i++) {
    const d = projected[i];
    const depth = (d.z + 1) * 0.5;
    const rad = minDot + (maxDot - minDot) * depth;
    ctx.globalAlpha = 0.16 + 0.80 * Math.pow(depth, 1.35);
    ctx.beginPath();
    ctx.arc(d.x, d.y, rad, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.globalAlpha = 1;
}

function stopLoop() {
  if (rafId) {
    cancelAnimationFrame(rafId);
    rafId = 0;
  }
}

function isReducedMotion() {
  return Boolean(motionQuery && motionQuery.matches);
}

function tick(ts) {
  rafId = 0;
  if (typeof document !== 'undefined' && document.hidden) return;
  if (isReducedMotion()) {
    drawSphere(0);
    return;
  }
  if (!lastTs) lastTs = ts;
  const dt = Math.min(0.05, Math.max(0, (ts - lastTs) / 1000));
  lastTs = ts;
  simTime += dt;
  drawSphere(simTime);
  rafId = requestAnimationFrame(tick);
}

function ensureRunning() {
  if (typeof window === 'undefined') return;
  if (isReducedMotion()) {
    stopLoop();
    drawSphere(0);
    return;
  }
  if (typeof document !== 'undefined' && document.hidden) return;
  if (!rafId) {
    lastTs = 0;
    rafId = requestAnimationFrame(tick);
  }
}

function onVisibilityChange() {
  if (typeof document === 'undefined') return;
  if (document.hidden) {
    stopLoop();
  } else {
    ensureRunning();
  }
}

function onThemeOrMotionChange() {
  if (isReducedMotion()) {
    stopLoop();
    drawSphere(0);
  } else {
    drawSphere(simTime);
    ensureRunning();
  }
}

onMounted(() => {
  if (typeof window === 'undefined') return;
  if (typeof window.matchMedia === 'function') {
    motionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');
    motionQuery.addEventListener?.('change', onThemeOrMotionChange);
    colorQuery = window.matchMedia('(prefers-color-scheme: dark)');
    colorQuery.addEventListener?.('change', onThemeOrMotionChange);
  }
  document.addEventListener?.('visibilitychange', onVisibilityChange);
  if (typeof MutationObserver !== 'undefined' && document.documentElement) {
    themeObserver = new MutationObserver(() => drawSphere(simTime));
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme', 'class', 'style'],
    });
  }
  if (typeof ResizeObserver !== 'undefined' && canvasRef.value) {
    resizeObserver = new ResizeObserver(() => drawSphere(simTime));
    resizeObserver.observe(canvasRef.value);
  }
  drawSphere(simTime);
  ensureRunning();
});

onUnmounted(() => {
  stopLoop();
  document.removeEventListener?.('visibilitychange', onVisibilityChange);
  motionQuery?.removeEventListener?.('change', onThemeOrMotionChange);
  colorQuery?.removeEventListener?.('change', onThemeOrMotionChange);
  themeObserver?.disconnect();
  resizeObserver?.disconnect();
});

watch(() => [props.mood, props.size], () => {
  drawSphere(isReducedMotion() ? 0 : simTime);
  ensureRunning();
});

function onActivate(event) {
  if (!props.interactive) return;
  emit('activate', event);
}
</script>

<template>
  <button
    v-if="interactive"
    type="button"
    class="jarvis-orb"
    :class="[sizeClass, moodClass]"
    :aria-label="ariaLabel"
    @click="onActivate"
    @keydown.enter.prevent="onActivate"
    @keydown.space.prevent="onActivate"
  >
    <div class="orb-visual">
      <canvas ref="canvasRef" class="orb-canvas" aria-hidden="true"></canvas>
      <span
        v-if="badgeCount > 0"
        class="orb-badge"
        aria-hidden="true"
      >{{ badgeCount > 99 ? '99+' : badgeCount }}</span>
    </div>
  </button>
  <div
    v-else
    class="jarvis-orb"
    :class="[sizeClass, moodClass]"
    role="status"
    :aria-label="ariaLabel"
  >
    <div class="orb-visual">
      <canvas ref="canvasRef" class="orb-canvas" aria-hidden="true"></canvas>
      <span
        v-if="badgeCount > 0"
        class="orb-badge"
        aria-hidden="true"
      >{{ badgeCount > 99 ? '99+' : badgeCount }}</span>
    </div>
  </div>
</template>

<style scoped>
.jarvis-orb {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  border: none;
  padding: 0;
  margin: 0;
  cursor: default;
  outline: none;
  user-select: none;
  -webkit-tap-highlight-color: transparent;
}

button.jarvis-orb {
  cursor: pointer;
}

button.jarvis-orb:focus-visible {
  outline: 2px solid var(--accent-primary);
  outline-offset: 4px;
  border-radius: var(--radius-pill);
}

.orb-visual {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 100%;
}

/* Sizing */
.jarvis-orb.size-hero,
.jarvis-orb.orb-hero {
  width: 6.5rem;
  height: 6.5rem;
}

.jarvis-orb.size-compact,
.jarvis-orb.orb-compact {
  width: 2.125rem;
  height: 2.125rem;
}

/* Pure 3D Fibonacci Point Cloud */
.orb-canvas {
  width: 100%;
  height: 100%;
  display: block;
  color: var(--orb-dot-color, var(--orb-dot-base));
  transition: color 0.25s ease;
}

.jarvis-orb.mood-needs_human .orb-canvas,
.jarvis-orb.mood-needs-human .orb-canvas {
  color: var(--orb-dot-alert);
}

/* Semantic Attention Badge */
.orb-badge {
  position: absolute;
  top: -2px;
  right: -2px;
  min-width: 1.125rem;
  height: 1.125rem;
  padding: 0 0.3rem;
  border-radius: var(--radius-pill);
  background: var(--color-error);
  color: var(--text-on-accent);
  font-size: var(--text-2xs);
  font-weight: 700;
  line-height: 1.125rem;
  text-align: center;
  box-shadow: 0 0 0 1.5px var(--bg-primary);
  pointer-events: none;
  z-index: 2;
}

.jarvis-orb.size-compact .orb-badge,
.jarvis-orb.orb-compact .orb-badge {
  top: -4px;
  right: -4px;
  min-width: 0.875rem;
  height: 0.875rem;
  line-height: 0.875rem;
  padding: 0 0.2rem;
  font-size: 0.6rem;
}

/* Reduced Motion Fallback */
@media (prefers-reduced-motion: reduce) {
  .jarvis-orb,
  .jarvis-orb *,
  .orb-visual,
  .orb-canvas {
    animation: none !important;
    transition: none !important;
  }
}
</style>
