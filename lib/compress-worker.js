import { initSync, compress_experimental, compress_with_policy } from './pkg/picoli_wasm.js';
import { imageFormat, formatDetails, normalizeOutputPolicy } from './output-format.js';

let initialized = false;
let initPromise = null;
let busy = false;
let receiveModule;

async function ensureInit() {
  if (initialized) return;
  if (!initPromise) {
    initPromise = new Promise((resolve, reject) => {
      receiveModule = module => {
        if (module instanceof WebAssembly.Module) resolve(module);
        else reject(new Error('压缩器未收到有效的 WebAssembly 模块。'));
      };
      self.postMessage({ type: 'wasm-module-request' });
    }).then(module => {
      initSync({ module });
      initialized = true;
    }).catch(error => {
      receiveModule = null;
      initPromise = null;
      throw error;
    });
  }
  await initPromise;
}

// Reuses the compiled WASM instance across small/medium files; callers
// terminate the worker after large images or batch completion to reclaim heap.
self.onmessage = async ({ data }) => {
  if (data?.type === 'wasm-module') {
    const receive = receiveModule;
    receiveModule = null;
    receive?.(data.module);
    return;
  }
  if (busy || data?.type !== 'compress' || !(data.input instanceof ArrayBuffer)) return;
  busy = true;
  try {
    const start = performance.now();
    const outputPolicy = normalizeOutputPolicy(data.outputPolicy);
    if (!initialized) {
      self.postMessage({ type: 'phase', phase: 'loading' });
      await ensureInit();
    }
    const input = new Uint8Array(data.input);
    self.postMessage({ type: 'phase', phase: 'compressing' });
    // Omit memoryMiB to adapt automatically to each image inside the Rust core.
    const encoded = outputPolicy === 'allow-jpeg'
      ? compress_with_policy(input, data.strength, data.memoryMiB ?? undefined, outputPolicy)
      : data.memoryMiB == null
        ? compress_experimental(input, data.strength)
        : compress_experimental(input, data.strength, data.memoryMiB);
    const sourceFormat = imageFormat(input);
    const format = imageFormat(encoded);
    if (!sourceFormat || !format || (format !== sourceFormat && (outputPolicy !== 'allow-jpeg' || sourceFormat !== 'PNG' || format !== 'JPG'))) throw new Error('压缩器返回了不符合输出策略的图片格式。');
    const details = { ...formatDetails(format), converted: format !== sourceFormat };
    const buffer = encoded.byteOffset === 0 && encoded.byteLength === encoded.buffer.byteLength
      ? encoded.buffer : encoded.slice().buffer;
    self.postMessage({ type: 'result', buffer, milliseconds: performance.now() - start, ...details }, [buffer]);
  } catch (error) {
    self.postMessage({ type: 'error', message: error instanceof Error ? error.message : String(error) });
  } finally {
    busy = false;
  }
};
