<script setup lang="ts">
import { nextTick, ref, watch } from 'vue';
import {
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogOverlay,
  DialogPortal,
  DialogRoot,
  DialogTitle,
} from 'reka-ui';

const props = defineProps<{ available: boolean }>();
const emit = defineEmits<{ expand: [] }>();
const open = ref(false);
const dialogBody = ref<HTMLDivElement>();

watch(
  () => props.available,
  (available) => {
    if (!available) open.value = false;
  },
);
async function restoreFocus() {
  // The trigger travels with the image. Wait for Teleport to put it back first.
  await nextTick();
  if (open.value) return;
  const target = props.available ? 'expand-preview' : 'drop-zone';
  document.getElementById(target)?.focus({ preventScroll: true });
}
</script>

<template>
  <DialogRoot v-model:open="open">
    <div id="preview-home">
      <!-- Move the existing comparison nodes; never clone images or recreate their URLs. -->
      <Teleport :to="dialogBody" :disabled="!dialogBody">
        <slot />
      </Teleport>
    </div>
    <DialogPortal>
      <DialogOverlay class="preview-overlay" @click.self="open = false" />
      <DialogContent
        class="preview-dialog"
        @open-auto-focus="emit('expand')"
        @close-auto-focus.prevent="restoreFocus"
        @pointer-down-outside.prevent
      >
        <div class="preview-dialog-heading">
          <div>
            <span class="dialog-eyebrow">DETAIL VIEW</span>
            <DialogTitle>放大对比</DialogTitle>
            <DialogDescription>拖动分界线对比 · 切换原尺寸查看细节</DialogDescription>
          </div>
          <DialogClose
            id="close-preview"
            class="small-button close-preview"
            aria-label="关闭放大对比"
          >
            <span class="close-shortcut" aria-hidden="true">Esc</span>关闭<span aria-hidden="true"
              >×</span
            >
          </DialogClose>
        </div>
        <div ref="dialogBody" class="preview-dialog-body"></div>
      </DialogContent>
    </DialogPortal>
  </DialogRoot>
</template>

<style lang="scss">
.preview-overlay {
  position: fixed;
  inset: 0;
  z-index: 20;
  background: #030710d9;
}
.preview-dialog {
  position: fixed;
  inset: 0;
  z-index: 21;
  margin: auto;
  display: flex;
  flex-direction: column;
  width: min(1600px, calc(100vw - 48px));
  height: calc(100vh - 48px);
  height: calc(100dvh - 48px);
  max-width: none;
  max-height: none;
  padding: 0;
  color: var(--ink);
  background: #0e1624;
  border: 1px solid #45658a;
  border-radius: 10px;
  box-shadow: 0 24px 100px #0009;
  overflow: hidden;
}
.preview-dialog-heading {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 18px;
  padding: 18px 22px;
  border-bottom: 1px solid var(--line);
  background: linear-gradient(110deg, #17283d, #101a2b);
}
.dialog-eyebrow {
  display: block;
  margin-bottom: 6px;
  color: #82cce9;
  font: 8px var(--mono);
  letter-spacing: 2px;
}
.preview-dialog-heading h2 {
  font-size: 17px;
  font-weight: 550;
}
.preview-dialog-heading p {
  margin-top: 6px;
  font-size: 11px;
  color: #9fb4d0;
  line-height: 1.6;
}
.close-preview {
  display: inline-flex;
  align-items: center;
  gap: 9px;
  min-height: 36px;
  padding: 7px 11px;
  flex-shrink: 0;
}
.close-preview > span:last-child {
  font-size: 20px;
  line-height: 1;
}
.close-shortcut {
  color: #9ab2d0;
  font: 9px var(--mono);
}
.preview-dialog-body {
  display: flex;
  flex: 1;
  min-height: 0;
}
.preview-dialog-body > #preview-content {
  display: flex;
  flex: 1;
  min-width: 0;
  min-height: 0;
  flex-direction: column;
}
.preview-dialog .preview-toolbar {
  flex-shrink: 0;
  padding: 14px 22px;
}
.preview-dialog .expand-preview {
  display: none;
}
.preview-dialog .preview-scroller {
  flex: 1;
  min-height: 0;
  height: auto;
  margin: 0 22px;
  overscroll-behavior: contain;
}
.preview-dialog .compare-controls,
.preview-dialog .preview-options,
.preview-dialog .result-info {
  flex-shrink: 0;
}
.preview-dialog .preview-options {
  padding: 12px 22px;
}
.preview-dialog .result-info {
  padding: 0 22px 16px;
}
@include ui.below(ui.$mobile) {
  .preview-dialog {
    width: 100%;
    height: 100vh;
    height: 100dvh;
    margin: 0;
    border: 0;
    border-radius: 0;
  }
  .preview-dialog-heading {
    padding: calc(14px + env(safe-area-inset-top)) 16px 14px;
    gap: 10px;
  }
  .preview-dialog-heading h2 {
    font-size: 16px;
  }
  .preview-dialog-heading p {
    font-size: 10px;
  }
  .close-preview {
    min-height: 44px;
  }
  .close-shortcut {
    display: none;
  }
  .preview-dialog .preview-toolbar {
    padding: 12px 14px;
  }
  .preview-dialog .preview-scroller {
    margin: 0 12px;
  }
  .preview-dialog .preview-options {
    padding: 12px 16px;
  }
  .preview-dialog .result-info {
    padding: 0 16px calc(14px + env(safe-area-inset-bottom));
  }
}
</style>
