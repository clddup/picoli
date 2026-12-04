<script setup lang="ts">
import type { ToolKind } from '../product-types';
defineProps<{ kind: ToolKind }>();
</script>

<template>
  <section class="bottom-notes" aria-label="使用说明">
    <p>
      <span class="note-number">01</span>选择{{ kind === 'word' ? '文档' : '图片'
      }}<span class="note-en">INPUT</span>
    </p>
    <span class="flow-line" aria-hidden="true"></span>
    <p>
      <span class="note-number">02</span>{{ kind === 'word' ? '压缩内嵌图片' : '本地压缩'
      }}<span class="note-en">PROCESS</span>
    </p>
    <span class="flow-line" aria-hidden="true"></span>
    <p>
      <span class="note-number">03</span>{{ kind === 'word' ? '下载 Word' : '对比下载'
      }}<span class="note-en">EXPORT</span>
    </p>
  </section>
  <p class="development-note">
    {{
      kind === 'word'
        ? '建议保留原始文档。图片压缩可能改变颜色与细节；文档主要由文字或已压缩图片组成时，体积可能不变。'
        : '开发预览版。压缩可能改变颜色和细节；不支持的图片会说明原因，无法进一步减小时保留原文件。'
    }}
  </p>
</template>
