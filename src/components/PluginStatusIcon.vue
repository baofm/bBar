<script setup lang="ts">
import type { PluginLoadingAnimation } from '../types'

withDefaults(defineProps<{ loading: boolean; animation?: PluginLoadingAnimation }>(), { animation: 'orbit' })
</script>

<template>
  <span class="plugin-status-icon" :class="{ 'is-loading': loading }" :data-animation="animation" :aria-busy="loading">
    <slot />
    <Transition name="plugin-loading" appear>
      <span v-if="loading" :key="animation" class="plugin-loading-effect" :class="`plugin-loading-${animation}`" aria-hidden="true">
        <span class="plugin-loading-motion" />
      </span>
    </Transition>
  </span>
</template>

<style scoped>
.plugin-status-icon { position: relative; display: inline-grid; place-items: center; flex-shrink: 0; width: 44px; height: 44px; isolation: isolate; }
.plugin-status-icon :deep(.command-icon), .plugin-status-icon :deep(.brand-mark) { grid-area: 1 / 1; }
.plugin-status-icon :deep(.brand-mark) { width: 44px; height: 44px; }
.plugin-loading-effect { position: absolute; inset: 0; border-radius: 50%; pointer-events: none; }
.plugin-loading-motion { position: absolute; inset: 0; border-radius: inherit; }
/* Only the decoration waits. A fast load can finish without flashing a full-strength frame. */
.plugin-loading-enter-from { opacity: 0; }
.plugin-loading-enter-active { transition: opacity 140ms ease-in-out 40ms; }
/* Start fading at the current opacity as soon as Vue interrupts an entrance. */
.plugin-loading-leave-active { opacity: 0; transition: opacity 120ms cubic-bezier(.2, 0, .2, 1); }

/* Rotate the light inside a stationary ring so the thin edges stay aligned at fractional DPI. */
.plugin-loading-orbit {
  padding: 2px;
  mask: linear-gradient(#fff 0 0) content-box, linear-gradient(#fff 0 0);
  mask-composite: exclude;
}
.plugin-loading-orbit .plugin-loading-motion {
  inset: -2px;
  background: conic-gradient(transparent 210deg, color-mix(in srgb, var(--accent) 22%, transparent) 266deg, var(--accent) 328deg, color-mix(in srgb, var(--accent) 65%, white) 343deg, transparent 360deg);
  animation: plugin-orbit 1.2s linear infinite;
}
@keyframes plugin-orbit { to { transform: rotate(360deg); } }

.plugin-loading-pulse { z-index: -1; }
.plugin-loading-pulse .plugin-loading-motion { inset: 2px; border: 1px solid color-mix(in srgb, var(--accent) 50%, transparent); background: radial-gradient(circle, transparent 48%, color-mix(in srgb, var(--accent) 24%, transparent) 75%, transparent); box-shadow: 0 0 8px 1px color-mix(in srgb, var(--accent) 24%, transparent); animation: plugin-pulse 1.6s ease-in-out infinite; }
@keyframes plugin-pulse { 0%, 100% { opacity: .35; transform: scale(.95); } 50% { opacity: .9; transform: scale(1.04); } }

.plugin-loading-sweep { inset: 4px; overflow: hidden; }
.plugin-loading-sweep .plugin-loading-motion {
  inset: -30%;
  border-radius: 0;
  background: linear-gradient(115deg, transparent 36%, color-mix(in srgb, var(--accent) 30%, transparent) 45%, color-mix(in srgb, var(--accent) 35%, white) 50%, color-mix(in srgb, var(--accent) 30%, transparent) 55%, transparent 64%);
  animation: plugin-sweep 1.55s linear -180ms infinite;
}
@keyframes plugin-sweep {
  0% { opacity: 0; transform: translateX(-50%); }
  25%, 75% { opacity: .65; }
  100% { opacity: 0; transform: translateX(50%); }
}

.plugin-loading-line { inset: auto 9px 0; height: 2px; overflow: hidden; border-radius: 2px; background: color-mix(in srgb, var(--accent) 14%, transparent); }
.plugin-loading-line .plugin-loading-motion {
  right: auto;
  width: 68%;
  background: linear-gradient(90deg, transparent, var(--accent) 55%, color-mix(in srgb, var(--accent) 65%, white) 75%, transparent);
  animation: plugin-line 1.25s linear -110ms infinite;
}
@keyframes plugin-line {
  0% { opacity: 0; transform: translateX(-100%); }
  20%, 75% { opacity: 1; }
  100% { opacity: 0; transform: translateX(150%); }
}

@media (prefers-reduced-motion: reduce) {
  .plugin-loading-effect .plugin-loading-motion { animation: none; }
  .plugin-loading-pulse .plugin-loading-motion { opacity: .55; }
  .plugin-loading-sweep .plugin-loading-motion { opacity: .35; }
  .plugin-loading-line .plugin-loading-motion { left: 20%; }
  .plugin-loading-enter-active, .plugin-loading-leave-active { transition: none; }
}
</style>
