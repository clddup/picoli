// Actual WASM, browser-worker protocol, ZIP and OPC conversion together.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { Worker } from 'node:worker_threads';
import { initSync, compress_experimental, compress_with_policy, compression_memory_plan } from '../pkg/picoli_wasm.js';
import { compressBatch } from '../engine-client.js';
import { compressDocx } from '../docx.js';
import { imageFormat } from '../output-format.js';
import { policyPng, policyWord } from './output-policy-fixtures.mjs';
import { unzipParts } from './docx-fixtures.mjs';

const compiled = await WebAssembly.compile(await readFile(new URL('../pkg/picoli_wasm_bg.wasm', import.meta.url)));
initSync({ module: compiled });
const opaque = policyPng(), transparent = policyPng({ alpha: 254 });
const normal = Buffer.from(compress_experimental(opaque, 50));
const enhanced = Buffer.from(compress_with_policy(opaque, 50, undefined, 'allow-jpeg'));
assert.equal(imageFormat(enhanced), 'JPG'); assert.ok(enhanced.length < normal.length);
assert.deepEqual(Buffer.from(compress_with_policy(transparent, 50, undefined, 'allow-jpeg')), Buffer.from(compress_experimental(transparent, 50)));
const tagged = Buffer.from(compress_with_policy(policyPng({ metadata: true }), 50, undefined, 'allow-jpeg'));
assert.equal(imageFormat(tagged), 'JPG');
assert.ok(tagged.includes(Buffer.from('ICC_PROFILE\0'))); assert.ok(tagged.includes(Buffer.from('Exif\0\0')));
let created = 0, terminated = 0;
function workerFactory() {
  const worker = new Worker(new URL('./worker-smoke-adapter.mjs', import.meta.url)); created++;
  const adapter = { onmessage: null, onerror: null, onmessageerror: null, postMessage: (...args) => worker.postMessage(...args), terminate() { terminated++; void worker.terminate(); } };
  worker.on('message', data => adapter.onmessage?.({ data }));
  worker.on('error', error => adapter.onerror?.({ message: error.message, preventDefault() {} }));
  worker.on('messageerror', error => adapter.onmessageerror?.(error));
  return adapter;
}
const imageBatch = (entries, strength, options) => compressBatch(entries, strength, { ...options, workerFactory, moduleLoader: () => compiled, concurrency: 2 });
const jpeg = await readFile(new URL('../../scripts/fixtures/photo-noise.jpg', import.meta.url));
const records = [];
for (const store of [true, false]) {
  const input = policyWord(jpeg, { store }), original = unzipParts(await input.arrayBuffer());
  const ordinary = await compressDocx(input, 50, { imageBatch });
  const result = await compressDocx(input, 50, { imageBatch, enhanced: true });
  const parts = unzipParts(await result.blob.arrayBuffer());
  assert.ok(result.blob.size < ordinary.blob.size, 'enhanced fixture must beat ordinary compression after ZIP/XML overhead');
  assert.ok(result.stats.converted >= 1); assert.equal(result.stats.skipped, 0);
  const destination = 'word/media/photo-noise-picoli-1.jpg';
  assert.ok(!parts.has('word/media/photo-noise.png'));
  assert.equal(imageFormat(parts.get(destination).data), 'JPG');
  assert.ok(parts.has('word/media/photo-noise.jpg'), 'existing JPEG name must not be overwritten');
  const typeXml = parts.get('[Content_Types].xml').data.toString();
  assert.ok(typeXml.includes(`PartName="/${destination}" ContentType="image/jpeg"`));
  assert.ok(typeXml.includes('Extension="png" ContentType="image/png"'));
  for (const name of ['word/_rels/document.xml.rels', 'word/_rels/header1.xml.rels']) {
    const xml = parts.get(name).data.toString();
    assert.ok(xml.includes('Id="rIdImage1"')); assert.ok(xml.includes('media/photo-noise-picoli-1.jpg')); assert.ok(!xml.includes('media/photo-noise.png'));
  }
  for (const [name, part] of original) {
    if (name === '[Content_Types].xml' || name.endsWith('.rels') || name.startsWith('word/media/')) continue;
    assert.deepEqual(parts.get(name).local, part.local, 'body/layout/nonmedia ZIP records stay byte-identical: ' + name);
  }
  for (const [name, part] of parts) if (/word\/media\/.*\.(png|jpg)$/.test(name)) {
    const plan = JSON.parse(compression_memory_plan(part.data)); assert.ok(plan.width > 0 && plan.height > 0);
    assert.equal(imageFormat(part.data), name.endsWith('.jpg') ? 'JPG' : 'PNG');
  }
  assert.equal(created, terminated);
  records.push({ zip: store ? 'store' : 'deflate', input_bytes: input.size, ordinary_bytes: ordinary.blob.size, enhanced_bytes: result.blob.size, converted: result.stats.converted });
}
console.log(JSON.stringify({ actual_wasm_format_policy: true, tagged_metadata: true, opaque_alpha_and_transparency: true, docx_enhanced_cases: records.length, all_workers_released: created === terminated, records }, null, 2));
