import test from 'node:test';
import assert from 'node:assert/strict';
import { compressFile, compressBatch } from '../engine-client.js';
import { imageFormat } from '../output-format.js';

const png = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10, ...new Uint8Array(32)]);
const jpeg = new Uint8Array([255, 216, 255, 224, 0, 2]);
function worker(output, metadata = {}) {
  return {
    stopped: false,
    terminate() { this.stopped = true; },
    postMessage(message) {
      this.request = message;
      this.onmessage({ data: { type: 'result', buffer: output.slice().buffer, milliseconds: 1, ...metadata } });
    },
  };
}

test('format inspection uses actual signatures, including opaque PNG vs JPEG', () => {
  assert.equal(imageFormat(png), 'PNG');
  assert.equal(imageFormat(jpeg), 'JPG');
  for (const invalid of [new Uint8Array(), new Uint8Array([255, 216]), new Uint8Array([1, 2]), null]) assert.equal(imageFormat(invalid), null);
});

test('explicit JPEG permission reaches worker and result metadata follows actual output', async () => {
  const w = worker(jpeg, { format: 'JPG', mime: 'image/png', extension: 'png', converted: false });
  const result = await compressFile(new File([png], 'image.png'), 50, { outputPolicy: 'allow-jpeg', workerFactory: () => w });
  assert.equal(w.request.outputPolicy, 'allow-jpeg');
  assert.equal(result.format, 'JPG');
  assert.equal(result.mime, 'image/jpeg');
  assert.equal(result.extension, 'jpg');
  assert.equal(result.converted, true);
});

test('default mode omits policy and rejects an unexpected format change', async () => {
  const w = worker(jpeg);
  await assert.rejects(compressFile(new File([png], 'image.png'), 50, { workerFactory: () => w }), /输出策略/);
  assert.equal('outputPolicy' in w.request, false);
  assert.equal(w.stopped, true);
});

test('JPEG input never changes to PNG even when conversion is allowed', async () => {
  const input = new Uint8Array(100); input.set(jpeg);
  await assert.rejects(compressFile(new File([input], 'image.jpg'), 50, { outputPolicy: 'allow-jpeg', workerFactory: () => worker(png) }), /输出策略/);
});

test('declared format cannot disguise output bytes and allow mode rejects unknown bytes', async () => {
  for (const [output, metadata] of [[jpeg, { format: 'PNG' }], [new Uint8Array([1]), {}]]) {
    await assert.rejects(compressFile(new File([png], 'image.png'), 50, { outputPolicy: 'allow-jpeg', workerFactory: () => worker(output, metadata) }), /格式/);
  }
});

test('invalid policy is rejected before allocating single or pooled workers', async () => {
  const workerFactory = () => { throw new Error('must not create'); };
  await assert.rejects(compressFile(new File([png], 'image.png'), 50, { outputPolicy: 'automatic', workerFactory }), /输出策略/);
  await assert.rejects(compressBatch([{ file: new File([png], 'image.png') }], 50, { outputPolicy: 'automatic', workerFactory }), /输出策略/);
});

test('pooled workers receive policy per task and return actual format metadata', async () => {
  const results = [], workers = [];
  await compressBatch([1, 2].map(id => ({ id, file: new File([png], `${id}.png`), dimensions: { width: 1, height: 1 } })), 50, {
    outputPolicy: 'allow-jpeg', concurrency: 1,
    workerFactory: () => { const w = worker(jpeg); workers.push(w); return w; },
    onResult: (_, result) => results.push(result),
  });
  assert.equal(workers.length, 1);
  assert.equal(workers[0].request.outputPolicy, 'allow-jpeg');
  assert.equal(results.length, 2);
  assert.ok(results.every(r => r.mime === 'image/jpeg' && r.converted));
});
