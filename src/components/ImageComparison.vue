<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { formatDuration, savingsPercent, readableError } from '@engine/files.js';
import { DialogTrigger, RadioGroupItem, RadioGroupRoot, Toggle } from 'reka-ui';
import PercentSlider from './PercentSlider.vue';
import PreviewDialog from './PreviewDialog.vue';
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
    <PreviewDialog :available="visible" @expand="zoomed = false">
      <div id="preview-content" :hidden="!visible">
        <div class="preview-toolbar">
          <span id="preview-name" :title="item?.file.name">{{ item?.file.name }}</span>
          <div class="preview-toolbar-actions">
            <Toggle
              id="zoom"
              v-model="zoomed"
              class="small-button"
              type="button"
              :disabled="!item?.dimensions"
              :title="zoomed ? '适应窗口查看整图' : '按原尺寸 100% 查看细节'"
            >
              {{ zoomed ? '适应窗口' : '100% 原尺寸' }}
            </Toggle>
            <DialogTrigger
              id="expand-preview"
              class="small-button expand-preview"
              :disabled="!visible"
            >
              <svg viewBox="0 0 20 20" fill="none" aria-hidden="true">
                <path d="M7 3H3v4m10-4h4v4M3 13v4h4m10-4v4h-4"></path></svg
              >放大对比
            </DialogTrigger>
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
          <PercentSlider id="compare" v-model="split" aria-label="调整原图与压缩结果的分界位置" />
        </div>
        <div class="preview-options">
          <RadioGroupRoot
            v-model="background"
            orientation="horizontal"
            class="background-picker"
            aria-label="透明图片预览背景"
          >
            <RadioGroupItem
              v-for="option in backgrounds"
              :key="option.value"
              class="background-swatch"
              :class="`swatch-${option.swatch}`"
              :value="option.value"
              :data-background="option.value"
              :aria-label="option.label"
            />
          </RadioGroupRoot>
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
    </PreviewDialog>
    <div class="preview-footnote">
      <span aria-hidden="true">⌗</span> 默认保持原格式；尺寸不变，透明 PNG 保留 Alpha。
    </div>
  </aside>
</template>
