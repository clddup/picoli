<script setup lang="ts">
import UploadDrop from './UploadDrop.vue';
import StrengthControl from './StrengthControl.vue';
import FileQueue from './FileQueue.vue';
import type { QueueItem, ToolKind } from '../product-types';
const strength = defineModel<number>('strength', { required: true });
defineProps<{
  kind: ToolKind;
  items: QueueItem[];
  selectedId: string | null;
  revision: number;
  running: boolean;
  ingesting: number;
  packaging: boolean;
  canStart: boolean;
  hasResults: boolean;
  summary: string;
}>();
const emit = defineEmits<{
  files: [files: File[]];
  select: [id: string];
  remove: [id: string];
  download: [item: QueueItem];
  previewFailed: [id: string];
  start: [];
  clear: [];
  downloadAll: [];
}>();
</script>

<template>
  <section class="queue-panel panel" aria-labelledby="queue-heading">
    <div class="panel-heading">
      <div class="heading-label">
        <span class="panel-number">01</span>
        <h2 id="queue-heading">{{ kind === 'word' ? '文档队列' : '图片队列' }}</h2>
        <span id="file-count" class="count">{{ items.length }}</span>
      </div>
      <button
        id="clear"
        class="text-button"
        type="button"
        :disabled="!items.length && !ingesting"
        @click="emit('clear')"
      >
        {{ running || ingesting ? '停止并清空' : '清空' }}
      </button>
    </div>
    <UploadDrop :kind="kind" @files="emit('files', $event)" />
    <StrengthControl v-model="strength" :disabled="running" :document="kind === 'word'" />
    <FileQueue
      :items="items"
      :selected-id="selectedId"
      :kind="kind"
      :revision="revision"
      @select="emit('select', $event)"
      @remove="emit('remove', $event)"
      @download="emit('download', $event)"
      @preview-failed="emit('previewFailed', $event)"
    />
    <div v-if="!items.length" id="empty-queue" class="empty-queue">
      <span class="terminal-prompt" aria-hidden="true">›</span>
      <p>
        等待添加{{ kind === 'word' ? ' Word 文档' : '图片'
        }}<span class="terminal-cursor" aria-hidden="true">_</span>
      </p>
      <span class="empty-line" aria-hidden="true"></span>
    </div>
    <div class="queue-actions">
      <div id="queue-summary" class="queue-summary" role="status" aria-live="polite">
        {{ summary }}
      </div>
      <div class="action-buttons">
        <button
          id="download-all"
          class="button button-secondary"
          type="button"
          :disabled="running || packaging || !hasResults"
          @click="emit('downloadAll')"
        >
          {{ packaging ? '打包中…' : kind === 'word' ? '打包下载' : '下载 ZIP' }}
        </button>
        <button
          id="start"
          class="button button-primary"
          type="button"
          :disabled="!canStart"
          @click="emit('start')"
        >
          {{ running ? '停止处理' : hasResults ? '重新压缩 ↗' : '开始压缩 ↗' }}
        </button>
      </div>
    </div>
  </section>
</template>
