<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { CircleAlert, LoaderCircle, X } from '@lucide/vue'
import type { ImagePreviewInfo } from './types'

type PreviewAction = 'rotate-left' | 'rotate-right' | 'copy' | 'show-main'
const info = ref<ImagePreviewInfo>()
const imageUrl = ref('')
const loading = ref(true)
const busy = ref(false)
const error = ref('')
let unlistenMenu: UnlistenFn | undefined
let disposed = false

function showError(reason: unknown) {
  error.value = reason instanceof Error ? reason.message : String(reason)
}

async function readImage(metadata: ImagePreviewInfo) {
  const bytes = await invoke<ArrayBuffer>('read_image_preview')
  if (disposed) return
  const previous = imageUrl.value
  imageUrl.value = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }))
  info.value = metadata
  await nextTick()
  if (previous) URL.revokeObjectURL(previous)
}

async function act(action: PreviewAction) {
  if (busy.value || loading.value) return
  busy.value = true
  error.value = ''
  try {
    const metadata = await invoke<ImagePreviewInfo>('preview_image_action', { action })
    if (action === 'rotate-left' || action === 'rotate-right') await readImage(metadata)
  } catch (reason) { showError(reason) }
  finally { busy.value = false }
}

async function closePreview() {
  try {
    await invoke('preview_image_action', { action: 'close' })
  }
  catch (reason) { showError(reason) }
}

function drag(event: MouseEvent) {
  if (event.button !== 0) return
  event.preventDefault()
  void invoke('preview_image_action', { action: 'drag' }).catch(showError)
}

function openMenu(event: MouseEvent) {
  event.preventDefault()
  if (busy.value) return
  void invoke('show_image_preview_menu', { x: event.clientX, y: event.clientY }).catch(showError)
}

function handleKey(event: KeyboardEvent) {
  if (event.isComposing || event.repeat) return
  if (event.key === 'Escape') {
    event.preventDefault()
    void closePreview()
  } else if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
    event.preventDefault()
    if (!busy.value) void invoke('show_image_preview_menu', { x: null, y: null }).catch(showError)
  }
}

function releaseImage() {
  disposed = true
  if (imageUrl.value) URL.revokeObjectURL(imageUrl.value)
}

onMounted(async () => {
  window.addEventListener('keydown', handleKey)
  window.addEventListener('pagehide', releaseImage, { once: true })
  try {
    const unlisten = await listen<string>('image-preview-menu', event => {
      switch (event.payload) {
        case 'rotate-left':
        case 'rotate-right':
        case 'copy':
        case 'show-main':
          void act(event.payload)
          break
        case 'close':
          void closePreview()
          break
      }
    })
    if (disposed) {
      unlisten()
      return
    }
    unlistenMenu = unlisten
    await readImage(await invoke<ImagePreviewInfo>('get_image_preview'))
  } catch (reason) { showError(reason) }
  finally { loading.value = false }
})

onBeforeUnmount(() => {
  releaseImage()
  window.removeEventListener('keydown', handleKey)
  window.removeEventListener('pagehide', releaseImage)
  unlistenMenu?.()
})
</script>

<template>
  <main class="image-preview" aria-label="图片悬浮预览" :aria-busy="loading || busy" @contextmenu="openMenu">
    <img v-if="imageUrl" class="image-preview-content" :src="imageUrl" :alt="`图片预览，${info?.width} × ${info?.height}`" draggable="false" @mousedown="drag" @error="error = '图片未能显示，请关闭后重新预览。'" />
    <div v-else-if="loading" class="image-preview-loading" role="status"><LoaderCircle class="spin" :size="20" /><span>正在读取图片…</span></div>
    <div v-if="error" class="image-preview-error" role="alert" @mousedown.stop>
      <CircleAlert :size="15" /><span>{{ error }}</span>
      <button class="icon-button small" aria-label="关闭图片预览" title="关闭图片预览" @click="closePreview"><X :size="15" /></button>
    </div>
  </main>
</template>

<style scoped>
.image-preview { position: relative; width: 100%; height: 100%; overflow: hidden; background: var(--surface); }
.image-preview-content { display: block; width: 100%; height: 100%; object-fit: contain; user-select: none; cursor: default; }
.image-preview-loading { display: flex; align-items: center; justify-content: center; gap: 8px; width: 100%; height: 100%; color: var(--muted); font-size: 12px; }
.image-preview-error { position: absolute; left: 6px; right: 6px; bottom: 6px; display: flex; align-items: center; gap: 7px; max-height: calc(100% - 12px); padding: 6px 8px; overflow: auto; border: 1px solid var(--line); border-radius: 6px; background: var(--surface-raised); color: var(--danger); font-size: 12px; line-height: 1.5; }
.image-preview-error > span { flex: 1; overflow-wrap: anywhere; }
</style>
