<script setup lang="ts">
const strength = defineModel<number>({ required: true });
defineProps<{ disabled: boolean; document?: boolean }>();
</script>

<template>
  <div class="settings">
    <div class="setting-label">
      <label for="strength"
        >{{ document ? '图片压缩强度' : '压缩强度' }} <span>STRENGTH</span></label
      ><output id="strength-value" for="strength">{{ strength }}</output>
    </div>
    <input
      id="strength"
      v-model.number="strength"
      class="strength-range"
      type="range"
      min="0"
      max="100"
      step="1"
      :disabled="disabled"
      :style="{ '--fill': `${strength}%` }"
      aria-describedby="strength-hint"
    />
    <div class="strength-labels">
      <span>更少改动</span
      ><button
        id="reset-strength"
        class="text-button"
        type="button"
        :disabled="disabled"
        @click="strength = 50"
      >
        默认 50</button
      ><span>更小体积</span>
    </div>
    <p id="strength-hint" class="setting-hint">
      {{
        document
          ? '沿用图片压缩器的画质约束，不缩小图片尺寸。最低强度仍会尝试压缩，不保证能缩小。'
          : '数值越高，允许的失真越大。它不是画质保留百分比。最低强度仍会尝试压缩，不保证能缩小。'
      }}
    </p>
  </div>
</template>
