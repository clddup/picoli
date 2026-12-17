<script setup lang="ts">
import type { ToolKind } from '../product-types';
defineProps<{ kind: ToolKind }>();
</script>

<template>
  <section class="intro" aria-labelledby="headline">
    <div class="intro-text">
      <p class="eyebrow">
        <span></span>{{ kind === 'word' ? 'LOCAL DOCUMENT OPTIMIZER' : 'CLIENT-SIDE IMAGE ENGINE' }}
      </p>
      <h1 id="headline">
        {{ kind === 'word' ? '文档减重。' : '压缩体积。'
        }}<span>{{ kind === 'word' ? '图片原位归还。' : '释放空间。' }}</span>
      </h1>
      <p v-if="kind === 'word'" class="intro-copy">
        取出 Word 里的 JPG / PNG，压缩后放回文档。<br />不重建文档，不改写正文和样式，默认保留图片格式。
      </p>
      <p v-else class="intro-copy">
        让每一张图片，轻装上阵。<br />默认保持原格式、原尺寸，直接在你的浏览器中处理。
      </p>
      <div class="intro-tags">
        <span>{{ kind === 'word' ? 'DOCX ONLY' : 'RUST CORE' }}</span><span>WEBASSEMBLY</span
        ><span>NO UPLOAD</span>
      </div>
    </div>
    <div class="engine-module">
      <div class="core-visual" aria-hidden="true">
        <div class="orbit orbit-one"></div>
        <div class="orbit orbit-two"></div>
        <span class="circuit circuit-one"></span><span class="circuit circuit-two"></span>
        <div class="core-chip">
          <span class="chip-mark">{{ kind === 'word' ? 'W' : 'P' }}</span>
          <span>WASM</span>
        </div>
        <span class="core-caption">LOCAL EXECUTION</span>
      </div>
      <div class="local-badge">
        <span class="status-dot"></span>
        <span>{{ kind === 'word' ? '文档' : '图片' }}不离开你的设备</span>
        <span class="local-lock" aria-hidden="true">⌁</span>
      </div>
    </div>
  </section>
  <div class="workspace-bar">
    <span
      ><i></i>WORKSPACE <b>/ {{ kind === 'word' ? '文档' : '图片' }}处理终端</b></span
    ><span class="supported-formats"
      >{{ kind === 'word' ? 'WORD' : 'JPG' }}<span>{{ kind === 'word' ? '/' : '+' }}</span
      >{{ kind === 'word' ? 'DOCX' : 'PNG' }}</span
    >
  </div>
</template>

<style scoped>
@media (580px < width <= 680px) {
  h1 > span {
    display: block;
  }
}
</style>
