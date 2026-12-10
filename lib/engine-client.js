/** Run the shared Rust compressor off the main thread, with real cancellation. */
import { getWasmModule } from './wasm-module.js';
import { imageFormat, formatDetails, normalizeOutputPolicy } from './output-format.js';
const DEFAULT_WORKER_FACTORY = () => new Worker(new URL('./compress-worker.js', import.meta.url), { type: 'module' });
const RECYCLE_PIXELS = 4_000_000;
const RECYCLE_BYTES = 4 * 1024 * 1024;

function normalizeMemoryOption(memoryMiB) {
  if (memoryMiB !== undefined && memoryMiB !== 'auto' && (!Number.isInteger(memoryMiB) || memoryMiB < 16)) {
    throw new Error('内存预算必须是不少于 16 MiB 的整数，或留空自动适配。');
  }
  return memoryMiB === 'auto' ? undefined : memoryMiB;
}

function runOnWorker(worker, file, strength, requestedMemoryMiB, { signal, outputPolicy = 'preserve', onPhase = () => {}, moduleLoader = getWasmModule, timeout = 900000, slowAfter = 180000, terminateOnFinish = true } = {}) {
  return new Promise((resolve, reject) => {
    let settled = false;
    let timer;
    let slowTimer;
    let compressing = false;
    let moduleRequested = false;
    let sourceFormat;
    const clearHandlers = () => {
      const noop = () => {};
      worker.onmessage = noop;
      worker.onerror = noop;
      worker.onmessageerror = noop;
    };
    const finish = (error, value, forceTerminate = false) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clearTimeout(slowTimer);
      signal?.removeEventListener('abort', abort);
      clearHandlers();
      if (terminateOnFinish || forceTerminate || error) worker.terminate();
      if (error) reject(error); else resolve(value);
    };
    const abort = () => finish(new DOMException('已停止压缩。', 'AbortError'), null, true);
    const armTimer = () => {
      clearTimeout(timer);
      clearTimeout(slowTimer);
      // Keep a short loading watchdog; legitimate compression may take longer.
      timer = setTimeout(() => finish(new Error(compressing
        ? '这张图片处理超时，已停止。可改用 CLI，或降低强度后重试。'
        : '压缩器加载超时，已停止。请检查网络后重试。'), null, true), compressing ? timeout : Math.min(timeout, 180000));
      if (compressing && slowAfter < timeout) {
        slowTimer = setTimeout(() => {
          if (settled) return;
          try { onPhase('long-running'); } catch (error) { finish(error, null, true); }
        }, slowAfter);
      }
    };
    try {
      signal?.addEventListener('abort', abort, { once: true });
      if (signal?.aborted) return abort();
      armTimer();
      worker.onerror = event => {
        event.preventDefault?.();
        finish(new Error('压缩器加载或运行失败。请刷新页面重试，或检查浏览器是否支持 WebAssembly。'), null, true);
      };
      worker.onmessageerror = () => finish(new Error('无法读取压缩器返回的数据，请重试。'), null, true);
      worker.onmessage = ({ data }) => {
        if (settled) return;
        try {
          if (data?.type === 'wasm-module-request') {
            if (!moduleRequested) {
              moduleRequested = true;
              Promise.resolve().then(() => {
                if (!settled) return moduleLoader();
              }).then(module => {
                // WebAssembly.Module is structured-cloned, not transferred. Its
                // compiled code survives worker recycling; each heap stays local.
                if (!settled) worker.postMessage({ type: 'wasm-module', module });
              }).catch(error => finish(error, null, true));
            }
          } else if (data?.type === 'phase') {
            if (data.phase === 'compressing' && !compressing) {
              compressing = true;
              armTimer();
            }
            onPhase(data.phase);
          } else if (data?.type === 'error') {
            finish(new Error(data.message || '图片处理失败。'), null, true);
          } else if (data?.type === 'result') {
            if (!(data.buffer instanceof ArrayBuffer) || !data.buffer.byteLength) throw new Error('压缩器没有返回有效文件。');
            if (data.buffer.byteLength > file.size) throw new Error('结果大于原图，已拒绝该结果。');
            const format = imageFormat(new Uint8Array(data.buffer));
            if ((outputPolicy === 'allow-jpeg' || data.format != null) && !format) throw new Error('压缩器返回了不支持的图片格式。');
            if (format && data.format != null && data.format !== format) throw new Error('压缩器返回的格式与图片内容不一致。');
            if (sourceFormat && format && sourceFormat !== format && (outputPolicy !== 'allow-jpeg' || sourceFormat !== 'PNG' || format !== 'JPG')) throw new Error('压缩器返回了不符合输出策略的图片格式。');
            const details = format ? { ...formatDetails(format), converted: Boolean(sourceFormat && sourceFormat !== format) } : {};
            finish(null, { buffer: data.buffer, milliseconds: data.milliseconds, ...details });
          }
        } catch (error) {
          finish(error, null, true);
        }
      };
      file.arrayBuffer().then(input => {
        if (!settled) {
          sourceFormat = imageFormat(new Uint8Array(input));
          const message = { type: 'compress', input, strength };
          if (outputPolicy !== 'preserve') message.outputPolicy = outputPolicy;
          if (requestedMemoryMiB !== undefined) message.memoryMiB = requestedMemoryMiB;
          worker.postMessage(message, [input]);
        }
      }).catch(error => finish(error, null, true));
    } catch (error) {
      finish(error, null, true);
    }
  });
}

export function compressFile(file, strength, { signal, memoryMiB, outputPolicy, onPhase = () => {}, workerFactory = DEFAULT_WORKER_FACTORY, moduleLoader = getWasmModule, timeout = 900000, slowAfter = 180000 } = {}) {
  if (signal?.aborted) return Promise.reject(new DOMException('已停止压缩。', 'AbortError'));
  let requestedMemoryMiB;
  let policy;
  try {
    policy = normalizeOutputPolicy(outputPolicy);
    requestedMemoryMiB = normalizeMemoryOption(memoryMiB);
  } catch (error) {
    return Promise.reject(error);
  }
  let worker;
  try {
    worker = workerFactory();
  } catch (error) {
    return Promise.reject(error);
  }
  return runOnWorker(worker, file, strength, requestedMemoryMiB, {
    signal,
    outputPolicy: policy,
    onPhase,
    moduleLoader,
    timeout,
    slowAfter,
    terminateOnFinish: true,
  });
}

/** Choose default batch concurrency from hardware cores, leaving headroom for the UI thread. */
export function defaultConcurrency(hardwareConcurrency = globalThis.navigator?.hardwareConcurrency) {
  if (!Number.isFinite(hardwareConcurrency) || hardwareConcurrency < 1) return 2;
  const cores = Math.floor(hardwareConcurrency);
  if (cores <= 2) return 1;
  if (cores <= 4) return cores - 1;
  return Math.min(6, cores - 1);
}

const MiB = 1024 * 1024;

/** Scheduling target, NOT an image admission cap or a measurement of free RAM.
 * Device Memory is coarse/unavailable on some browsers; reserve most of the
 * reported RAM for the OS, browser, previews and results. Oversized tasks still
 * run alone, with Rust's automatic per-image plan unchanged.
 */
export function defaultBatchMemoryBytes(deviceMemory = globalThis.navigator?.deviceMemory) {
  return Number.isFinite(deviceMemory) && deviceMemory > 0
    ? Math.max(128 * MiB, Math.floor(deviceMemory * 1024 * MiB / 4))
    : 512 * MiB;
}

/** Mirrors core's 56 bytes/pixel working-set model, plus preview/engine headroom.
 * JPEG metadata is conservatively bounded by input size (core adds 48 bytes per
 * retained metadata byte). Unknown dimensions must never count as a small task.
 */
export function estimatedTaskBytes(entry) {
  const { width, height } = entry.dimensions ?? {};
  const pixels = width * height;
  if (!Number.isSafeInteger(width) || width <= 0 || !Number.isSafeInteger(height) || height <= 0 || !Number.isSafeInteger(pixels)) return Infinity;
  const bytes = entry.file?.size ?? 0;
  const jpeg = entry.format ? entry.format === 'JPG'
    : entry.mime ? entry.mime === 'image/jpeg' : /\.jpe?g$/i.test(entry.file?.name ?? '');
  const estimate = pixels * 64 + bytes * (jpeg ? 50 : 2) + 16 * MiB;
  return Number.isSafeInteger(estimate) ? Math.max(128 * MiB, estimate) : Infinity;
}

function shouldRecycleWorker(entry) {
  const pixels = entry.dimensions ? entry.dimensions.width * entry.dimensions.height : Infinity;
  const bytes = entry.file?.size ?? 0;
  return pixels >= RECYCLE_PIXELS || bytes >= RECYCLE_BYTES;
}

/**
 * CPU- and estimated-memory-aware pool. Small tasks may backfill available space,
 * but at most `concurrency` times before a waiting large task gets priority.
 * `shouldProcess` is checked again at dispatch so removed items do no hidden work.
 * Idle workers' retained high-water estimates count toward the scheduling target.
 */
function createWorkerPool(strength, {
  signal,
  concurrency = defaultConcurrency(),
  memoryBudgetBytes = defaultBatchMemoryBytes(),
  workerFactory = DEFAULT_WORKER_FACTORY,
  moduleLoader = getWasmModule,
} = {}) {
  if (signal?.aborted) throw new DOMException('已停止压缩。', 'AbortError');
  const maxSlots = Number.isFinite(concurrency) ? Math.max(1, Math.min(8, Math.floor(concurrency))) : defaultConcurrency();
  if (!Number.isFinite(memoryBudgetBytes) || memoryBudgetBytes <= 0) throw new Error('Invalid batch memory target.');
  const queue = [];
  const idleWorkers = [];
  const liveWorkers = new Set();
  const controller = new AbortController();
  let activeBytes = 0;
  let activeCount = 0;
  let failure;
  let closed = false;
  let settled = false;
  let resolveDone;
  let rejectDone;
  const done = new Promise((resolve, reject) => { resolveDone = resolve; rejectDone = reject; });
  // A producer can still be reading the archive when a consumer fails.
  // Keep the error observable by close/run without an unhandled rejection.
  void done.catch(() => {});
  const abort = () => { controller.abort(); queueMicrotask(pump); };
  signal?.addEventListener('abort', abort, { once: true });
  const fail = error => { failure ??= error; abort(); };
  const discard = record => {
    liveWorkers.delete(record);
    try { record.worker.terminate(); } catch {}
  };
  const acquire = memoryBytes => {
    idleWorkers.sort((a, b) => a.memoryBytes - b.memoryBytes);
    const selected = idleWorkers.find(record => record.memoryBytes >= memoryBytes) ?? idleWorkers.at(-1);
    let record = selected ? idleWorkers.splice(idleWorkers.indexOf(selected), 1)[0] : undefined;
    if (record && activeBytes + Math.max(record.memoryBytes, memoryBytes) > memoryBudgetBytes) {
      discard(record);
      record = undefined;
    }
    const reserved = Math.max(record?.memoryBytes ?? 0, memoryBytes);
    let idleBytes = idleWorkers.reduce((sum, idle) => sum + idle.memoryBytes, 0);
    while (idleWorkers.length && activeBytes + reserved + idleBytes > memoryBudgetBytes) {
      const idle = idleWorkers.pop();
      idleBytes -= idle.memoryBytes;
      discard(idle);
    }
    if (!record) {
      record = { worker: workerFactory(), memoryBytes: reserved };
      liveWorkers.add(record);
    }
    record.memoryBytes = reserved;
    return record;
  };
  const finish = () => {
    if (settled || activeCount || queue.length || (!closed && !controller.signal.aborted)) return;
    settled = true;
    signal?.removeEventListener('abort', abort);
    for (const record of liveWorkers) discard(record);
    if (failure) rejectDone(failure); else resolveDone();
  };
  const execute = async task => {
    let record;
    let reserved = 0;
    const options = task.options;
    try {
      options.onStart(task.entry);
      if (!options.shouldProcess(task.entry)) return;
      let result;
      try {
        if (controller.signal.aborted) throw new DOMException('已停止压缩。', 'AbortError');
        record = acquire(task.bytes);
        reserved = record.memoryBytes;
        activeBytes += reserved;
        result = await runOnWorker(record.worker, task.entry.file, strength, options.memoryMiB, {
          signal: controller.signal, outputPolicy: options.outputPolicy, moduleLoader,
          timeout: options.timeout, slowAfter: options.slowAfter, terminateOnFinish: false,
          onPhase: phase => options.onPhase(task.entry, phase),
        });
      } catch (error) {
        if (record) liveWorkers.delete(record);
        record = undefined;
        if (!failure) options.onError(task.entry, error);
        return;
      }
      options.onResult(task.entry, result);
      if (shouldRecycleWorker(task.entry)) discard(record);
      else idleWorkers.push(record);
      record = undefined;
    } catch (error) {
      fail(error);
    } finally {
      if (record) discard(record);
      activeBytes -= reserved;
      activeCount -= 1;
      task.resolve();
      queueMicrotask(pump);
    }
  };
  const pump = () => {
    if (settled) return;
    try {
      for (let i = queue.length - 1; i >= 0; i--) {
        if (controller.signal.aborted || !queue[i].options.shouldProcess(queue[i].entry)) {
          queue.splice(i, 1)[0].resolve();
        }
      }
      while (queue.length && activeCount < maxSlots && !controller.signal.aborted) {
        let index = -1;
        for (let i = 0; i < queue.length; i++) {
          const task = queue[i];
          const estimate = estimatedTaskBytes(task.entry);
          task.bytes = Number.isFinite(estimate) ? estimate : Math.max(memoryBudgetBytes, activeBytes + 1);
          if (activeCount === 0 || activeBytes + task.bytes <= memoryBudgetBytes) { index = i; break; }
          if (task.bypasses >= maxSlots) break;
        }
        if (index < 0) break;
        for (let i = 0; i < index; i++) queue[i].bypasses += 1;
        const [task] = queue.splice(index, 1);
        activeCount += 1;
        void execute(task);
      }
    } catch (error) {
      fail(error);
    }
    finish();
  };
  return {
    add(entry, options) {
      if (failure) throw failure;
      if (closed || settled) throw new Error('Compression session is closed.');
      if (controller.signal.aborted) throw new DOMException('已停止压缩。', 'AbortError');
      const completion = new Promise(resolve => { queue.push({ entry, options, bypasses: 0, resolve }); });
      queueMicrotask(pump);
      return completion;
    },
    check() { if (failure) throw failure; },
    abort(error) { if (error) failure ??= error; abort(); },
    close() { closed = true; queueMicrotask(pump); return done; },
  };
}

/** Keep workers across bounded submissions; close once the document producer ends.
 * Pool configuration is fixed by the first run (including injected test workers).
 * Each submission keeps its own callbacks, memory option and output policy.
 */
export function createCompressionSession() {
  let pool;
  let poolStrength;
  let closed = false;
  let failure;
  return {
    async run(entries, strength, options = {}) {
      if (failure) throw failure;
      if (closed) throw new Error('Compression session is closed.');
      const { shouldProcess = () => true, onStart = () => {}, onPhase = () => {}, onResult = () => {}, onError = () => {} } = options;
      const settings = {
        timeout: 900000, slowAfter: 180000, ...options,
        shouldProcess, onStart, onPhase, onResult, onError,
        memoryMiB: normalizeMemoryOption(options.memoryMiB),
        outputPolicy: normalizeOutputPolicy(options.outputPolicy),
      };
      if (!pool) { pool = createWorkerPool(strength, options); poolStrength = strength; }
      else if (strength !== poolStrength) throw new Error('Compression strength cannot change within a session.');
      const tasks = entries.map(entry => pool.add(entry, settings));
      await Promise.all(tasks);
      pool.check();
    },
    abort(error) { failure ??= error; closed = true; pool?.abort(error); },
    async close() { closed = true; await pool?.close(); if (failure) throw failure; },
  };
}

/** A standalone batch still owns and closes its pool; Word supplies one session. */
export async function compressBatch(entries, strength, { session, ...options } = {}) {
  if (session) return session.run(entries, strength, options);
  const owned = createCompressionSession();
  try {
    await owned.run(entries, strength, options);
  } finally {
    await owned.close();
  }
}
