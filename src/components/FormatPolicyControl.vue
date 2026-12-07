<script setup lang="ts">
import InfoPopover from './InfoPopover.vue';
import type { OutputPolicy, ToolKind } from '../product-types';
const outputPolicy = defineModel<OutputPolicy>('outputPolicy', { required: true });
const enhanced = defineModel<boolean>('enhanced', { required: true });
defineProps<{ kind: ToolKind; disabled: boolean; mixed: boolean }>();
</script>

<template>
  <div class="settings format-settings">
    <InfoPopover :label="kind === 'word' ? '增强压缩说明' : '自动择优说明'">
      <template #label>
        <label v-if="kind === 'word'" class="enhanced-label" for="enhanced">
          <input
            id="enhanced"
            v-model="enhanced"
            type="checkbox"
            role="switch"
            :disabled="disabled"
            aria-describedby="format-policy-hint"
          />
          <span class="switch-track" aria-hidden="true"></span>
          增强压缩
        </label>
        <span v-else id="output-policy-label">输出格式</span>
      </template>
      <p>仅对完全不透明的 PNG 尝试 JPEG；透明或半透明 PNG 保持 PNG，JPEG 照常压缩。</p>
      <p>
        JPEG 通过画质约束，且比压缩后的 PNG 更小时才会采用，否则保留
        PNG。尝试不代表一定转换，且会增加耗时。
      </p>
      <p>
        JPEG
        是有损格式，文字、线条等细节可能变化；体积更小不代表画质更好。建议对比结果并保留原文件。
      </p>
    </InfoPopover>
    <fieldset
      v-if="kind === 'image'"
      class="output-choices"
      :disabled="disabled"
      aria-labelledby="output-policy-label"
      aria-describedby="format-policy-hint"
    >
      <label :class="{ active: outputPolicy === 'preserve' }">
        <input v-model="outputPolicy" type="radio" name="output-policy" value="preserve" />
        保持原格式
      </label>
      <label :class="{ active: outputPolicy === 'allow-jpeg' }">
        <input v-model="outputPolicy" type="radio" name="output-policy" value="allow-jpeg" />
        自动择优（允许 JPEG）
      </label>
    </fieldset>
    <p id="format-policy-hint" class="setting-hint">
      {{
        kind === 'word' || outputPolicy === 'allow-jpeg'
          ? '尝试转换图片格式，可能减小体积，但耗时更长'
          : '默认不转换图片格式，保留原尺寸与透明度。'
      }}
    </p>
    <p v-if="kind === 'image' && mixed && outputPolicy === 'allow-jpeg'" class="setting-hint">
      仅对不透明 PNG 生效，JPEG 照常压缩
    </p>
  </div>
</template>

<style scoped lang="scss">
.format-settings {
  padding-top: 15px;
}
.enhanced-label {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  position: relative;
  cursor: pointer;
  input {
    position: absolute;
    width: 36px;
    height: 22px;
    margin: 0;
    opacity: 0;
    &:focus-visible + .switch-track {
      outline: 2px solid var(--accent);
      outline-offset: 4px;
    }
    &:checked + .switch-track {
      background: #2163a0;
      border-color: #6ccef5;
      &::after {
        transform: translateX(14px);
        background: #d9f5ff;
      }
    }
    &:disabled ~ * {
      opacity: 0.45;
    }
  }
  &:has(input:disabled) {
    cursor: not-allowed;
    color: var(--dim);
  }
}
.switch-track {
  display: inline-block;
  width: 36px;
  height: 22px;
  flex-shrink: 0;
  padding: 3px;
  border: 1px solid #4a6383;
  border-radius: 12px;
  background: #1a2a41;
  &::after {
    content: '';
    display: block;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: #a0b5cf;
    transition: transform 0.15s;
  }
}
.output-choices {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  min-width: 0;
  margin: 10px 0 0;
  padding: 0;
  border: 0;
  label {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    padding: 9px 10px;
    border: 1px solid #354a69;
    border-radius: ui.$radius;
    background: #142036;
    color: #a8bdd9;
    font-size: 11px;
    cursor: pointer;
    &.active {
      border-color: #5ca0ca;
      color: #d4efff;
      background: #15334c;
    }
  }
  input {
    margin: 0;
    accent-color: #67d5fa;
  }
  &:disabled label {
    cursor: not-allowed;
    opacity: 0.45;
  }
}
</style>
