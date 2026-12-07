import { computed, onBeforeUnmount, onMounted, ref, shallowRef, triggerRef, watch } from 'vue';
import { compressBatch } from '@engine/engine-client.js';
import { inspectFile, formatBytes, outputName } from '@engine/files.js';
import { createZip, downloadBlob } from '@engine/download.js';
import {
  documentPhase,
  errorMessage,
  type DocumentProgress,
  type ImageResult,
  type OutputPolicy,
  type QueueItem,
  type ToolKind,
} from '../product-types';

interface BatchOptions {
  signal: AbortSignal;
  outputPolicy: OutputPolicy;
  shouldProcess: (item: QueueItem) => boolean;
  onStart: (item: QueueItem) => void;
  onPhase: (item: QueueItem, phase: string) => void;
  onResult: (item: QueueItem, result: ImageResult) => void;
  onError: (item: QueueItem, error: Error) => void;
}
// Keep the framework-independent engine boundary typed without proxying inputs.
const runImages = compressBatch as unknown as (
  items: QueueItem[],
  strength: number,
  options: BatchOptions,
) => Promise<void>;
async function inspectDocument(file: File, options: { signal: AbortSignal }) {
  const { inspectDocx } = await import('@engine/docx.js');
  return inspectDocx(file, options) as unknown as Pick<
    QueueItem,
    'archive' | 'imageCount' | 'otherMediaCount'
  >;
}
async function runDocument(
  file: File,
  strength: number,
  options: {
    archive: object;
    enhanced: boolean;
    signal: AbortSignal;
    onProgress: (progress: DocumentProgress) => void;
  },
) {
  const { compressDocx } = await import('@engine/docx.js');
  const run = compressDocx as unknown as (
    file: File,
    strength: number,
    options: {
      archive: object;
      enhanced: boolean;
      signal: AbortSignal;
      onProgress: (progress: DocumentProgress) => void;
    },
  ) => Promise<Pick<QueueItem, 'blob' | 'milliseconds' | 'stats' | 'warnings'>>;
  return run(file, strength, options);
}

export function useCompressionQueue(kind: ToolKind) {
  const items = shallowRef<QueueItem[]>([]);
  const selectedId = ref<string | null>(null);
  const strength = ref(50);
  const outputPolicy = ref<OutputPolicy>('preserve');
  const enhanced = ref(false);
  const running = ref(false);
  const ingesting = ref(0);
  const packaging = ref(false);
  const revision = ref(0);
  const message = ref('');
  const selected = computed(() => items.value.find((item) => item.id === selectedId.value));
  let runToken = 0;
  let ingestionToken = 0;
  let packagingToken = 0;
  let disposed = false;
  let currentAbort: AbortController | undefined;
  const inspections = new Set<AbortController>();
  let frame: number | undefined;
  let toastTimer: ReturnType<typeof setTimeout> | undefined;

  // Coalesce high-frequency worker progress without proxying files or archives.
  function invalidate() {
    if (disposed || frame !== undefined) return;
    frame = requestAnimationFrame(() => {
      frame = undefined;
      triggerRef(items);
      revision.value++;
    });
  }
  function toast(text: string) {
    if (disposed) return;
    clearTimeout(toastTimer);
    message.value = text;
    toastTimer = setTimeout(() => {
      message.value = '';
    }, 5500);
  }
  function release(item: QueueItem) {
    item.removed = true;
    if (item.sourceUrl) URL.revokeObjectURL(item.sourceUrl);
    if (item.resultUrl) URL.revokeObjectURL(item.resultUrl);
    item.sourceUrl = undefined;
    item.resultUrl = undefined;
  }
  function clear() {
    ++runToken;
    ++ingestionToken;
    ++packagingToken;
    currentAbort?.abort();
    currentAbort = undefined;
    for (const controller of inspections) controller.abort();
    inspections.clear();
    items.value.forEach(release);
    items.value = [];
    selectedId.value = null;
    running.value = false;
    ingesting.value = 0;
    packaging.value = false;
    revision.value++;
  }
  function select(id: string) {
    selectedId.value = id;
  }
  function remove(id: string) {
    const item = items.value.find((value) => value.id === id);
    if (!item || item.status === 'running') return;
    release(item);
    items.value = items.value.filter((value) => value !== item);
    if (selectedId.value === id) selectedId.value = items.value[0]?.id ?? null;
    invalidate();
  }
  function previewFailed(id: string) {
    const item = items.value.find((value) => value.id === id);
    if (item) {
      item.previewFailed = true;
      invalidate();
    }
  }
  function previewDimensions(id: string, dimensions: { width: number; height: number }) {
    const item = items.value.find((value) => value.id === id);
    if (item && !item.dimensions) {
      item.dimensions = dimensions;
      invalidate();
    }
  }
  async function addFiles(files: File[]) {
    const token = ingestionToken;
    const controller = new AbortController();
    inspections.add(controller);
    ingesting.value++;
    try {
      for (const file of files) {
        if (disposed || token !== ingestionToken) break;
        const item: QueueItem = { id: crypto.randomUUID(), file, status: 'inspecting', error: '' };
        items.value.push(item);
        if (kind === 'word') selectedId.value ??= item.id;
        invalidate();
        try {
          const info =
            kind === 'word'
              ? await inspectDocument(file, { signal: controller.signal })
              : await inspectFile(file);
          if (disposed || token !== ingestionToken) break;
          if (item.removed) continue;
          Object.assign(item, info);
          if (kind === 'image') {
            item.sourceUrl = URL.createObjectURL(file);
            selectedId.value ??= item.id;
          }
          item.status = 'ready';
        } catch (error) {
          if (disposed || token !== ingestionToken) break;
          if (item.removed) continue;
          item.status = 'error';
          item.error = errorMessage(error);
        }
        invalidate();
      }
    } finally {
      inspections.delete(controller);
      if (!disposed && token === ingestionToken) {
        ingesting.value--;
        invalidate();
      }
    }
  }

  const canProcess = (item: QueueItem) =>
    kind === 'word' ? Boolean(item.archive) : Boolean(item.format);
  const canStart = computed(
    () => running.value || (!packaging.value && !ingesting.value && items.value.some(canProcess)),
  );
  const hasResults = computed(() => items.value.some((item) => item.blob));

  async function start() {
    if (running.value) {
      currentAbort?.abort();
      return;
    }
    if (!canStart.value) return;
    // Snapshot settings once: newly queued files and later edits cannot change a run.
    const usedStrength = strength.value;
    const usedOutputPolicy = outputPolicy.value;
    const usedEnhanced = enhanced.value;
    let pending = items.value.filter(
      (item) =>
        canProcess(item) &&
        (item.status !== 'done' ||
          item.usedStrength !== usedStrength ||
          (kind === 'image'
            ? (item.usedOutputPolicy ?? 'preserve') !== usedOutputPolicy
            : (item.usedEnhanced ?? false) !== usedEnhanced)),
    );
    if (!pending.length) pending = items.value.filter(canProcess);
    if (!pending.length) return;
    const token = ++runToken;
    const controller = new AbortController();
    currentAbort = controller;
    running.value = true;
    const live = (item: QueueItem) => !disposed && token === runToken && !item.removed;
    for (const item of pending) {
      if (item.resultUrl) URL.revokeObjectURL(item.resultUrl);
      item.blob = undefined;
      item.resultUrl = undefined;
      item.resultFormat = undefined;
      item.resultMime = undefined;
      item.resultExtension = undefined;
      item.converted = undefined;
      item.usedOutputPolicy = undefined;
      item.usedEnhanced = undefined;
      item.stats = undefined;
      item.progress = undefined;
      item.warnings = [];
      item.error = '';
      item.phase = '';
      item.status = 'ready';
    }
    invalidate();
    try {
      if (kind === 'image') {
        await runImages(pending, usedStrength, {
          signal: controller.signal,
          outputPolicy: usedOutputPolicy,
          shouldProcess: live,
          onStart(item) {
            if (live(item)) {
              item.status = 'running';
              item.phase = 'loading';
              invalidate();
            }
          },
          onPhase(item, phase) {
            if (live(item)) {
              item.phase = phase;
              invalidate();
            }
          },
          onResult(item, result) {
            if (!live(item)) return;
            item.resultFormat = result.format ?? item.format;
            item.resultMime =
              result.mime ?? (item.resultFormat === 'JPG' ? 'image/jpeg' : 'image/png');
            item.resultExtension =
              result.extension ?? (item.resultFormat === 'JPG' ? 'jpg' : 'png');
            item.converted = item.resultFormat !== item.format;
            item.blob = new Blob([result.buffer], { type: item.resultMime });
            item.resultUrl = URL.createObjectURL(item.blob);
            item.milliseconds = result.milliseconds;
            item.usedStrength = usedStrength;
            item.usedOutputPolicy = usedOutputPolicy;
            item.status = 'done';
            invalidate();
          },
          onError(item, error) {
            if (!live(item)) return;
            item.status = error.name === 'AbortError' ? 'cancelled' : 'error';
            item.error = error.name === 'AbortError' ? '' : error.message;
            invalidate();
          },
        });
      } else {
        // One expanded document at a time; its media still uses the existing
        // CPU/memory-aware image pool and bounded archive batches.
        for (const item of pending) {
          if (disposed || token !== runToken || controller.signal.aborted) break;
          if (!live(item) || !item.archive) continue;
          item.status = 'running';
          invalidate();
          try {
            const result = await runDocument(item.file, usedStrength, {
              archive: item.archive,
              enhanced: usedEnhanced,
              signal: controller.signal,
              onProgress(progress) {
                if (live(item)) {
                  item.progress = progress;
                  invalidate();
                }
              },
            });
            if (!live(item)) continue;
            Object.assign(item, result);
            item.usedStrength = usedStrength;
            item.usedEnhanced = usedEnhanced;
            item.status = 'done';
          } catch (error) {
            if (!live(item)) continue;
            item.status = controller.signal.aborted ? 'cancelled' : 'error';
            item.error = controller.signal.aborted ? '' : errorMessage(error);
          }
          invalidate();
        }
      }
    } catch (error) {
      if (token === runToken && !controller.signal.aborted) toast(errorMessage(error));
    } finally {
      if (!disposed && token === runToken) {
        for (const item of pending) {
          if (!item.removed && (item.status === 'ready' || item.status === 'running')) {
            item.status = controller.signal.aborted ? 'cancelled' : 'error';
            if (!controller.signal.aborted) item.error ||= '处理未完成，请重试。';
          }
        }
        running.value = false;
        currentAbort = undefined;
        invalidate();
      }
    }
  }

  function download(item?: QueueItem) {
    if (item?.blob)
      downloadBlob(
        item.blob,
        outputName(
          item.file.name,
          kind === 'word' ? 'docx' : (item.resultExtension ?? item.extension),
        ),
      );
  }
  async function downloadAll() {
    if (packaging.value || running.value || !hasResults.value) return;
    const entries = items.value
      .filter((item) => item.blob)
      .map((item) => ({
        name: outputName(
          item.file.name,
          kind === 'word' ? 'docx' : (item.resultExtension ?? item.extension),
        ),
        blob: item.blob!,
      }));
    const token = ++packagingToken;
    packaging.value = true;
    try {
      const zip = await createZip(entries);
      if (!disposed && token === packagingToken)
        downloadBlob(zip, kind === 'word' ? 'picoli-documents.zip' : 'picoli-images.zip');
    } catch (error) {
      if (token === packagingToken) toast(errorMessage(error));
    } finally {
      if (!disposed && token === packagingToken) packaging.value = false;
    }
  }

  const summary = computed(() => {
    const all = items.value;
    const active = all.filter((item) => item.status === 'running');
    const done = all.filter((item) => item.blob);
    const errors = all.filter((item) => item.status === 'error');
    const unit = kind === 'word' ? '份文档' : '张图片';
    if (active.length) {
      if (kind === 'word') return `${documentPhase(active[0]!.progress)} · ${active[0]!.file.name}`;
      if (active.length === 1) {
        const item = active[0]!;
        const phase =
          item.phase === 'loading'
            ? '加载压缩器'
            : item.phase === 'long-running'
              ? '大图耗时较长，仍在处理中，可随时停止'
              : '正在处理';
        return `${phase} · ${item.file.name}`;
      }
      return `正在并行处理 ${active.length} 张 · 已完成 ${done.length + errors.length}/${all.length}${active.some((item) => item.phase === 'long-running') ? ' · 大图耗时较长，可随时停止' : ''}`;
    }
    if (running.value) return '正在准备队列…';
    if (ingesting.value) return kind === 'word' ? '正在检查文档…' : '正在检查图片…';
    if (done.length)
      return `已完成 ${done.length} ${unit} · 共减少 ${formatBytes(done.reduce((sum, item) => sum + item.file.size - item.blob!.size, 0))}${errors.length ? ` · ${errors.length} 个文件未完成` : ''}`;
    if (errors.length) return `${errors.length} 个文件未完成，可移除或重试`;
    if (all.some((item) => item.status === 'cancelled')) return '已停止，可继续处理或清空队列';
    return all.length ? `${all.length} ${unit}，等待处理` : '准备好，就开始。';
  });

  const abort = () => currentAbort?.abort();
  watch(running, (value) => {
    document.body.dataset.processing = String(value);
  });
  onMounted(() => window.addEventListener('pagehide', abort));
  onBeforeUnmount(() => {
    // SPA navigation does not dispatch pagehide.
    disposed = true;
    clear();
    if (frame !== undefined) cancelAnimationFrame(frame);
    clearTimeout(toastTimer);
    window.removeEventListener('pagehide', abort);
    delete document.body.dataset.processing;
  });
  return {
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
    invalidate,
    download,
    downloadAll,
  };
}
