<script setup>
defineProps({
  checked: {
    type: Boolean,
    default: false,
  },
  disabled: {
    type: Boolean,
    default: false,
  },
  label: {
    type: String,
    default: '',
  },
});

const emit = defineEmits(['toggle']);
</script>

<template>
  <button
    type="button"
    role="switch"
    class="bob-switch"
    :class="{ on: checked }"
    :aria-checked="checked"
    :aria-label="label"
    :disabled="disabled"
    @click.stop="emit('toggle')"
  >
    <span class="bob-switch-track" aria-hidden="true">
      <span class="bob-switch-thumb"></span>
    </span>
  </button>
</template>

<style scoped>
.bob-switch {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 2.75rem;
  min-height: 2.75rem;
  padding: 0;
  border: 0;
  background: transparent;
  cursor: pointer;
  flex-shrink: 0;
}
.bob-switch:disabled {
  opacity: 0.45;
  cursor: default;
}
.bob-switch:focus-visible .bob-switch-track {
  outline: 2px solid var(--accent-primary);
  outline-offset: 2px;
}
.bob-switch-track {
  position: relative;
  display: inline-flex;
  align-items: center;
  width: 2.75rem;
  height: 1.55rem;
  border-radius: var(--radius-pill);
  border: 1px solid var(--line);
  background: var(--bg-track, var(--bg-secondary));
  transition: background 0.16s ease, border-color 0.16s ease;
}
.bob-switch.on .bob-switch-track {
  background: var(--accent-primary);
  border-color: var(--accent-primary);
}
.bob-switch-thumb {
  position: absolute;
  top: 50%;
  left: 0.16rem;
  width: 1.15rem;
  height: 1.15rem;
  border-radius: var(--radius-pill);
  background: var(--bg-primary);
  box-shadow: var(--shadow-sm);
  transform: translateY(-50%);
  transition: transform 0.16s ease, background 0.16s ease;
}
.bob-switch.on .bob-switch-thumb {
  transform: translate(1.22rem, -50%);
  background: var(--text-on-accent);
}
</style>
