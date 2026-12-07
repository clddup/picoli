<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { formatDuration, savingsPercent, readableError } from '@engine/files.js';
import { createPreviewDialog } from '@engine/preview-dialog.js';
import type { QueueItem } from '../product-types';
const props = defineProps<{ item?: QueueItem; revision: number }>();
const emit = defineEmits<{
  previewFailed: [id: string];
  dimensions: [id: string, dimensions: { width: number; height: number }];
}>();
// Only copy the selected metadata, never proxy File/Blob contents or decode a batch.
const item = computed(() => (props.item ? { ...props.item, revision: props.revision } : undefined));
const visible = computed(() => Boolean(item.value?.sourceUrl && !item.value.previewFailed));
const saved = computed(() =>
  item.value?.blob ? savingsPercent(item.value.file.size, item.value.blob.size) : 0,
);
const zoomed = ref(false);
const split = ref(50);
const background = ref('checkerboard');
const comparison = ref<HTMLDivElement>();
const dialog = ref<HTMLDialogElement>();
const content = ref<HTMLDivElement>();
const home = ref<HTMLDivElement>();
const body = ref<HTMLDivElement>();
const trigger = ref<HTMLButtonElement>();
const closeButton = ref<HTMLButtonElement>();
let previewDialog: { open: () => void; close: () => void } | undefined;
let dragging = false;
const backgrounds = [
  { value: 'checkerboard', swatch: 'checker', label: '棋盘格背景' },
  { value: 'light', swatch: 'light', label: '白色背景' },
  { value: 'dark', swatch: 'dark', label: '深色背景' },
];
const comparisonStyle = computed(() => ({
  width: zoomed.value && item.value?.dimensions ? `${item.value.dimensions.width}px` : '100%',
  height: zoomed.value && item.value?.dimensions ? `${item.value.dimensions.height}px` : '100%',
  cursor: item.value?.blob && !zoomed.value ? 'ew-resize' : 'auto',
  touchAction: item.value?.blob && !zoomed.value ? 'pan-y' : 'auto',
}));
function drag(event: PointerEvent) {
  const rect = comparison.value?.getBoundingClientRect();
  if (rect?.width)
    split.value = Math.round(
      Math.max(0, Math.min(100, ((event.clientX - rect.left) / rect.width) * 100)),
    );
}
function pointerdown(event: PointerEvent) {
  if (event.button !== 0 || zoomed.value || !item.value?.blob) return;
  dragging = true;
  comparison.value?.setPointerCapture(event.pointerId);
  drag(event);
}
function imageError(event: Event) {
  const image = event.currentTarget as HTMLImageElement;
  if (item.value && image.getAttribute('src') === item.value.sourceUrl)
    emit('previewFailed', item.value.id);
}
function imageLoaded(event: Event) {
  const image = event.currentTarget as HTMLImageElement;
  if (
    item.value &&
    !item.value.dimensions &&
    image.getAttribute('src') === item.value.sourceUrl &&
    image.naturalWidth &&
    image.naturalHeight
  ) {
    emit('dimensions', item.value.id, { width: image.naturalWidth, height: image.naturalHeight });
  }
}
watch(
  () => props.item?.id,
  () => {
    zoomed.value = false;
    split.value = 50;
    dragging = false;
  },
);
watch(
  visible,
  (value) => {
    if (!value) previewDialog?.close();
  },
  { flush: 'post' },
);
onMounted(() => {
  // Move the existing comparison into a native dialog: no cloned images, new
  // object URLs, duplicate decodes, or re-compression when expanding the view.
  previewDialog = createPreviewDialog({
    dialog: dialog.value!,
    content: content.value!,
    home: home.value!,
    body: body.value!,
    trigger: trigger.value!,
    closeButton: closeButton.value!,
    root: document.documentElement,
    fallbackFocus: document.getElementById('drop-zone'),
    onOpen: () => {
      zoomed.value = false;
    },
  });
});
onBeforeUnmount(() => {
  previewDialog?.close();
  document.documentElement.classList.remove('preview-modal-open');
});
</script>

<template>
  <aside class="preview-panel panel" aria-labelledby="preview-heading">
    <div class="panel-heading">
      <div class="heading-label">
        <span class="panel-number">02</span>
        <h2 id="preview-heading">画质对比</h2>
      </div>
      <span id="preview-format" class="format-tag">{{
        item?.blob && item.converted
          ? `${item.format}→${item.resultFormat === 'JPG' ? 'JPEG' : item.resultFormat}`
          : (item?.format ?? '预览')
      }}</span>
    </div>
    <div id="preview-empty" class="preview-empty" :hidden="visible">
      <div class="viewfinder" aria-hidden="true">
        <div class="viewfinder-grid"></div>
        <span class="target-corner top-left"></span><span class="target-corner top-right"></span
        ><span class="target-corner bottom-left"></span
        ><span class="target-corner bottom-right"></span>
        <div class="target-image">
          <svg viewBox="0 0 64 64" fill="none">
            <rect x="10" y="12" width="44" height="40" rx="2"></rect>
            <path d="m11 44 15-15 12 12 7-8 9 11"></path>
            <circle cx="43" cy="23" r="4"></circle>
          </svg>
        </div>
        <span class="crosshair-x"></span><span class="crosshair-y"></span>
      </div>
      <span id="preview-state" class="preview-state">{{
        item?.previewFailed ? 'PREVIEW UNAVAILABLE' : 'AWAITING INPUT'
      }}</span>
      <h3>{{ item?.previewFailed ? '这张图片无法预览。' : '图像对比视窗' }}</h3>
      <p>
        {{
          item?.previewFailed
            ? item.error
              ? readableError(item.error)
              : '文件可能损坏，仍可尝试压缩。'
            : '选中队列里的图片，在这里对比原图与压缩结果。'
        }}
      </p>
    </div>
    <div id="preview-home" ref="home">
      <div id="preview-content" ref="content" :hidden="!visible">
        <div class="preview-toolbar">
          <span id="preview-name" :title="item?.file.name">{{ item?.file.name }}</span>
          <div class="preview-toolbar-actions">
            <button
              id="zoom"
              class="small-button"
              type="button"
              :disabled="!item?.dimensions"
              :title="zoomed ? '适应窗口查看整图' : '按原尺寸 100% 查看细节'"
              @click="zoomed = !zoomed"
            >
              {{ zoomed ? '适应窗口' : '100% 原尺寸' }}
            </button>
            <button
              id="expand-preview"
              ref="trigger"
              class="small-button expand-preview"
              type="button"
              :disabled="!visible"
              aria-haspopup="dialog"
              aria-controls="preview-dialog"
              aria-expanded="false"
            >
              <svg viewBox="0 0 20 20" fill="none" aria-hidden="true">
                <path d="M7 3H3v4m10-4h4v4M3 13v4h4m10-4v4h-4"></path></svg
              >放大对比
            </button>
          </div>
        </div>
        <div id="preview-scroller" class="preview-scroller" :class="background">
          <div
            id="comparison"
            ref="comparison"
            class="comparison"
            :style="comparisonStyle"
            @pointerdown="pointerdown"
            @pointermove="dragging && drag($event)"
            @pointerup="dragging = false"
            @pointercancel="dragging = false"
            @lostpointercapture="dragging = false"
          >
            <img
              id="original-image"
              :src="visible ? item?.sourceUrl : undefined"
              alt="原图"
              @error="imageError"
              @load="imageLoaded"
            />
            <img
              id="result-image"
              class="result-image"
              :src="visible ? item?.resultUrl : undefined"
              alt="压缩结果"
              :hidden="!item?.blob"
              :style="{ clipPath: `inset(0 ${100 - split}% 0 0)` }"
            />
            <div
              id="split-line"
              class="split-line"
              :hidden="!item?.blob"
              :style="{ left: `${split}%` }"
            >
              <span aria-hidden="true">↔</span>
            </div>
          </div>
        </div>
        <div id="compare-controls" class="compare-controls" :hidden="!item?.blob">
          <div class="compare-labels"><span>压缩后</span><span>原图</span></div>
          <input
            id="compare"
            v-model.number="split"
            type="range"
            min="0"
            max="100"
            :style="{ '--fill': `${split}%` }"
            aria-label="调整原图与压缩结果的分界位置"
          />
        </div>
        <div class="preview-options">
          <div class="background-picker" role="group" aria-label="透明图片预览背景">
            <button
              v-for="option in backgrounds"
              :key="option.value"
              class="background-swatch"
              :class="`swatch-${option.swatch}`"
              type="button"
              :data-background="option.value"
              :aria-label="option.label"
              :aria-pressed="background === option.value"
              @click="background = option.value"
            ></button>
          </div>
          <span id="preview-dimensions">{{
            item?.dimensions
              ? `${item.dimensions.width} × ${item.dimensions.height} px`
              : '尺寸未知 · 将单张处理'
          }}</span>
        </div>
        <div
          id="result-info"
          class="result-info"
          :class="{ error: item?.status === 'error' }"
          :title="item?.error"
        >
          <template v-if="item?.blob"
            ><strong>{{ saved > 0 ? `体积减少 ${saved.toFixed(1)}%` : '体积未减少' }}</strong
            ><span
              >强度 {{ item.usedStrength }} · {{ formatDuration(item.milliseconds ?? 0) }}</span
            ></template
          >
          <span v-else>{{
            item?.error
              ? readableError(item.error)
              : item?.status === 'running'
                ? '正在本地处理，页面可以继续操作。'
                : '压缩后可拖动分界，查看差异。'
          }}</span>
        </div>
      </div>
    </div>
    <div class="preview-footnote">
      <span aria-hidden="true">⌗</span> 默认保持原格式；尺寸不变，透明 PNG 保留 Alpha。
    </div>
  </aside>
  <dialog
    id="preview-dialog"
    ref="dialog"
    class="preview-dialog"
    aria-labelledby="preview-dialog-title"
    aria-describedby="preview-dialog-hint"
  >
    <div class="preview-dialog-heading">
      <div>
        <span class="dialog-eyebrow">DETAIL VIEW</span>
        <h2 id="preview-dialog-title">放大对比</h2>
        <p id="preview-dialog-hint">拖动分界线对比 · 切换原尺寸查看细节</p>
      </div>
      <button
        id="close-preview"
        ref="closeButton"
        class="small-button close-preview"
        type="button"
        aria-label="关闭放大对比"
        autofocus
      >
        <span class="close-shortcut" aria-hidden="true">Esc</span>关闭<span aria-hidden="true"
          >×</span
        >
      </button>
    </div>
    <div id="preview-dialog-body" ref="body" class="preview-dialog-body"></div>
  </dialog>
</template>
