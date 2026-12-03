import test from 'node:test';
import assert from 'node:assert/strict';
import { createWasmModuleLoader } from '../wasm-module.js';

const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]);
const module = new WebAssembly.Module(bytes);
const response = (mime = 'application/wasm') => new Response(bytes, { headers: { 'Content-Type': mime } });

test('lazy page cache shares one fetch/streaming compilation across concurrent and later callers', async () => {
  let fetched = 0, compiled = 0;
  const load = createWasmModuleLoader({
    fetchModule: async () => { fetched++; return response(); },
    wasm: { compile: WebAssembly.compile, compileStreaming: async r => { compiled++; return WebAssembly.compileStreaming(r); } },
  });
  assert.equal(fetched, 0);
  const first = load();
  assert.equal(load(), first);
  const [a, b] = await Promise.all([first, load()]);
  assert.ok(a instanceof WebAssembly.Module);
  assert.equal(a, b);
  assert.equal(await load(), a);
  assert.equal(fetched, 1);
  assert.equal(compiled, 1);
});

test('wrong MIME and missing streaming API compile the original response without refetching', async () => {
  for (const mime of ['application/octet-stream', 'application/wasm']) {
    let fetched = 0, compiled = 0;
    const load = createWasmModuleLoader({
      fetchModule: async () => { fetched++; return response(mime); },
      wasm: {
        compile: async value => { compiled++; return WebAssembly.compile(value); },
        ...(mime !== 'application/wasm' ? { compileStreaming: () => { throw new Error('wrong MIME must not stream'); } } : {}),
      },
    });
    assert.ok(await load() instanceof WebAssembly.Module);
    assert.equal(fetched, 1);
    assert.equal(compiled, 1);
  }
});

test('HTTP and compilation failures are visible and do not poison later retries', async () => {
  for (const failure of ['http', 'compile']) {
    let fetched = 0;
    const load = createWasmModuleLoader({
      fetchModule: async () => {
        fetched++;
        if (fetched === 1 && failure === 'http') return new Response('', { status: 503 });
        if (fetched === 1 && failure === 'compile') return new Response('invalid wasm', { headers: { 'Content-Type': 'application/wasm' } });
        return response();
      },
    });
    await assert.rejects(load(), failure === 'http' ? /HTTP 503/ : WebAssembly.CompileError);
    assert.ok(await load() instanceof WebAssembly.Module);
    assert.equal(fetched, 2);
    await load(); assert.equal(fetched, 2);
  }
});

test('a timed out fetch is aborted, reports a loading error rather than user cancellation, and can retry', async () => {
  let fetched = 0, signal;
  const load = createWasmModuleLoader({
    timeout: 5,
    wasm: { compile: async () => module, compileStreaming: async () => module },
    fetchModule: async (_, options) => {
      fetched++; signal = options.signal;
      if (fetched > 1) return response();
      return new Promise((_, reject) => signal.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')), { once: true }));
    },
  });
  await assert.rejects(load(), error => error.name !== 'AbortError' && /加载超时/.test(error.message));
  assert.equal(signal.aborted, true);
  assert.ok(await load() instanceof WebAssembly.Module);
  assert.equal(fetched, 2);
});

test('a late completion after the deadline cannot replace a successful retry cache', async () => {
  let firstResolve, fetched = 0;
  const load = createWasmModuleLoader({
    timeout: 5,
    wasm: { compile: async () => module, compileStreaming: async () => module },
    fetchModule: () => ++fetched === 1 ? new Promise(resolve => { firstResolve = resolve; }) : Promise.resolve(response()),
  });
  await assert.rejects(load(), /加载超时/);
  const retried = await load();
  firstResolve(response());
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(await load(), retried);
  assert.equal(fetched, 2);
});

test('unsupported WebAssembly fails lazily without fetching', async () => {
  let fetched = false;
  const load = createWasmModuleLoader({ wasm: null, fetchModule: () => { fetched = true; } });
  await assert.rejects(load(), /不支持 WebAssembly/);
  assert.equal(fetched, false);
});
