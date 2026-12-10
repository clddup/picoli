import test, { afterEach } from 'node:test';
import assert from 'node:assert/strict';
import { compressBatch, createCompressionSession, defaultConcurrency, defaultBatchMemoryBytes, estimatedTaskBytes } from '../engine-client.js';

function makeEntry(name, { bytes = 100, dimensions } = {}) {
  return {
    id: name,
    file: new File([new Uint8Array(bytes)], name),
    dimensions,
  };
}

test('defaultConcurrency scales cleanly with hardware cores', () => {
  assert.equal(defaultConcurrency(1), 1);
  assert.equal(defaultConcurrency(2), 1);
  assert.equal(defaultConcurrency(4), 3);
  assert.equal(defaultConcurrency(8), 6);
  assert.equal(defaultConcurrency(16), 6);
  assert.equal(defaultConcurrency(null), 2);
  assert.equal(defaultConcurrency(NaN), 2);
});

const MiB = 1024 * 1024;

test('memory target uses coarse device RAM with a conservative fallback', () => {
  assert.equal(defaultBatchMemoryBytes(null), 512 * MiB);
  assert.equal(defaultBatchMemoryBytes(2), 512 * MiB);
  assert.equal(defaultBatchMemoryBytes(8), 2048 * MiB);
  assert.equal(defaultBatchMemoryBytes(0.25), 128 * MiB);
});

test('working-set estimate follows pixels, input and metadata, not discrete image tiers', () => {
  const small = estimatedTaskBytes(makeEntry('small.png', { bytes: 200_000, dimensions: { width: 800, height: 600 } }));
  const medium = estimatedTaskBytes(makeEntry('medium.png', { bytes: 500_000, dimensions: { width: 2000, height: 2000 } }));
  const huge = estimatedTaskBytes(makeEntry('huge.png', { bytes: 6_000_000, dimensions: { width: 4464, height: 3173 } }));
  assert.equal(small, 128 * MiB);
  assert.ok(medium > small && huge > medium);
  assert.equal(estimatedTaskBytes(makeEntry('unknown.png')), Infinity);
  assert.equal(estimatedTaskBytes(makeEntry('invalid.png', { dimensions: { width: -2, height: -2 } })), Infinity);
  assert.equal(estimatedTaskBytes({ ...makeEntry('renamed.jpg', { bytes: 500_000, dimensions: { width: 2000, height: 2000 } }), format: 'PNG' }), medium);
  assert.ok(estimatedTaskBytes(makeEntry('metadata.jpg', { bytes: 500_000, dimensions: { width: 2000, height: 2000 } })) > medium);
});

test('compressBatch runs multiple small images concurrently, reuses workers, and terminates all workers on finish', async () => {
  const workers = [];
  let inFlight = 0;
  let peakInFlight = 0;
  const workerFactory = () => {
    const worker = {
      runs: 0,
      stopped: false,
      terminate() { this.stopped = true; },
      postMessage(data) {
        this.runs += 1;
        inFlight += 1;
        peakInFlight = Math.max(peakInFlight, inFlight);
        this.onmessage?.({ data: { type: 'phase', phase: 'compressing' } });
        setTimeout(() => {
          inFlight -= 1;
          this.onmessage?.({ data: { type: 'result', buffer: new Uint8Array([1, 2, 3]).buffer, milliseconds: 15 } });
        }, 10);
      },
    };
    workers.push(worker);
    return worker;
  };

  const entries = Array.from({ length: 6 }, (_, i) => makeEntry(`img-${i}.jpg`, { bytes: 50, dimensions: { width: 500, height: 500 } }));
  const completed = [];
  await compressBatch(entries, 50, {
    concurrency: 3,
    workerFactory,
    onResult: (entry, res) => completed.push([entry.id, res.buffer.byteLength]),
  });

  assert.equal(completed.length, 6);
  assert.equal(peakInFlight, 3);
  assert.equal(workers.length, 3, 'workers should be reused across the 6 small images');
  assert.ok(workers.every(w => w.stopped), 'all workers must be terminated when batch finishes');
});

test('compressBatch isolates huge images and recycles their worker immediately', async () => {
  const workers = [];
  let inFlight = 0;
  let peakDuringHuge = 0;
  const workerFactory = () => {
    const worker = {
      stopped: false,
      terminate() { this.stopped = true; },
      postMessage(data) {
        inFlight += 1;
        if (data.input.byteLength > 1000) peakDuringHuge = Math.max(peakDuringHuge, inFlight);
        setTimeout(() => {
          inFlight -= 1;
          this.onmessage?.({ data: { type: 'result', buffer: new Uint8Array([1]).buffer, milliseconds: 10 } });
        }, 10);
      },
    };
    workers.push(worker);
    return worker;
  };

  const huge = makeEntry('huge.png', { bytes: 2000, dimensions: { width: 4464, height: 3173 } });
  const small = makeEntry('small.png', { bytes: 50, dimensions: { width: 400, height: 400 } });
  const done = [];
  await compressBatch([huge, small], 50, {
    concurrency: 4,
    workerFactory,
    onResult: entry => done.push(entry.id),
  });

  assert.deepEqual(done, ['huge.png', 'small.png']);
  assert.equal(peakDuringHuge, 1);
  assert.equal(workers.length, 2, 'huge image worker must be terminated instead of reused');
  assert.ok(workers.every(w => w.stopped));
});

test('compressBatch abort terminates all live workers and skips unstarted entries', async () => {
  const workers = [];
  const controller = new AbortController();
  let startedCount = 0;
  const workerFactory = () => {
    const worker = {
      stopped: false,
      terminate() { this.stopped = true; },
      postMessage() {
        startedCount += 1;
        if (startedCount === 2) controller.abort();
      },
    };
    workers.push(worker);
    return worker;
  };

  const entries = Array.from({ length: 5 }, (_, i) => makeEntry(`img-${i}.png`, { bytes: 50, dimensions: { width: 400, height: 400 } }));
  const errors = [];
  await compressBatch(entries, 50, {
    concurrency: 2,
    signal: controller.signal,
    workerFactory,
    onError: (entry, err) => errors.push([entry.id, err.name]),
  });

  assert.equal(workers.length, 2);
  assert.ok(workers.every(w => w.stopped));
  assert.equal(errors.length, 2);
  assert.ok(errors.every(([, name]) => name === 'AbortError'));
});

const flush = () => new Promise(resolve => setImmediate(resolve));
const testControllers = new Set();
afterEach(() => {
  for (const controller of testControllers) controller.abort();
  testControllers.clear();
});
function controlledPool() {
  const workers = [];
  const requests = [];
  const controller = new AbortController();
  testControllers.add(controller);
  return {
    workers, requests, signal: controller.signal,
    workerFactory() {
      const worker = {
        stopped: false,
        terminate() { this.stopped = true; },
        postMessage(data) {
          requests.push({ worker: this, data, finish: () => this.onmessage?.({ data: { type: 'result', buffer: new ArrayBuffer(1), milliseconds: 1 } }) });
        },
      };
      workers.push(worker);
      return worker;
    },
  };
}
const smallEntry = id => makeEntry(id, { dimensions: { width: 500, height: 500 } });
const largeEntry = id => makeEntry(id, { dimensions: { width: 2200, height: 2000 } });

test('small tasks backfill memory behind a waiting large task', async () => {
  const pool = controlledPool();
  const starts = [];
  const batch = compressBatch([smallEntry('first'), largeEntry('large'), smallEntry('last')], 50, {
    ...pool, concurrency: 4, memoryBudgetBytes: 384 * MiB, onStart: e => starts.push(e.id),
  });
  await flush();
  assert.deepEqual(starts, ['first', 'last']);
  pool.requests[0].finish();
  await flush();
  assert.equal(starts.length, 2, 'large task still cannot fit alongside last');
  pool.requests[1].finish();
  await flush();
  assert.deepEqual(starts, ['first', 'last', 'large']);
  pool.requests[2].finish();
  await batch;
  assert.ok(pool.workers.every(w => w.stopped));
});

test('bounded backfill cannot starve a waiting large image', async () => {
  const pool = controlledPool();
  const starts = [];
  const batch = compressBatch([smallEntry('first'), largeEntry('large'), ...Array.from({ length: 4 }, (_, i) => smallEntry(`small-${i}`))], 50, {
    ...pool, concurrency: 2, memoryBudgetBytes: 384 * MiB, onStart: e => starts.push(e.id),
  });
  await flush();
  pool.requests[1].finish();
  await flush();
  pool.requests[2].finish();
  await flush();
  assert.deepEqual(starts, ['first', 'small-0', 'small-1']);
  pool.requests[0].finish();
  await flush();
  assert.equal(starts[3], 'large');
  pool.requests[3].finish();
  await flush();
  pool.requests[4].finish();
  pool.requests[5].finish();
  await batch;
});

test('removed queued entries are skipped before worker dispatch', async () => {
  const pool = controlledPool();
  const entries = [smallEntry('first'), smallEntry('removed'), smallEntry('last')];
  const visible = new Set(entries);
  const starts = [];
  const batch = compressBatch(entries, 50, {
    ...pool, concurrency: 1, shouldProcess: e => visible.has(e), onStart: e => starts.push(e.id),
  });
  await flush();
  visible.delete(entries[1]);
  pool.requests[0].finish();
  await flush();
  assert.deepEqual(starts, ['first', 'last']);
  pool.requests[1].finish();
  await batch;
  assert.equal(pool.requests.length, 2);
});

test('unknown dimensions and tasks above memory target run alone, never get rejected by scheduler', async () => {
  const pool = controlledPool();
  const batch = compressBatch([makeEntry('unknown'), largeEntry('above-target'), smallEntry('small')], 50, {
    ...pool, concurrency: 6, memoryBudgetBytes: 128 * MiB,
  });
  await flush();
  assert.equal(pool.requests.length, 1);
  pool.requests[0].finish();
  await flush();
  assert.equal(pool.requests.length, 2);
  pool.requests[1].finish();
  await flush();
  assert.equal(pool.requests.length, 3);
  pool.requests[2].finish();
  await batch;
});

test('idle heaps are reclaimed before a larger task is dispatched', async () => {
  const pool = controlledPool();
  const medium = id => makeEntry(id, { dimensions: { width: 2000, height: 1500 } });
  const batch = compressBatch([medium('a'), medium('b'), largeEntry('large')], 50, {
    ...pool, concurrency: 3, memoryBudgetBytes: 400 * MiB,
  });
  await flush();
  assert.equal(pool.requests.length, 2);
  pool.requests[0].finish();
  await flush();
  assert.equal(pool.requests.length, 2);
  pool.requests[1].finish();
  await flush();
  assert.equal(pool.requests.length, 3);
  assert.equal(pool.workers.length, 2, 'reuse one heap, do not construct a third worker');
  assert.equal(pool.workers.filter(w => w.stopped).length, 1, 'discard the other idle heap before the large allocation');
  pool.requests[2].finish();
  await batch;
  assert.ok(pool.workers.every(w => w.stopped));
});

test('reused workers reserve their retained high-water estimate, not just the new small image', async () => {
  const pool = controlledPool();
  const medium = makeEntry('medium', { dimensions: { width: 2000, height: 1500 } });
  const batch = compressBatch([medium, smallEntry('a'), smallEntry('b'), smallEntry('c')], 50, {
    ...pool, concurrency: 3, memoryBudgetBytes: 400 * MiB,
  });
  await flush();
  assert.equal(pool.requests.length, 2);
  pool.requests[0].finish();
  await flush();
  assert.equal(pool.requests.length, 3, 'the grown heap prevents starting two more small tasks');
  pool.requests[1].finish();
  await flush();
  assert.equal(pool.requests.length, 4);
  pool.requests[2].finish(); pool.requests[3].finish();
  await batch;
});

test('consumer callback failure rejects and terminates all workers without hanging', async () => {
  const pool = controlledPool();
  const batch = compressBatch([smallEntry('first'), smallEntry('second'), smallEntry('queued')], 50, {
    ...pool, concurrency: 2, onResult() { throw new Error('render failed'); },
  });
  const rejected = assert.rejects(batch, /render failed/);
  await flush();
  pool.requests[0].finish();
  await rejected;
  assert.equal(pool.requests.length, 2);
  assert.ok(pool.workers.every(w => w.stopped));
});

test('document session retains idle workers across submissions until explicitly closed', async () => {
  const session = createCompressionSession(), pool = controlledPool(), results = [];
  const options = { ...pool, session, concurrency: 1, onResult: e => results.push(e.id) };
  const first = compressBatch([smallEntry('first')], 50, options);
  await flush(); pool.requests[0].finish(); await first;
  assert.equal(pool.workers.length, 1); assert.equal(pool.workers[0].stopped, false);
  const second = compressBatch([smallEntry('second')], 50, options);
  await flush(); assert.equal(pool.workers.length, 1); pool.requests[1].finish(); await second;
  assert.deepEqual(results, ['first', 'second']);
  await session.close(); assert.equal(pool.workers[0].stopped, true);
  await assert.rejects(compressBatch([smallEntry('late')], 50, options), /closed/);
});

test('session shares slots and preserves callbacks and policies of concurrent submissions', async () => {
  const session = createCompressionSession(), pool = controlledPool(), results = [];
  const first = compressBatch([smallEntry('a')], 50, { ...pool, session, concurrency: 1, onResult: e => results.push('first:' + e.id) });
  const second = compressBatch([smallEntry('b')], 50, { ...pool, session, outputPolicy: 'allow-jpeg', onError: e => results.push('second-error:' + e.id) });
  await flush(); assert.equal(pool.requests.length, 1);
  pool.requests[0].finish(); await first; await flush();
  assert.equal(pool.requests[1].data.outputPolicy, 'allow-jpeg');
  // A malformed result must use the SECOND submission's error callback.
  pool.requests[1].finish(); await second;
  assert.deepEqual(results, ['first:a', 'second-error:b']);
  await session.close(); assert.ok(pool.workers.every(w => w.stopped));
});

test('producer failure aborts active work, releases queued submissions, and closes idle heaps', async () => {
  const session = createCompressionSession(), pool = controlledPool();
  const first = compressBatch([smallEntry('a')], 50, { ...pool, session, concurrency: 1 });
  const second = compressBatch([smallEntry('b')], 50, { ...pool, session });
  const rejected = Promise.all([assert.rejects(first, /archive CRC/), assert.rejects(second, /archive CRC/)]);
  await flush(); session.abort(new Error('archive CRC'));
  await rejected; await assert.rejects(session.close(), /archive CRC/);
  assert.equal(pool.requests.length, 1); assert.ok(pool.workers.every(w => w.stopped));
});

test('aborting an idle document session releases retained workers immediately', async () => {
  const session = createCompressionSession(), pool = controlledPool();
  const first = compressBatch([smallEntry('a')], 50, { ...pool, session });
  await flush(); pool.requests[0].finish(); await first;
  pool.signal.throwIfAborted();
  for (const controller of testControllers) controller.abort();
  await flush(); assert.ok(pool.workers.every(w => w.stopped)); await session.close();
});

test('many synchronous worker-construction errors do not recurse or leave a pending batch', async () => {
  let errors = 0;
  await compressBatch(Array.from({ length: 2000 }, (_, i) => smallEntry(String(i))), 50, {
    workerFactory() { throw new Error('unavailable'); },
    onError() { errors += 1; },
  });
  assert.equal(errors, 2000);
});
