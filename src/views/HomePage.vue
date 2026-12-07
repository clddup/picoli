<script setup lang="ts">
import { RouterLink } from 'vue-router';
</script>

<template>
  <div class="project-home">
    <section class="project-hero" aria-labelledby="project-title">
      <div>
        <p class="eyebrow"><span></span>RUST IMAGE COMPRESSION</p>
        <h1 id="project-title">Picoli<span>让图片，更轻一点。</span></h1>
        <p class="project-lead">
          基于 Rust 的 JPG / PNG 图片压缩工具与核心。<br />以质量约束寻找更小的结果，默认保留图片格式，保持尺寸与透明度。
        </p>
        <div class="project-actions">
          <a class="button button-primary" href="#use"
            >开始使用 <span aria-hidden="true">↗</span></a
          >
          <a
            class="button button-secondary"
            href="https://github.com/clddup/picoli"
            target="_blank"
            rel="noopener noreferrer"
            >查看项目 →</a
          >
        </div>
        <div class="project-tags">
          <span>RUST</span><span>JPG / PNG</span><span>CLI + WASM</span><span>GPL-3.0</span>
        </div>
      </div>
      <div class="project-terminal" aria-label="Picoli 原生命令行示例">
        <div class="terminal-heading">
          <span><i></i><i></i><i></i></span><span>picoli / native cli</span>
        </div>
        <div class="terminal-content">
          <p><span class="terminal-prompt">$</span> picoli optimize photo.png result</p>
          <div class="terminal-rule"></div>
          <p class="terminal-comment">// 同一套压缩核心，多种使用方式</p>
          <div class="terminal-layers"><span>RUST CORE</span><b>→</b><span>NATIVE CLI</span></div>
          <div class="terminal-layers"><span>RUST CORE</span><b>→</b><span>WEBASSEMBLY</span></div>
          <p class="terminal-foot">原格式 · 原尺寸 · 可调节压缩强度</p>
        </div>
      </div>
    </section>

    <section class="project-section" aria-labelledby="capability-title">
      <div class="project-section-heading">
        <div>
          <p class="eyebrow">THE CORE</p>
          <h2 id="capability-title">压缩之外，保留更多。</h2>
        </div>
        <span class="section-index">01 / CAPABILITIES</span>
      </div>
      <div class="capability-grid">
        <article>
          <span class="capability-symbol">↘</span>
          <h3>质量约束下的减重</h3>
          <p>分析像素、边缘与局部误差，选择符合当前压缩强度的结果。无法进一步减小时保留原文件。</p>
        </article>
        <article>
          <span class="capability-symbol">⌗</span>
          <h3>默认保留格式与尺寸</h3>
          <p>
            默认 JPG 仍是 JPG，PNG 仍是 PNG。网页工具可主动允许不透明 PNG 尝试
            JPEG，不缩小图片尺寸。
          </p>
        </article>
        <article>
          <span class="capability-symbol">◈</span>
          <h3>透明细节，精确保留</h3>
          <p>PNG 的 Alpha 逐像素保留，包括完全透明像素中的隐藏 RGB。</p>
        </article>
        <article>
          <span class="capability-symbol">⚡</span>
          <h3>原生性能，共享核心</h3>
          <p>原生 CLI 支持并行与内存预算。同一套核心也能编译为 WebAssembly，构建不同的应用。</p>
        </article>
      </div>
    </section>

    <section id="use" class="project-section usage-section" aria-labelledby="usage-title">
      <div class="project-section-heading">
        <div>
          <p class="eyebrow">USE PICOLI</p>
          <h2 id="usage-title">从命令行开始。</h2>
        </div>
        <span class="section-index">02 / NATIVE</span>
      </div>
      <div class="usage-grid">
        <div>
          <h3>原生 CLI</h3>
          <p>
            构建
            Picoli，在终端中压缩图片。按需调整强度、线程数和内存预算，输出到新目录，原图不覆盖。
          </p>
          <a
            class="project-text-link"
            href="https://github.com/clddup/picoli#构建"
            target="_blank"
            rel="noopener noreferrer"
            >查看构建与使用说明 ↗</a
          >
        </div>
        <pre class="project-code"><code>cargo build --release -p picoli-cli

./target/release/picoli optimize photo.png result \
  --strength 50 --jobs 4 --memory-mib 512</code></pre>
      </div>
    </section>

    <section class="project-section" aria-labelledby="web-title">
      <div class="project-section-heading">
        <div>
          <p class="eyebrow">COMPILED FOR THE WEB</p>
          <h2 id="web-title">也可以，编译为 WebAssembly。</h2>
        </div>
        <span class="section-index">03 / APPLICATIONS</span>
      </div>
      <p class="section-description">
        将 Picoli 的图片压缩能力带到浏览器。下面这些工具，使用的就是同一套 Rust 核心。
      </p>
      <div class="application-grid">
        <RouterLink class="application-card" to="/image/"
          ><div class="application-icon" aria-hidden="true">⌗</div>
          <span class="application-label">PICOLI WEB / IMAGE</span>
          <h3>图片压缩</h3>
          <p>批量处理 JPG、PNG，调整压缩强度，放大对比原图与结果。</p>
          <span class="application-open">打开工具 <b aria-hidden="true">↗</b></span></RouterLink
        >
        <RouterLink class="application-card" to="/word/"
          ><div class="application-icon" aria-hidden="true">W</div>
          <span class="application-label">POWERED BY PICOLI / WORD</span>
          <h3>Word 压缩</h3>
          <p>取出 DOCX 内嵌的图片，使用 Picoli 压缩后原位放回，不重建正文与排版。</p>
          <span class="application-open">打开工具 <b aria-hidden="true">↗</b></span></RouterLink
        >
      </div>
    </section>
    <div class="project-closing">
      <p>一个压缩核心，不止一种使用方式。</p>
      <a href="https://github.com/clddup/picoli" target="_blank" rel="noopener noreferrer"
        >在 GitHub 了解 Picoli ↗</a
      >
    </div>
  </div>
</template>
