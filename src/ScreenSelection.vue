<script setup lang="ts">
import { computed, ref, shallowRef, onMounted, onUnmounted } from 'vue'
import { invoke } from '@tauri-apps/api/core'

type ColorPreview = { x: number; y: number; pixels: [number, number, number][] }
const params = new URLSearchParams(location.search)
const id = params.get('request')!
const isColor = params.get('mode') === 'color'
const start = ref<{ x: number; y: number }>()
const end = ref({ x: 0, y: 0 })
const sending = ref(false)
const preview = shallowRef<ColorPreview | null>(null)
const previewElement = ref<HTMLDivElement>()
const pixelCanvas = ref<HTMLCanvasElement>()
let cursor: { x: number; y: number } | null = null
let pixelContext: CanvasRenderingContext2D | null = null
let pixelImage: ImageData | undefined
let previewHeight = 182
let resizeObserver: ResizeObserver | undefined
const rawPointer = isColor && 'onpointerrawupdate' in window
const error = ref('')
let disposed = false
let pointerKnown = false
let reading = false
let frame = 0
let timer: ReturnType<typeof setTimeout> | undefined
const rect = computed(() => start.value ? {
  x: Math.min(start.value.x, end.value.x), y: Math.min(start.value.y, end.value.y),
  width: Math.abs(start.value.x - end.value.x), height: Math.abs(start.value.y - end.value.y),
} : null)
const color = computed(() => preview.value?.pixels[40])
const hex = computed(() => color.value ? '#' + color.value.map(v => v.toString(16).padStart(2, '0')).join('').toUpperCase() : '')
const rgb = computed(() => color.value ? `rgb(${color.value.join(', ')})` : '')
function placePreview(point: { x: number; y: number } | null) {
  cursor = point
  const element = previewElement.value
  if (!element) return
  if (!point || !preview.value || sending.value) { element.style.visibility = 'hidden'; return }
  const { x, y } = point
  const width = 142, height = previewHeight, gap = 12
  const left = Math.max(4, Math.min(innerWidth - width - 4, x + gap + width < innerWidth ? x + gap : x - width - gap))
  const top = Math.max(4, Math.min(innerHeight - height - 4, y + gap + height < innerHeight ? y + gap : y - height - gap))
  // Keep pointer handling outside Vue's render queue and the pixel read loop.
  element.style.transform = `translate3d(${left}px, ${top}px, 0)`
  element.style.visibility = 'visible'
}
function colorPointer(event: PointerEvent) {
  if (sending.value || disposed) return
  const latest = event.getCoalescedEvents?.().at(-1) ?? event
  pointerKnown = true
  const { clientX: x, clientY: y } = latest
  placePreview(x >= 0 && y >= 0 && x < innerWidth && y < innerHeight ? { x, y } : null)
}
function rawMove(event: Event) { if (event instanceof PointerEvent) colorPointer(event) }
function drawPixels(value: ColorPreview) {
  if (!pixelContext || !pixelImage) return
  value.pixels.forEach((pixel, index) => {
    pixelImage!.data.set([pixel[0], pixel[1], pixel[2], 255], index * 4)
  })
  pixelContext.putImageData(pixelImage, 0, 0)
}

function scheduleColor(delay = 0) {
  clearTimeout(timer)
  cancelAnimationFrame(frame)
  if (disposed || sending.value) return
  if (delay) timer = setTimeout(() => scheduleColor(), delay)
  else frame = requestAnimationFrame(() => { void refreshColor() })
}
async function refreshColor() {
  if (disposed || sending.value || reading) return
  reading = true
  try {
    const value = await invoke<ColorPreview | null>('preview_screen_color', { id })
    if (!disposed && !sending.value) {
      // Bootstrap before the first pointer event. Delayed screen reads must
      // never move the magnifier back to an older cursor position after that.
      if (!pointerKnown) cursor = value && { x: value.x, y: value.y }
      if (value) { drawPixels(value); preview.value = value }
      placePreview(cursor)
      error.value = ''
    }
  } catch (cause) {
    if (!disposed && !sending.value) { preview.value = null; placePreview(cursor); error.value = `取色预览失败：${String(cause)}` }
  } finally {
    reading = false
    // One read in flight, at most one per frame; no fixed delay after each read.
    scheduleColor(error.value ? 250 : 0)
  }
}

async function finish(rectangle: number[] | null) {
  if (sending.value) return
  sending.value = true
  placePreview(cursor)
  clearTimeout(timer)
  cancelAnimationFrame(frame)
  try { await invoke('finish_screen_selection', { id, rectangle }) }
  catch (cause) {
    sending.value = false
    error.value = String(cause)
    if (isColor) scheduleColor(250)
  }
}
function down(event: PointerEvent) {
  if (event.button !== 0 || isColor) return
  start.value = { x: event.clientX, y: event.clientY }
  end.value = start.value
  ;(event.currentTarget as HTMLElement).setPointerCapture(event.pointerId)
}
function move(event: PointerEvent) {
  if (isColor) { if (!rawPointer) colorPointer(event); return }
  end.value = { x: Math.max(0, Math.min(innerWidth, event.clientX)), y: Math.max(0, Math.min(innerHeight, event.clientY)) }
}
function enter(event: PointerEvent) { if (isColor) colorPointer(event) }
function leave() { if (isColor) { pointerKnown = true; placePreview(null) } }
function up(event: PointerEvent) {
  // A right-button release must never race the contextmenu cancellation.
  if (event.button !== 0) return
  if (isColor) { void finish([event.clientX, event.clientY, 0, 0]); return }
  move(event)
  const value = rect.value
  if (value && value.width > 1 && value.height > 1) void finish([value.x, value.y, value.width, value.height])
  else start.value = undefined
}
function key(event: KeyboardEvent) {
  if (event.key === 'Escape') { event.preventDefault(); void finish(null) }
}
onMounted(() => {
  document.documentElement.classList.add('screen-selection')
  addEventListener('keydown', key)
  if (isColor) {
    pixelContext = pixelCanvas.value?.getContext('2d', { alpha: false }) ?? null
    pixelImage = pixelContext?.createImageData(9, 9)
    if (previewElement.value) {
      previewHeight = previewElement.value.offsetHeight
      resizeObserver = new ResizeObserver(() => {
        previewHeight = previewElement.value?.offsetHeight ?? previewHeight
        placePreview(cursor)
      })
      resizeObserver.observe(previewElement.value)
    }
    if (rawPointer) document.addEventListener('pointerrawupdate', rawMove, { passive: true })
    void refreshColor()
  }
})
onUnmounted(() => {
  disposed = true
  clearTimeout(timer)
  cancelAnimationFrame(frame)
  resizeObserver?.disconnect()
  document.removeEventListener('pointerrawupdate', rawMove)
  removeEventListener('keydown', key)
})
</script>

<template>
  <div class="screen-overlay" :class="{ 'color-overlay': isColor }" @pointerdown="down" @pointerenter="enter" @pointermove="move" @pointerleave="leave" @pointerup="up" @contextmenu.prevent="finish(null)">
    <div class="screen-hint">{{ error || (isColor ? '左键取色 · 右键 / Esc 取消' : '按住鼠标拖动，选择截图区域 · Esc 取消') }}</div>
    <div v-if="isColor" ref="previewElement" class="color-preview">
      <div class="color-grid" aria-hidden="true"><canvas ref="pixelCanvas" width="9" height="9" /><span class="color-center" /></div>
      <div class="color-values"><i :style="{ backgroundColor: hex }" /><strong>{{ hex }}</strong><span>{{ rgb }}</span></div>
    </div>
    <div v-if="!isColor && rect" class="screen-rectangle" :style="{ left: rect.x + 'px', top: rect.y + 'px', width: rect.width + 'px', height: rect.height + 'px' }"><span>{{ Math.round(rect.width) }} × {{ Math.round(rect.height) }}</span></div>
  </div>
</template>

<style>
html.screen-selection,html.screen-selection body,html.screen-selection #app{background:transparent!important;margin:0;overflow:hidden;border:0;border-radius:0}
.screen-overlay{position:fixed;inset:0;cursor:crosshair;background:rgba(0,0,0,.10);user-select:none}
.screen-hint{position:absolute;top:22px;left:50%;transform:translateX(-50%);padding:10px 18px;border-radius:8px;background:#222;color:#fff;font-size:14px;pointer-events:none}
.screen-rectangle{position:absolute;border:2px solid #71a6ff;background:rgba(255,255,255,.03);box-shadow:0 0 0 99999px rgba(0,0,0,.18);pointer-events:none}
.screen-rectangle span{position:absolute;top:-26px;left:0;background:#222;color:white;padding:3px 8px;white-space:nowrap}
.color-overlay{background:transparent}
.color-preview{position:absolute;left:0;top:0;visibility:hidden;contain:layout paint;will-change:transform;width:142px;box-sizing:border-box;padding:7px;border:1px solid #555;border-radius:7px;background:#212121;color:#fafafa;pointer-events:none;font-family:Consolas,monospace;box-shadow:0 2px 6px #0004}
.color-grid{position:relative;width:126px;height:126px;overflow:hidden;border-radius:2px}
.color-grid canvas{display:block;width:100%;height:100%;image-rendering:pixelated}
.color-grid::after{content:'';position:absolute;inset:0;background:repeating-linear-gradient(to right,transparent 0 13px,#80808066 13px 14px),repeating-linear-gradient(to bottom,transparent 0 13px,#80808066 13px 14px)}
.color-grid .color-center{position:absolute;left:56px;top:56px;width:14px;height:14px;outline:2px solid white;outline-offset:-2px;box-shadow:inset 0 0 0 3px #222;z-index:1}
.color-values{display:grid;grid-template-columns:14px 1fr;gap:2px 6px;padding-top:6px;font-size:12px;line-height:16px;white-space:nowrap}
.color-values i{align-self:center;width:12px;height:12px;border:1px solid #fff8;border-radius:2px}
.color-values strong{font-size:13px}
.color-values span{grid-column:1/-1;font-size:11px;color:#ddd}
</style>
