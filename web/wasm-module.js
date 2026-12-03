/** Cache compiled code only, never an instance or its growing image-processing heap.
 * Concurrent workers and later batches share the same promise. An individual
 * task's cancellation must not abort a load still needed by another worker.
 */
export function createWasmModuleLoader({
  url = new URL('./pkg/picoli_wasm_bg.wasm', import.meta.url),
  fetchModule = (path, options) => fetch(path, options),
  wasm = globalThis.WebAssembly,
  timeout = 180000,
} = {}) {
  let cached;
  return () => {
    if (cached) return cached;
    const controller = new AbortController();
    let timer;
    const deadline = new Promise((_, reject) => {
      timer = setTimeout(() => {
        reject(new Error('压缩器模块加载超时，请重试。'));
        controller.abort();
      }, timeout);
    });
    const load = async () => {
      if (typeof wasm?.compile !== 'function') throw new Error('浏览器不支持 WebAssembly，请升级浏览器后重试。');
      const response = await fetchModule(url, { signal: controller.signal });
      controller.signal.throwIfAborted();
      if (!response.ok) throw new Error(`压缩器模块加载失败（HTTP ${response.status}），请重试。`);
      // Wrong/missing MIME and older streaming APIs use the same single response,
      // not a second fetch. Actual compilation errors remain visible to callers.
      const mime = response.headers.get('Content-Type')?.trim().toLowerCase();
      if (mime === 'application/wasm' && typeof wasm.compileStreaming === 'function') {
        return wasm.compileStreaming(response);
      }
      return wasm.compile(await response.arrayBuffer());
    };
    cached = Promise.race([load(), deadline]).finally(() => clearTimeout(timer)).catch(error => {
      cached = undefined;
      throw error;
    });
    return cached;
  };
}

// ES module identity scopes this cache to the current page/build URL.
export const getWasmModule = createWasmModuleLoader();
