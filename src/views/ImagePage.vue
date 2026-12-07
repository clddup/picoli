<script setup lang="ts">
import ToolHero from '../components/ToolHero.vue';
import QueuePanel from '../components/QueuePanel.vue';
import ImageComparison from '../components/ImageComparison.vue';
import ToolNotes from '../components/ToolNotes.vue';
import { useCompressionQueue } from '../composables/useCompressionQueue';
const {
  items,
  selectedId,
  selected,
  strength,
  outputPolicy,
  enhanced,
  running,
  ingesting,
  packaging,
  revision,
  message,
  canStart,
  hasResults,
  summary,
  addFiles,
  start,
  clear,
  select,
  remove,
  previewFailed,
  previewDimensions,
  download,
  downloadAll,
} = useCompressionQueue('image');
</script>

<template>
  <ToolHero kind="image" />
  <div class="workspace">
    <QueuePanel
      v-model:strength="strength"
      v-model:output-policy="outputPolicy"
      v-model:enhanced="enhanced"
      kind="image"
      :items="items"
      :selected-id="selectedId"
      :revision="revision"
      :running="running"
      :ingesting="ingesting"
      :packaging="packaging"
      :can-start="canStart"
      :has-results="hasResults"
      :summary="summary"
      @files="addFiles"
      @start="start"
      @clear="clear"
      @select="select"
      @remove="remove"
      @download="download"
      @download-all="downloadAll"
      @preview-failed="previewFailed"
    />
    <ImageComparison
      :item="selected"
      :revision="revision"
      @preview-failed="previewFailed"
      @dimensions="previewDimensions"
    />
  </div>
  <ToolNotes kind="image" />
  <div id="toast" class="toast" role="status" aria-live="polite" :hidden="!message">
    {{ message }}
  </div>
</template>
