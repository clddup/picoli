<script setup lang="ts">
import { computed } from 'vue';
import { formatBytes, formatDuration, savingsPercent } from '@engine/files.js';
import { documentPhase, type QueueItem } from '../product-types';
const props = defineProps<{ item?: QueueItem; revision: number }>();
const emit = defineEmits<{ download: [item: QueueItem] }>();
const item = computed(() => (props.item ? { ...props.item, revision: props.revision } : undefined));
const stats = computed(() => item.value?.stats ?? item.value?.progress);
const label = computed(() =>
  item.value?.status === 'running'
    ? documentPhase(item.value.progress)
    : ((
        {
          ready: '等待处理',
          inspecting: '检查文档',
          done: '处理完成',
          error: '处理未完成',
          cancelled: '已停止',
        } as Record<string, string>
      )[item.value?.status ?? ''] ?? '等待处理'),
);
const result = computed(() => {
  const value = item.value;
  if (!value) return '';
  if (value.error) return value.error;
  if (value.blob)
    return `已缩小 ${value.stats?.compressed ?? 0} 张图片，其他图片原样保留 · 强度 ${value.usedStrength} · ${formatDuration(value.milliseconds ?? 0)}`;
  if (!value.archive) return '';
  const total = value.imageCount ?? 0;
  return `发现 ${total} 张 JPG / PNG${value.otherMediaCount ? `；另有 ${value.otherMediaCount} 个媒体文件将原样保留` : ''}。${total ? '正文与样式不改写，图片尺寸不变。' : '没有可压缩图片，处理后返回原文件。'}`;
});
</script>

<template>
  <aside class="preview-panel panel document-panel" aria-labelledby="detail-heading">
    <div class="panel-heading">
      <div class="heading-label">
        <span class="panel-number">02</span>
        <h2 id="detail-heading">文档详情</h2>
      </div>
      <span class="format-tag">DOCX</span>
    </div>
    <div v-if="!item" id="document-empty" class="document-empty">
      <span class="document-outline" aria-hidden="true">W</span>
      <h3>给文档里的图片减重</h3>
      <p>选择一份 Word 文档，查看内嵌图片数量、处理进度与压缩结果。</p>
    </div>
    <div v-else id="document-detail" class="document-detail">
      <p class="document-eyebrow">SELECTED DOCUMENT</p>
      <h3 id="document-name">{{ item.file.name }}</h3>
      <dl class="document-metrics">
        <div>
          <dt>原文档</dt>
          <dd id="source-size">{{ formatBytes(item.file.size) }}</dd>
        </div>
        <div>
          <dt>可处理图片</dt>
          <dd id="image-count">{{ item.archive ? `${item.imageCount} 张` : '—' }}</dd>
        </div>
        <div>
          <dt>输出文档</dt>
          <dd id="result-size">{{ item.blob ? formatBytes(item.blob.size) : '—' }}</dd>
        </div>
        <div>
          <dt>体积减少</dt>
          <dd id="saving">
            {{ item.blob ? `${savingsPercent(item.file.size, item.blob.size).toFixed(1)}%` : '—' }}
          </dd>
        </div>
      </dl>
      <div class="document-progress">
        <div class="document-progress-label">
          <span id="progress-label">{{ label }}</span><span id="progress-count"
            >{{ stats?.processed ?? 0 }} / {{ item.imageCount ?? 0 }}</span
          >
        </div>
        <progress
          id="document-progress"
          :max="Math.max(1, item.imageCount ?? 0)"
          :value="stats?.processed ?? 0"
          aria-label="文档内图片处理进度"
        ></progress>
        <p id="current-image">{{ item.status === 'running' ? item.progress?.currentName : '' }}</p>
      </div>
      <p
        id="document-result"
        class="document-result"
        :class="{ error: item.status === 'error' }"
        role="status"
      >
        {{ result }}
      </p>
      <p
        v-if="item.blob && ((item.stats?.converted ?? 0) > 0 || item.usedEnhanced)"
        id="document-converted"
        class="document-result"
      >
        格式转换：PNG→JPEG {{ item.stats?.converted ?? 0 }} 张，其余图片保持原格式。
      </p>
      <p
        v-if="item.stats?.skipped"
        id="document-warning"
        class="document-warning"
        :title="item.warnings?.join('\n')"
      >
        {{ item.stats.skipped }} 张图片无法处理，已保留原样。
      </p>
      <button
        id="download-document"
        class="button button-secondary"
        type="button"
        :disabled="!item.blob"
        @click="props.item && emit('download', props.item)"
      >
        下载压缩后的 Word ↓
      </button>
    </div>
    <div class="document-boundaries">
      <h3>保留与边界</h3>
      <p>
        只压缩 word/media/ 内的
        JPG、PNG，像素尺寸不变。默认保留图片名称、格式和引用；开启增强压缩后，采用 JPEG
        的图片会同步更新格式与引用。正文、样式及无关 ZIP 条目原样保留。
      </p>
      <p>压不小或不支持的图片保留原样，最终文档不会比原文件更大。这里不渲染 Word 页面。</p>
      <p>暂不支持旧版 .doc、加密文档、数字签名文档和宏文档。</p>
    </div>
  </aside>
</template>

<style scoped lang="scss">
.document-panel {
  overflow: hidden;
}
.document-empty {
  min-height: 250px;
  display: flex;
  align-items: center;
  justify-content: center;
  flex-direction: column;
  padding: 25px;
  text-align: center;
  background: radial-gradient(ellipse at 50% 40%, #19305144, transparent 70%);
}
.document-outline {
  display: grid;
  place-items: center;
  width: 56px;
  height: 70px;
  margin-bottom: 22px;
  border: 1px solid #45688f;
  border-radius: 4px 16px 4px 4px;
  color: #9cbedf;
  font: 500 28px var(--mono);
}
.document-empty h3 {
  font-weight: 450;
  font-size: 15px;
  color: #d0e2f7;
}
.document-empty p {
  max-width: 270px;
  margin-top: 12px;
  font-size: 11px;
  color: #a2b4cd;
  line-height: 1.9;
}
.document-detail {
  padding: 24px;
}
.document-eyebrow {
  font: 9px var(--mono);
  color: #91b3d8;
  letter-spacing: 1.7px;
}
.document-detail h3 {
  margin-top: 11px;
  font-size: 16px;
  font-weight: 500;
  overflow-wrap: anywhere;
  line-height: 1.6;
}
.document-metrics {
  display: grid;
  grid-template-columns: 1fr 1fr;
  margin: 23px 0;
  border: 1px solid var(--line);
  border-radius: ui.$radius;
  overflow: hidden;
  > div {
    padding: 15px;
    min-width: 0;
    &:nth-child(odd) {
      border-right: 1px solid var(--line);
    }
    &:nth-child(-n + 2) {
      border-bottom: 1px solid var(--line);
    }
    &:last-child dd {
      color: #86e6ce;
    }
  }
  dt {
    font-size: 10px;
    color: #a2b4cd;
  }
  dd {
    margin: 9px 0 0;
    color: #dcecff;
    font: 16px var(--mono);
    overflow-wrap: anywhere;
  }
}
.document-progress-label {
  display: flex;
  gap: 10px;
  justify-content: space-between;
  color: #b6cbe7;
  font-size: 11px;
}
.document-progress-label span:last-child {
  font-family: var(--mono);
}
.document-progress progress {
  appearance: none;
  display: block;
  width: 100%;
  height: 5px;
  margin-top: 13px;
  border: 0;
  border-radius: 4px;
  overflow: hidden;
  background: #25334b;
  accent-color: #6ce2ff;
}
.document-progress progress::-webkit-progress-bar {
  background: #25334b;
}
.document-progress progress::-webkit-progress-value {
  background: #6ce2ff;
}
.document-progress progress::-moz-progress-bar {
  background: #6ce2ff;
}
#current-image {
  min-height: 17px;
  margin-top: 10px;
  font: 9px var(--mono);
  color: #9aaecb;
  overflow-wrap: anywhere;
}
.document-result {
  margin: 19px 0 0;
  min-height: 20px;
  color: #a9c8de;
  font-size: 11px;
  line-height: 1.9;
}
.document-result.error {
  color: var(--red);
}
.document-warning {
  color: #efd8ab;
  font-size: 11px;
  line-height: 1.8;
  margin-top: 10px;
  overflow-wrap: anywhere;
}
#download-document {
  width: 100%;
  margin-top: 18px;
}
.document-boundaries {
  padding: 20px 24px 23px;
  border-top: 1px solid #25334b;
}
.document-boundaries h3 {
  color: #bcd2ed;
  font-size: 11px;
  font-weight: 500;
  margin-bottom: 12px;
}
.document-boundaries p {
  color: #9daec8;
  font-size: 10px;
  line-height: 1.9;
}
.document-boundaries p + p {
  margin-top: 9px;
}
@include ui.below(ui.$mobile) {
  .document-detail,
  .document-boundaries {
    padding: 20px;
  }
  .document-metrics dd {
    font-size: 15px;
  }
}
</style>
