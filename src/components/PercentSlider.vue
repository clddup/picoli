<script setup lang="ts">
import { SliderRange, SliderRoot, SliderThumb, SliderTrack } from 'reka-ui';

defineOptions({ inheritAttrs: false });
defineProps<{ disabled?: boolean }>();
const value = defineModel<number>({ required: true });
</script>

<template>
  <SliderRoot
    :class="$style.slider"
    :model-value="[value]"
    :min="0"
    :max="100"
    :step="1"
    thumb-alignment="overflow"
    :disabled="disabled"
    @update:model-value="value = $event?.[0] ?? value"
  >
    <SliderTrack :class="$style.track">
      <SliderRange :class="$style.fill" />
    </SliderTrack>
    <SliderThumb v-bind="$attrs" :class="$style.thumb" />
  </SliderRoot>
</template>

<style module lang="scss">
.slider {
  position: relative;
  display: flex;
  align-items: center;
  width: 100%;
  height: 24px;
  cursor: pointer;
  touch-action: none;
  user-select: none;
  &[data-disabled] {
    cursor: not-allowed;
    opacity: 0.45;
  }
}
.track {
  position: relative;
  flex: 1;
  height: 3px;
  border-radius: 1px;
  background: #2b3d57;
}
.fill {
  position: absolute;
  height: 100%;
  background: linear-gradient(90deg, #447bff, #68d6f5);
}
.thumb {
  display: block;
  width: 11px;
  height: 15px;
  border-radius: 2px;
  background: #b1edff;
  border: 2px solid #263f60;
  box-shadow:
    0 0 0 1px #79c4ec,
    0 0 12px #54b9ff55;
  &:focus-visible {
    @include ui.focus-ring;
  }
}
</style>
