<script setup lang="ts">
import { RouterLink } from 'vue-router';
</script>

<template>
  <section class="not-found">
    <p class="eyebrow">404 / NOT FOUND</p>
    <h1>这里暂时没有页面。</h1>
    <p>返回 Picoli，选择你需要的工具。</p>
    <RouterLink class="button button-primary" to="/">返回项目首页 →</RouterLink>
  </section>
</template>
