<script setup lang="ts">
import { ref } from 'vue';
import {
  TooltipArrow,
  TooltipContent,
  TooltipPortal,
  TooltipProvider,
  TooltipRoot,
  TooltipTrigger,
} from 'reka-ui';

defineProps<{ label: string }>();
const open = ref(false);

function toggleOnTouch(event: PointerEvent) {
  if (event.pointerType === 'touch') open.value = !open.value;
}
</script>

<template>
  <div :class="$style.heading">
    <slot name="label" />
    <TooltipProvider :delay-duration="160" ignore-non-keyboard-focus disable-closing-trigger>
      <TooltipRoot v-model:open="open">
        <TooltipTrigger :class="$style.trigger" :aria-label="label" @pointerup="toggleOnTouch">
          <span aria-hidden="true">?</span>
        </TooltipTrigger>
        <TooltipPortal>
          <TooltipContent :class="$style.popup" side="top" :side-offset="4" :collision-padding="16">
            <slot />
            <TooltipArrow :class="$style.arrow" :width="12" :height="6" />
          </TooltipContent>
        </TooltipPortal>
      </TooltipRoot>
    </TooltipProvider>
  </div>
</template>

<style module lang="scss">
.heading {
  display: flex;
  align-items: center;
  gap: 1px;
  min-height: 28px;
  font-size: 12px;
}
.trigger {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 28px;
  height: 28px;
  padding: 0;
  border-radius: 50%;
  background: transparent;
  span {
    display: grid;
    place-items: center;
    width: 16px;
    height: 16px;
    border: 1px solid #526783;
    border-radius: 50%;
    color: #a4bad4;
    font: 10px/1 var(--mono);
  }
  &:hover span,
  &:not([data-state='closed']) span {
    background: #17283e;
    border-color: #72bddc;
    color: #ddf2ff;
  }
}
.popup {
  z-index: 2;
  width: min(340px, calc(100vw - 32px));
  padding: 12px 14px;
  border: 1px solid #3c587a;
  border-radius: ui.$radius;
  color: #b9cce6;
  background: #12243a;
  box-shadow: 0 8px 24px #0005;
  font-size: 12px;
  line-height: 1.65;
  p + p {
    margin-top: 6px;
  }
}
.arrow {
  fill: #12243a;
  stroke: #3c587a;
  stroke-width: 1;
}
</style>
