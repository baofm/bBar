<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'

const props = withDefaults(defineProps<{
  pageKey: string
  pageOrder?: readonly string[]
  scrollable?: boolean
  appear?: boolean
}>(), { scrollable: false, appear: true })
const viewport = ref<HTMLElement>()
const surface = ref<HTMLElement>()
const positions = new Map<string, number>()
const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)')
let animation: Animation | undefined
let interruptedFrame: { opacity: string; transform: string } | undefined

function entryTransform(previous?: string) {
  if (previous) {
    const from = previous.split('/')
    const to = props.pageKey.split('/')
    if (from[0] === to[0] && from.length !== to.length) {
      return `translateX(${to.length > from.length ? 12 : -12}px)`
    }
    const fromIndex = props.pageOrder?.indexOf(previous) ?? -1
    const toIndex = props.pageOrder?.indexOf(props.pageKey) ?? -1
    if (fromIndex >= 0 && toIndex >= 0 && fromIndex !== toIndex) {
      return `translateX(${toIndex > fromIndex ? 8 : -8}px)`
    }
  }
  return 'translateY(6px)'
}

function reveal(previous?: string) {
  const element = surface.value
  const interrupted = !!interruptedFrame
  const from = interruptedFrame ?? { opacity: .8, transform: entryTransform(previous) }
  interruptedFrame = undefined
  animation?.cancel()
  if (!element || reducedMotion.matches || document.hidden) return
  const next = element.animate([
    from,
    { opacity: 1, transform: 'none' },
  ], { duration: interrupted ? 160 : 200, easing: 'cubic-bezier(.2, .8, .2, 1)' })
  animation = next
  const clear = () => { if (animation === next) animation = undefined }
  next.onfinish = clear
  next.oncancel = clear
}

watch(() => props.pageKey, (_, previous) => {
  // Capture before Vue replaces the old page, while its visible animation frame
  // is still available. The next page continues from that frame.
  const current = surface.value && animation?.playState === 'running'
    ? getComputedStyle(surface.value) : undefined
  interruptedFrame = current ? { opacity: current.opacity, transform: current.transform } : undefined
  if (props.scrollable && viewport.value) positions.set(previous, viewport.value.scrollTop)
}, { flush: 'pre' })
watch(() => props.pageKey, (_, previous) => {
  if (props.scrollable && viewport.value) viewport.value.scrollTop = positions.get(props.pageKey) ?? 0
  reveal(previous)
}, { flush: 'post' })

function motionChanged() { if (reducedMotion.matches) animation?.cancel() }
onMounted(() => {
  reducedMotion.addEventListener('change', motionChanged)
  if (props.appear) reveal()
})
onBeforeUnmount(() => {
  animation?.cancel()
  reducedMotion.removeEventListener('change', motionChanged)
})
</script>

<template>
  <div ref="viewport" class="page-viewport" :data-page="pageKey">
    <!-- Reusing an animated container for a new page can leave WebView2's hit
         regions on the old subtree. Keep the scroller, replace the page layer. -->
    <div :key="pageKey" ref="surface" class="page-surface"><slot /></div>
  </div>
</template>
