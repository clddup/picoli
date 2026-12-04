import test from 'node:test';
import assert from 'node:assert/strict';
import { compressFile, compressBatch } from '../engine-client.js';
import { createWasmModuleLoader } from '../wasm-module.js';

const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
const module = new WebAssembly.Module(bytes);
const file = new File([new Uint8Array(100)], 'test.png');
const flush = () => new Promise(resolve => setImmediate(resolve));
function worker() {
  return {
    stops: 0, modules: [], transfers: [], initialized: false,
    terminate() { this.stops++; },
    finish() { this.onmessage({ data: { type: 'phase', phase: 'compressing' } }); this.onmessage({ data: { type: 'result', buffer: new Uint8Array([1, 2]).buffer, milliseconds: 1 } }); },
    postMessage(data, transfer) {
      if (data.type === 'compress') {
        this.transfers.push(transfer);
        if (this.initialized) this.finish();
        else {
          this.onmessage({ data: { type: 'phase', phase: 'loading' } });
          this.onmessage({ data: { type: 'wasm-module-request' } });
        }
      } else if (data.type === 'wasm-module') {
        assert.equal(transfer, undefined, 'compiled module must be cloned, not transferred');
        this.modules.push(data.module); this.initialized = true; this.finish();
      }
    },
  };
}

test('the worker receives a compiled module while image bytes still use transfer', async () => {
  const w = worker(); let loads = 0;
  const output = await compressFile(file, 77, { workerFactory: () => w, moduleLoader: async () => { loads++; return module; } });
  assert.equal(output.buffer.byteLength, 2);
  assert.deepEqual(w.modules, [module]);
  assert.equal(w.transfers[0].length, 1);
  assert.ok(w.transfers[0][0] instanceof ArrayBuffer);
  assert.equal(loads, 1); assert.equal(w.stops, 1);
});

test('concurrent workers and fresh workers in later batches fetch and compile only once', async () => {
  let fetched = 0, compiled = 0;
  const moduleLoader = createWasmModuleLoader({
    fetchModule: async () => { fetched++; return new Response(bytes, { headers: { 'Content-Type': 'application/wasm' } }); },
    wasm: { compile: async () => module, compileStreaming: async () => { compiled++; return module; } },
  });
  const workers = [];
  const workerFactory = () => { const w = worker(); workers.push(w); return w; };
  const entries = Array.from({ length: 6 }, (_, i) => ({ id: i, file, dimensions: { width: 64, height: 64 } }));
  await compressBatch(entries, 50, { concurrency: 3, workerFactory, moduleLoader });
  assert.equal(workers.length, 3);
  await compressBatch(entries, 50, { concurrency: 3, workerFactory, moduleLoader });
  assert.equal(workers.length, 6);
  assert.ok(workers.every(w => w.stops === 1 && w.modules.length === 1 && w.modules[0] === module));
  assert.equal(fetched, 1); assert.equal(compiled, 1);
});

test('large workers are still recycled between images while compiled code is reused', async () => {
  let fetched = 0;
  const moduleLoader = createWasmModuleLoader({
    fetchModule: async () => { fetched++; return new Response(bytes); },
    wasm: { compile: async () => module },
  });
  const workers = [];
  const entries = [1, 2].map(id => ({ id, file, dimensions: { width: 4464, height: 3173 } }));
  await compressBatch(entries, 50, { moduleLoader, workerFactory: () => { const w = worker(); workers.push(w); return w; } });
  assert.equal(workers.length, 2);
  assert.ok(workers.every(w => w.stops === 1 && w.modules[0] === module));
  assert.equal(fetched, 1);
});

test('abort during shared loading terminates the worker without posting a late module or aborting peers', async () => {
  let resolveModule, calls = 0;
  const loading = new Promise(resolve => { resolveModule = resolve; });
  const moduleLoader = () => { calls++; return loading; };
  const first = worker(), second = worker(), controller = new AbortController();
  const canceled = compressFile(file, 50, { signal: controller.signal, moduleLoader, workerFactory: () => first });
  const peer = compressFile(file, 50, { moduleLoader, workerFactory: () => second });
  await flush(); controller.abort();
  await assert.rejects(canceled, { name: 'AbortError' });
  resolveModule(module);
  assert.equal((await peer).buffer.byteLength, 2);
  await flush();
  assert.equal(first.stops, 1); assert.deepEqual(first.modules, []);
  assert.equal(second.stops, 1); assert.deepEqual(second.modules, [module]);
  assert.equal(calls, 2);
});

test('duplicate module requests are coalesced and loader errors terminate the worker', async () => {
  for (const fails of [false, true]) {
    const w = worker(); let loads = 0;
    const original = w.postMessage.bind(w);
    w.postMessage = (data, transfer) => {
      original(data, transfer);
      if (data.type === 'compress') w.onmessage({ data: { type: 'wasm-module-request' } });
    };
    const pending = compressFile(file, 50, { workerFactory: () => w, moduleLoader: async () => { loads++; if (fails) throw new Error('HTTP 503'); return module; } });
    if (fails) await assert.rejects(pending, /HTTP 503/); else await pending;
    assert.equal(loads, 1); assert.equal(w.stops, 1);
  }
});

test('module clone errors reject cleanly and the cached code remains usable for another worker', async () => {
  const w = worker(), original = w.postMessage.bind(w);
  w.postMessage = (data, transfer) => {
    if (data.type === 'wasm-module') throw new DOMException('cannot clone', 'DataCloneError');
    original(data, transfer);
  };
  const moduleLoader = () => Promise.resolve(module);
  await assert.rejects(compressFile(file, 50, { workerFactory: () => w, moduleLoader }), { name: 'DataCloneError' });
  assert.equal(w.stops, 1);
  assert.equal((await compressFile(file, 50, { workerFactory: () => worker(), moduleLoader })).buffer.byteLength, 2);
});

test('loading watchdog still stops a worker waiting for a module', async () => {
  const w = worker();
  await assert.rejects(compressFile(file, 50, { workerFactory: () => w, moduleLoader: () => new Promise(() => {}), timeout: 5 }), /加载超时/);
  assert.equal(w.stops, 1);
});
