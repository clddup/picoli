<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { RouterLink, RouterView } from 'vue-router';
import { pageCatalog } from '../page-catalog';

const base = import.meta.env.BASE_URL;
const revision = ref('开发预览');
onMounted(async () => {
  try {
    const response = await fetch(`${base}version.json`, { cache: 'no-store' });
    if (!response.ok) return;
    const version = await response.json();
    if (!version.siteDirty && /^[a-f0-9]{40}$/i.test(version.siteSha)) {
      revision.value = version.siteSha.slice(0, 7);
    }
  } catch {
    // Build provenance is optional in the development server.
  }
});
</script>

<template>
  <div class="ambient-grid" aria-hidden="true"></div>
  <header class="site-header">
    <RouterLink class="brand" to="/" aria-label="Picoli 官网首页">
      <img :src="`${base}favicon.svg`" width="36" height="36" alt="" />
      <span>PICOLI<span class="brand-dot">_</span></span>
    </RouterLink>
    <nav class="product-nav" aria-label="主导航">
      <RouterLink
        v-for="page in pageCatalog"
        :key="page.id"
        :to="page.path"
        :exact-active-class="'product-nav-current'"
      >
        {{ page.kind === 'project' ? '项目首页' : page.label }}
      </RouterLink>
      <a
        class="source-link"
        href="https://github.com/clddup/picoli"
        target="_blank"
        rel="noopener noreferrer"
      >
        GitHub <span aria-hidden="true">↗</span>
      </a>
    </nav>
  </header>
  <main id="main-content"><RouterView /></main>
  <footer>
    <span class="footer-brand">PICOLI <span>/ RUST IMAGE COMPRESSION</span></span>
    <div>
      <span class="site-revision">{{ revision }}</span>
      <a :href="`${base}LICENSE`">GPL-3.0</a>
      <a :href="`${base}THIRD-PARTY-NOTICES.md`">第三方来源</a>
      <a :href="`${base}third-party-licenses.txt`">许可全文</a>
    </div>
  </footer>
</template>
