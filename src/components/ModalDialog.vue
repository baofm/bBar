<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { X } from '@lucide/vue'

const props = defineProps<{ title: string; busy?: boolean }>()
const emit = defineEmits<{ close: [] }>()
const dialog = ref<HTMLDialogElement>()

onMounted(() => dialog.value?.showModal())

function cancel(event: Event) {
  event.preventDefault()
  if (!props.busy) emit('close')
}
</script>

<template>
  <Teleport to="body">
    <dialog ref="dialog" class="modal" aria-labelledby="modal-title" @cancel="cancel">
      <div class="modal-heading">
        <h2 id="modal-title">{{ title }}</h2>
        <button class="icon-button" aria-label="关闭对话框" :disabled="busy" @click="emit('close')"><X :size="17" /></button>
      </div>
      <div class="modal-body" tabindex="0" role="region" aria-labelledby="modal-title"><slot /></div>
      <div class="modal-actions"><slot name="actions" /></div>
    </dialog>
  </Teleport>
</template>
