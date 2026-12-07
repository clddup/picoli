<script setup lang="ts">
import type { ToolKind } from '../product-types';
defineProps<{ kind: ToolKind }>();
</script>

<template>
  <section class="intro" :class="{ 'word-intro': kind === 'word' }" aria-labelledby="headline">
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
    <div v-if="kind === 'word'" class="word-principle" aria-label="处理流程">
      <span class="word-file-symbol" aria-hidden="true">W</span>
      <div>
        <strong>只动图片，不动文档结构</strong>
        <p>DOCX → word/media/ → 压缩 → 原位替换</p>
        <span class="word-local"><i class="status-dot"></i>全部在你的浏览器中完成</span>
      </div>
    </div>
    <div v-else class="engine-module">
      <div class="core-visual" aria-hidden="true">
        <div class="orbit orbit-one"></div>
        <div class="orbit orbit-two"></div>
        <span class="circuit circuit-one"></span><span class="circuit circuit-two"></span>
        <div class="core-chip"><span class="chip-mark">P</span><span>WASM</span></div>
        <span class="core-caption">LOCAL EXECUTION</span>
      </div>
      <div class="local-badge">
        <span class="status-dot"></span><span>图片不离开你的设备</span
        ><span class="local-lock" aria-hidden="true">⌁</span>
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

<style scoped lang="scss">
.word-intro h1 {
  font-size: clamp(32px, 3.9vw, 49px);
}
.word-principle {
  display: flex;
  align-items: center;
  gap: 18px;
  padding: 24px;
  border: 1px solid #355077;
  border-radius: 6px;
  background: linear-gradient(135deg, #172d4a80, #101c3080);
}
.word-file-symbol {
  display: grid;
  place-items: center;
  width: 57px;
  height: 72px;
  flex-shrink: 0;
  color: #c5e3ff;
  border: 1px solid #689be3;
  border-radius: 5px;
  background: #173665;
  font: 32px var(--mono);
}
.word-principle strong {
  color: #d0e3ff;
  font-size: 12px;
  font-weight: 500;
}
.word-principle p {
  margin-top: 10px;
  color: #a5b9d7;
  font: 10px var(--mono);
  line-height: 1.8;
}
.word-local {
  display: flex;
  align-items: center;
  gap: 7px;
  margin-top: 13px;
  color: #a8d8e8;
  font-size: 10px;
}
@media (max-width: 1100px) {
  .word-principle {
    padding: 18px;
    gap: 12px;
  }
}
@include ui.below(ui.$compact) {
  .word-principle {
    display: none;
  }
}
@media (max-width: 850px) {
  .word-intro {
    align-items: flex-start;
  }
  .word-principle {
    max-width: 260px;
  }
  .word-file-symbol {
    display: none;
  }
}
@media (max-width: 580px) {
  .word-principle {
    margin-top: 20px;
    max-width: none;
    padding: 15px;
  }
  .word-file-symbol {
    display: grid;
    width: 38px;
    height: 46px;
    font-size: 23px;
  }
  .word-principle p {
    margin-top: 5px;
  }
  .word-local {
    margin-top: 8px;
  }
}
</style>
