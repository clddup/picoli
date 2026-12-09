// Exercise the actual standalone web-target WASM in Node, without frontend code.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { crc32, deflateSync } from 'node:zlib';
import { decodeLosslessPng } from '../../../scripts/wasm-bench-fixtures.mjs';

const packageDir = resolve(process.env.WASM_PACKAGE_DIR || fileURLToPath(new URL('../../../target/wasm-pkg', import.meta.url)));
const { initSync, baseline_encode, compress_experimental, compress_with_policy, compression_memory_plan, baseline_capabilities } = await import(pathToFileURL(resolve(packageDir, 'picoli_wasm.js')).href);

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
const compiledModule = new WebAssembly.Module(readFileSync(resolve(packageDir, 'picoli_wasm_bg.wasm')));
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
assert.equal(JSON.parse(compression_memory_plan(huge)).memory_mib, 2048);
const overflowHeader = Buffer.from(largeHeader); overflowHeader.writeUInt32BE(0xffffffff, 0); overflowHeader.writeUInt32BE(0xffffffff, 4);
const overflow = Buffer.concat([input.subarray(0, 8), chunk('IHDR', overflowHeader), chunk('IDAT', deflateSync(Buffer.concat(rows))), chunk('IEND', Buffer.alloc(0))]);
assert.throws(() => compression_memory_plan(overflow), /overflow|limit/i);
const zero = Buffer.from(compress_experimental(input, 0));
assert.ok(zero.length < input.length, 'strength 0 must attempt compression');
const referencePixels = decodeLosslessPng(input), zeroPixels = decodeLosslessPng(zero);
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
assert.deepEqual(Buffer.from(compress_with_policy(input, 50, undefined, 'preserve')), result);
assert.deepEqual(Buffer.from(compress_with_policy(input, 50, undefined, 'allow-jpeg')), result, 'real transparency must keep the PNG path');
assert.throws(() => compress_with_policy(input, 50, undefined, 'automatic'), /output policy/);
const opaqueHeader = Buffer.alloc(13);
opaqueHeader.writeUInt32BE(192); opaqueHeader.writeUInt32BE(160, 4); opaqueHeader[8] = 8; opaqueHeader[9] = 6;
const opaqueRows = [];
for (let y = 0; y < 160; y++) {
  const row = Buffer.alloc(1 + 192 * 4);
  for (let x = 0; x < 192; x++) {
    const h = Math.imul(Math.imul(x, 0x9e37) ^ Math.imul(y, 0x85eb), 0xc2b2) >>> 0;
    const noise = ((h >>> 12) & 255) % 9, p = 1 + x * 4;
    row[p] = Math.floor(x * 230 / 192) + noise;
    row[p + 1] = Math.floor(y * 230 / 160) + noise;
    row[p + 2] = Math.floor((x + y) * 230 / 352) + noise;
    row[p + 3] = 255;
  }
  opaqueRows.push(row);
}
const opaque = Buffer.concat([input.subarray(0, 8), chunk('IHDR', opaqueHeader), chunk('IDAT', deflateSync(Buffer.concat(opaqueRows), { level: 0 })), chunk('IEND', Buffer.alloc(0))]);
const normalPng = Buffer.from(compress_experimental(opaque, 50));
const bestFormat = Buffer.from(compress_with_policy(opaque, 50, undefined, 'allow-jpeg'));
assert.deepEqual(bestFormat.subarray(0, 3), Buffer.from([255, 216, 255]));
assert.ok(bestFormat.length < normalPng.length, 'JPEG must beat the complete normal PNG result');
const jpegPlan = JSON.parse(compression_memory_plan(bestFormat));
assert.equal(jpegPlan.width, 192); assert.equal(jpegPlan.height, 160);
assert.deepEqual(Buffer.from(compress_with_policy(bestFormat, 50, undefined, 'allow-jpeg')), Buffer.from(compress_experimental(bestFormat, 50)), 'JPEG input keeps existing behavior');
const gamma = Buffer.alloc(4); gamma.writeUInt32BE(45455);
const colorHeaders = Buffer.concat([chunk('sRGB', Buffer.from([0])), chunk('gAMA', gamma)]);
const taggedOpaque = Buffer.concat([opaque.subarray(0, 33), colorHeaders, opaque.subarray(33)]);
const taggedNormal = Buffer.from(compress_experimental(taggedOpaque, 50));
assert.ok(taggedNormal.includes(chunk('gAMA', gamma)), 'same-format output retains standard gamma');
assert.ok(taggedNormal.includes(chunk('sRGB', Buffer.from([0]))), 'same-format output retains sRGB');
const taggedBest = Buffer.from(compress_with_policy(taggedOpaque, 50, undefined, 'allow-jpeg'));
assert.equal(taggedBest[0], 255, 'standard gamma must not disable the optional JPEG path');
assert.ok(taggedBest.length < taggedNormal.length);
assert.equal(JSON.parse(compression_memory_plan(taggedBest)).format, 'jpeg');
const taggedAlpha = Buffer.concat([input.subarray(0, 33), colorHeaders, input.subarray(33)]);
const taggedAlphaResult = Buffer.from(compress_with_policy(taggedAlpha, 50, undefined, 'allow-jpeg'));
assert.equal(taggedAlphaResult[0], 137, 'real alpha still cannot become JPEG');
assert.ok(taggedAlphaResult.includes(chunk('gAMA', gamma)));
assert.throws(() => compression_memory_plan(Buffer.concat([opaque.subarray(0, 33), chunk('gAMA', gamma), opaque.subarray(33)])), /gamma/);
const trailer = Buffer.from('opaque application footer\0\xff\xd8\xff\xd9', 'latin1');
const jpegWithTrailer = Buffer.concat([bestFormat, trailer]);
const trailerPlan = JSON.parse(compression_memory_plan(jpegWithTrailer));
assert.equal(trailerPlan.required_memory_bytes, jpegPlan.required_memory_bytes + 2 * trailer.length);
assert.deepEqual(Buffer.from(baseline_encode(jpegWithTrailer, 'png', 0)), Buffer.from(baseline_encode(bestFormat, 'png', 0)), 'application trailers cannot change decoded pixels');
for (const strength of [0, 50, 100]) {
  const output = Buffer.from(compress_experimental(jpegWithTrailer, strength));
  const outputPlan = JSON.parse(compression_memory_plan(output));
  assert.equal(outputPlan.width, jpegPlan.width); assert.equal(outputPlan.height, jpegPlan.height);
  assert.equal(outputPlan.format, 'jpeg');
  assert.ok(output.length <= jpegWithTrailer.length);
}
assert.throws(() => compress_experimental(Buffer.concat([bestFormat.subarray(0, -2), Buffer.from('footer without EOI')])), /JPEG/);
console.log(`Core WASM smoke passed: ${input.length} -> ${result.length} B; zero-strength ${zero.length} B; optional format ${normalPng.length} PNG -> ${bestFormat.length} JPEG B; application trailers supported; defaults/transparency unchanged.`);
