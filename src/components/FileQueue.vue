<script setup lang="ts">
import { formatBytes, savingsPercent, readableError } from '@engine/files.js';
import { documentPhase, type QueueItem, type ToolKind } from '../product-types';
defineProps<{ items: QueueItem[]; selectedId: string | null; kind: ToolKind; revision: number }>();
const emit = defineEmits<{
  select: [id: string];
  remove: [id: string];
  download: [item: QueueItem];
  previewFailed: [id: string];
}>();
function statusLabel(item: QueueItem, kind: ToolKind) {
  if (item.status === 'running')
    return kind === 'word'
      ? `${documentPhase(item.progress)} · ${item.progress?.processed ?? 0}/${item.imageCount ?? 0}`
      : item.phase === 'loading'
        ? '加载中'
        : item.phase === 'long-running'
          ? '大图处理中'
          : '压缩中';
  return {
    inspecting: kind === 'word' ? '检查文档' : '检查图片',
    ready: kind === 'word' ? `${item.imageCount ?? 0} 张 JPG / PNG` : '等待处理',
    cancelled: '已停止',
    error: '未完成',
    done: '处理完成',
  }[item.status];
}
</script>

<template>
  <div
    id="file-list"
    class="file-list"
    :aria-label="kind === 'word' ? 'Word 文档队列' : '图片队列'"
  >
    <div
      v-for="item in items"
      :key="item.id"
      v-memo="[
        item.id === selectedId,
        item.sourceUrl,
        item.previewFailed,
        item.status,
        item.phase,
        item.blob,
        item.resultFormat,
        item.converted,
        item.error,
        item.progress,
        item.imageCount,
      ]"
      class="file-row"
      :class="{ selected: item.id === selectedId }"
      :data-id="item.id"
    >
      <span v-if="kind === 'word'" class="file-thumb word-thumb" aria-hidden="true">DOCX</span>
      <span v-else class="file-thumb" @click="emit('select', item.id)">
        <img
          v-if="item.sourceUrl && !item.previewFailed"
          class="file-thumb-image"
          :src="item.sourceUrl"
          alt=""
          loading="lazy"
          decoding="async"
          @error="emit('previewFailed', item.id)"
        />
        <span v-else>—</span>
      </span>
      <button
        class="file-details"
        type="button"
        :aria-pressed="item.id === selectedId"
        :title="`查看 ${item.file.name}`"
        @click="emit('select', item.id)"
      >
        <span class="file-title">{{ item.file.name }}</span>
        <span class="file-subtitle">
          <span>{{ formatBytes(item.file.size) }}</span>
          <template v-if="item.blob">
            <span v-if="kind === 'image' && item.converted" class="format-tag">{{
              `${item.format}→${item.resultFormat === 'JPG' ? 'JPEG' : item.resultFormat}`
            }}</span>
            <span class="arrow">→</span
            ><span class="file-result-size">{{ formatBytes(item.blob.size) }}</span>
            <span
              class="file-outcome"
              :class="{ unchanged: savingsPercent(item.file.size, item.blob.size) === 0 }"
              >{{
                savingsPercent(item.file.size, item.blob.size) > 0
                  ? `−${savingsPercent(item.file.size, item.blob.size).toFixed(1)}%`
                  : '体积不变'
              }}</span
            >
          </template>
          <template v-else
            ><span v-if="item.status === 'running'" class="spinner"></span
            ><span :class="{ 'file-outcome error': item.status === 'error' }">{{
              statusLabel(item, kind)
            }}</span></template
          >
        </span>
        <span v-if="item.error" class="file-error" :title="item.error">{{
          kind === 'image' ? readableError(item.error) : item.error
        }}</span>
      </button>
      <div class="file-actions">
        <button
          class="icon-button"
          type="button"
          :aria-label="`下载 ${item.file.name}`"
          :title="`下载 ${item.file.name}`"
          :disabled="!item.blob"
          @click="emit('download', item)"
        >
          ↓
        </button>
        <button
          class="icon-button"
          type="button"
          :aria-label="`移除 ${item.file.name}`"
          :title="`移除 ${item.file.name}`"
          :disabled="item.status === 'running'"
          @click="emit('remove', item.id)"
        >
          ×
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped lang="scss">
.word-thumb {
  color: #b8d8ff !important;
  background: #173156;
  font: 9px var(--mono);
}
</style>
