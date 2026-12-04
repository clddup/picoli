<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import type { ToolKind } from '../product-types';
defineProps<{ kind: ToolKind }>();
const emit = defineEmits<{ files: [files: File[]] }>();
const input = ref<HTMLInputElement>();
const zone = ref<HTMLButtonElement>();
const dragging = ref(false);
function changed(event: Event) {
  const target = event.target as HTMLInputElement;
  if (target.files?.length) emit('files', Array.from(target.files));
  target.value = '';
}
function dragover(event: DragEvent) {
  if (event.dataTransfer?.types.includes('Files')) {
    event.preventDefault();
    dragging.value = true;
  }
}
function dragleave(event: DragEvent) {
  if (!event.relatedTarget) dragging.value = false;
}
function drop(event: DragEvent) {
  if (!event.dataTransfer?.types.includes('Files')) return;
  event.preventDefault();
  dragging.value = false;
  if (event.dataTransfer.files.length) emit('files', Array.from(event.dataTransfer.files));
}
function pointermove(event: PointerEvent) {
  if (!zone.value || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const bounds = zone.value.getBoundingClientRect();
  zone.value.style.setProperty('--pointer-x', `${event.clientX - bounds.left}px`);
  zone.value.style.setProperty('--pointer-y', `${event.clientY - bounds.top}px`);
}
function pointerleave() {
  zone.value?.style.removeProperty('--pointer-x');
  zone.value?.style.removeProperty('--pointer-y');
}
onMounted(() => {
  window.addEventListener('dragover', dragover);
  window.addEventListener('dragleave', dragleave);
  window.addEventListener('drop', drop);
});
onBeforeUnmount(() => {
  window.removeEventListener('dragover', dragover);
  window.removeEventListener('dragleave', dragleave);
  window.removeEventListener('drop', drop);
});
</script>

<template>
  <input
    id="file-input"
    ref="input"
    type="file"
    :accept="
      kind === 'word'
        ? '.docx,application/vnd.openxmlformats-officedocument.wordprocessingml.document'
        : 'image/jpeg,image/png,.jpg,.jpeg,.png'
    "
    multiple
    hidden
    @change="changed"
  />
  <button
    id="drop-zone"
    ref="zone"
    class="drop-zone"
    :class="{ dragging }"
    type="button"
    @click="input?.click()"
    @pointermove="pointermove"
    @pointerleave="pointerleave"
  >
    <span class="drop-reticle" aria-hidden="true"></span>
    <span v-if="kind === 'word'" class="word-upload-symbol" aria-hidden="true"
      >W<span>↓</span></span
    >
    <span v-else class="upload-icon" aria-hidden="true"
      ><svg viewBox="0 0 32 32" fill="none">
        <rect x="5" y="7" width="22" height="20" rx="2"></rect>
        <path d="m9 22 5-5 4 4 3-3 6 6M16 3v10m-4-6 4-4 4 4"></path></svg
    ></span>
    <strong
      >拖入{{ kind === 'word' ? ' Word' : '图片' }}，或<span class="choose-link"
        >选择{{ kind === 'word' ? '文档' : '文件' }} <span aria-hidden="true">↗</span></span
      ></strong
    >
    <span class="drop-note">{{
      kind === 'word'
        ? '仅 .docx · 支持批量 · 大文档分批处理图片'
        : 'JPG / PNG · 支持批量处理 · 自动适配大图'
    }}</span>
    <span class="drop-caption" aria-hidden="true"
      >DROP {{ kind === 'word' ? 'DOCUMENTS' : 'FILES' }} TO INITIALIZE</span
    >
  </button>
</template>

<style scoped lang="scss">
.word-upload-symbol {
  position: relative;
  display: grid;
  place-items: center;
  width: 43px;
  height: 48px;
  border: 1px solid #689bea;
  border-radius: 4px;
  background: #153463;
  color: #d2e8ff;
  font: 25px var(--mono);
}
.word-upload-symbol > span {
  position: absolute;
  right: -9px;
  bottom: -5px;
  font-size: 17px;
  color: #8ce5ff;
}
</style>
