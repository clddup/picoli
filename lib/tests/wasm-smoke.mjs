// Execute the actual built web-target WASM in Node (not a browser test).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { deflateSync } from 'node:zlib';
import { Worker } from 'node:worker_threads';
import { initSync, compress_experimental, compression_memory_plan, baseline_capabilities } from '../pkg/picoli_wasm.js';
import { crc32 } from '../download.js';
import { decodeLosslessPng } from '../../scripts/wasm-bench-fixtures.mjs';

function chunk(type, data) {
  const name = Buffer.from(type);
  const result = Buffer.alloc(12 + data.length);
  result.writeUInt32BE(data.length);
  name.copy(result, 4); data.copy(result, 8);
  result.writeUInt32BE(crc32(Buffer.concat([name, data])), 8 + data.length);
  return result;
}
const header = Buffer.alloc(13);
header.writeUInt32BE(64, 0); header.writeUInt32BE(64, 4); header[8] = 8; header[9] = 6;
const rows = [];
for (let y = 0; y < 64; y++) {
  const row = Buffer.alloc(1 + 64 * 4);
  for (let x = 0; x < 64; x++) {
    const offset = 1 + x * 4;
    row[offset] = x < 32 ? 50 : 200;
    row[offset + 1] = y < 32 ? 80 : 180;
    row[offset + 2] = 120;
    row[offset + 3] = (x + y) % 8 === 0 ? 0 : 255;
  }
  rows.push(row);
}
const input = Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', header), chunk('IDAT', deflateSync(Buffer.concat(rows), { level: 0 })), chunk('IEND', Buffer.alloc(0))]);
const compiledModule = new WebAssembly.Module(readFileSync(new URL('../pkg/picoli_wasm_bg.wasm', import.meta.url)));
initSync({ module: compiledModule });
const plan = JSON.parse(compression_memory_plan(input));
assert.equal(plan.memory_mib, 128);
assert.equal(plan.width, 64); assert.equal(plan.height, 64); assert.equal(plan.format, 'png');
assert.ok(plan.required_memory_bytes <= 128 * 1024 * 1024);
const largeHeader = Buffer.from(header); largeHeader.writeUInt32BE(4464, 0); largeHeader.writeUInt32BE(3173, 4);
// Incorrect entropy length on purpose: preflight reads headers, not pixels.
const headerOnly = Buffer.concat([input.subarray(0, 8), chunk('IHDR', largeHeader), chunk('IDAT', deflateSync(Buffer.concat(rows))), chunk('IEND', Buffer.alloc(0))]);
const largePlan = JSON.parse(compression_memory_plan(headerOnly));
assert.equal(largePlan.memory_mib, 1024);
assert.equal(largePlan.width, 4464); assert.equal(largePlan.height, 3173);
assert.throws(() => compress_experimental(headerOnly, 50, 128), /budget/);
const hugeHeader = Buffer.from(largeHeader); hugeHeader.writeUInt32BE(5000, 0); hugeHeader.writeUInt32BE(5000, 4);
const huge = Buffer.concat([input.subarray(0, 8), chunk('IHDR', hugeHeader), chunk('IDAT', deflateSync(Buffer.concat(rows))), chunk('IEND', Buffer.alloc(0))]);
const hugePlan = JSON.parse(compression_memory_plan(huge));
assert.equal(hugePlan.memory_mib, 2048);
const overflowHeader = Buffer.from(largeHeader); overflowHeader.writeUInt32BE(0xffffffff, 0); overflowHeader.writeUInt32BE(0xffffffff, 4);
const overflow = Buffer.concat([input.subarray(0, 8), chunk('IHDR', overflowHeader), chunk('IDAT', deflateSync(Buffer.concat(rows))), chunk('IEND', Buffer.alloc(0))]);
assert.throws(() => compression_memory_plan(overflow), /overflow|limit/i);
const zeroResult = Buffer.from(compress_experimental(input, 0));
assert.ok(zeroResult.length < input.length, 'strength 0 optimizes the uncompressed PNG instead of bypassing work');
const referencePixels = decodeLosslessPng(input), zeroPixels = decodeLosslessPng(zeroResult);
assert.equal(zeroPixels.width, referencePixels.width);
assert.equal(zeroPixels.height, referencePixels.height);
for (let i = 0; i < referencePixels.pixels.length; i += 4) {
  assert.equal(zeroPixels.pixels[i + 3], referencePixels.pixels[i + 3], 'alpha stays exact at every strength');
  if (referencePixels.pixels[i + 3] === 0) assert.deepEqual(zeroPixels.pixels.subarray(i, i + 3), referencePixels.pixels.subarray(i, i + 3), 'hidden RGB stays exact at every strength');
}
const result = Buffer.from(compress_experimental(input));
assert.deepEqual(result, Buffer.from(compress_experimental(input, 50, 128)));
assert.ok(result.length <= input.length);
assert.deepEqual(result.subarray(0, 8), input.subarray(0, 8));
assert.equal(result.readUInt32BE(16), 64); assert.equal(result.readUInt32BE(20), 64);
assert.equal(JSON.parse(baseline_capabilities()).default_strength_percent, 50);
assert.throws(() => compress_experimental(new Uint8Array([0, 1, 2])));
console.log(`Actual WASM smoke passed: ${input.length} -> ${result.length} B; zero-strength ${zeroResult.length} B with transparency protection; defaults unchanged.`);

async function checkClonedWorker() {
  const worker = new Worker(new URL('./worker-smoke-adapter.mjs', import.meta.url));
  let requests = 0, pending;
  worker.on('message', data => {
    try {
      if (data.type === 'wasm-module-request') {
        assert.equal(++requests, 1, 'a live worker requests the compiled module only once');
        worker.postMessage({ type: 'wasm-module', module: compiledModule });
      } else if (data.type === 'result') pending?.resolve(data);
      else if (data.type === 'error') pending?.reject(new Error(data.message));
    } catch (error) { pending?.reject(error); }
  });
  worker.on('error', error => pending?.reject(error));
  worker.on('exit', code => pending?.reject(new Error(`worker exited early: ${code}`)));
  try {
    for (const strength of [50, 0]) {
      let timer;
      try {
        const reply = new Promise((resolve, reject) => {
          pending = { resolve, reject };
          timer = setTimeout(() => reject(new Error('cloned worker timed out')), 20000);
        });
        const copy = Uint8Array.from(input).buffer;
        worker.postMessage({ type: 'compress', input: copy, strength }, [copy]);
        const actual = await reply;
        assert.deepEqual(Buffer.from(actual.buffer), strength === 0 ? zeroResult : result);
        assert.ok(actual.milliseconds >= 0);
      } finally {
        clearTimeout(timer);
        pending = null;
      }
    }
    assert.equal(requests, 1);
  } finally { await worker.terminate(); }
}
await checkClonedWorker();
await checkClonedWorker();
console.log('Real compression workers passed: one compiled module cloned into two fresh workers, reused within each worker, no worker fetch, byte-identical outputs.');
