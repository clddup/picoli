<script setup lang="ts">
import { ToastDescription, ToastProvider, ToastRoot, ToastViewport } from 'reka-ui';
const message = defineModel<{ id: number; text: string }>();
</script>

<template>
  <ToastProvider v-if="message" :key="message.id" :duration="5500" label="处理提示">
    <ToastRoot id="toast" :class="$style.toast" @update:open="message = undefined">
      <ToastDescription>{{ message.text }}</ToastDescription>
    </ToastRoot>
    <ToastViewport :class="$style.viewport" label="处理提示" />
  </ToastProvider>
</template>

<style module>
.viewport {
  margin: 0;
  padding: 0;
  list-style: none;
  position: fixed;
  bottom: 26px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 10;
  max-width: calc(100% - 32px);
}
.toast {
  padding: 13px 22px;
  border: 1px solid #4f80b6;
  border-radius: 4px;
  background: #14243a;
  color: #e0eeff;
  box-shadow: 0 9px 30px #0008;
  font-size: 12px;
  line-height: 1.7;
}
</style>
