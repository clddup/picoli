<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useId } from 'vue';
defineProps<{ label: string }>();
const id = useId();
const root = ref<HTMLDivElement>();
const hovered = ref(false);
const focused = ref(false);
const pinned = ref(false);
const dismissed = ref(false);
const open = computed(() => !dismissed.value && (hovered.value || focused.value || pinned.value));
function dismiss() {
  pinned.value = false;
  dismissed.value = true;
}
function toggle() {
  if (pinned.value) dismiss();
  else {
    pinned.value = true;
    dismissed.value = false;
  }
}
function enter(event: PointerEvent) {
  if (event.pointerType !== 'mouse') return;
  hovered.value = true;
  dismissed.value = false;
}
function focusout(event: FocusEvent) {
  if (!root.value?.contains(event.relatedTarget as Node | null)) focused.value = false;
}
function outside(event: PointerEvent) {
  if (event.target instanceof Node && !root.value?.contains(event.target)) dismiss();
}
function escape(event: KeyboardEvent) {
  if (event.key === 'Escape' && open.value) {
    dismiss();
    event.stopPropagation();
  }
}
onMounted(() => {
  document.addEventListener('pointerdown', outside);
  document.addEventListener('keydown', escape);
});
onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', outside);
  document.removeEventListener('keydown', escape);
});
</script>

<template>
  <div ref="root" class="info-popover" @pointerleave="hovered = false" @focusout="focusout">
    <div class="info-heading">
      <slot name="label" />
      <button
        class="info-trigger"
        type="button"
        :aria-label="label"
        :aria-controls="id"
        :aria-describedby="open ? id : undefined"
        :aria-expanded="open"
        @pointerenter="enter"
        @focus="
          focused = true;
          dismissed = false;
        "
        @click="toggle"
      >
        <span aria-hidden="true">?</span>
      </button>
    </div>
    <div :id="id" class="info-popup" role="tooltip" :hidden="!open">
      <slot />
    </div>
  </div>
</template>

<style scoped lang="scss">
.info-heading {
  display: flex;
  align-items: center;
  gap: 9px;
  min-height: 28px;
  font-size: 12px;
}
.info-trigger {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 28px;
  height: 28px;
  padding: 4px;
  border: 1px solid #3c5271;
  border-radius: 50%;
  color: #a5d9ee;
  background: #17283e;
  font: 12px var(--mono);
  &:hover,
  &[aria-expanded='true'] {
    border-color: #72bddc;
    color: #ddf2ff;
  }
}
.info-popup {
  margin-top: 10px;
  padding: 12px 14px;
  border: 1px solid #3c587a;
  border-radius: ui.$radius;
  color: #b9cce6;
  background: #12243a;
  box-shadow: 0 6px 20px #0002;
  font-size: 11px;
  line-height: 1.9;
}
</style>
