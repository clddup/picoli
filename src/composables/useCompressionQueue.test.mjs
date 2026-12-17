import test, { after, afterEach, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { createRenderer, nextTick } from 'vue';

// Exercise the real composable and Vue lifecycle, replacing only browser/engine I/O.
const queueUrl = new URL('./useCompressionQueue.ts', import.meta.url).href;
const key = '__picoliQueueTest';
const hooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (context.parentURL === queueUrl) {
      if (specifier.startsWith('@engine/'))
        return { url: `picoli-queue-test:${specifier.slice(8)}`, shortCircuit: true };
      if (specifier === '../product-types')
        return nextResolve(new URL('../product-types.ts', queueUrl).href, context);
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (!url.startsWith('picoli-queue-test:')) return nextLoad(url, context);
    const exports = {
      'engine-client.js': ['compressBatch'],
      'files.js': ['inspectFile', 'formatBytes', 'outputName'],
      'download.js': ['createZip', 'downloadBlob'],
      'docx.js': ['inspectDocx', 'compressDocx'],
    }[url.split(':')[1]];
    return {
      format: 'module',
      shortCircuit: true,
      source: exports
        .map((name) => `export const ${name} = (...args) => globalThis.${key}.${name}(...args);`)
        .join('\n'),
    };
  },
});
const { useCompressionQueue } = await import(queueUrl);
const { outputName } = await import('../../lib/files.js');
const renderer = createRenderer({
  createComment: () => ({}),
  createElement: () => ({}),
  createText: () => ({}),
  insert() {},
  remove() {},
  setText() {},
  setElementText() {},
  parentNode: () => null,
  nextSibling: () => null,
  patchProp() {},
});
const apps = [];
const originals = new Map();
let io;
function replace(name, value) {
  originals.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
  Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
}
function mount(kind) {
  let queue;
  const app = renderer.createApp({
    setup() {
      queue = useCompressionQueue(kind);
      return () => null;
    },
  });
  app.mount({});
  apps.push(app);
  return queue;
}
const image = (name = 'picture.png', type = 'image/png') =>
  new File([new Uint8Array(100)], name, { type });
const word = (name) => new File([new Uint8Array(100)], name);
const imageResult = (extra = {}) => ({ buffer: new ArrayBuffer(25), milliseconds: 7, ...extra });
const documentResult = (converted = 0) => ({
  blob: new Blob([new Uint8Array(70)]),
  milliseconds: 8,
  stats: { total: 1, processed: 1, compressed: 1, unchanged: 0, skipped: 0, converted },
});
function deferred() {
  let resolve;
  const promise = new Promise((done) => (resolve = done));
  return { promise, resolve };
}
beforeEach(() => {
  io = {
    batches: [],
    documents: [],
    downloads: [],
    zipEntries: [],
    async inspectFile(file) {
      const jpeg = file.type === 'image/jpeg';
      return { format: jpeg ? 'JPG' : 'PNG', mime: file.type, extension: jpeg ? 'jpg' : 'png' };
    },
    async compressBatch(items, strength, options) {
      io.batches.push({ items: [...items], strength, options });
      for (const item of items) {
        options.onStart(item);
        options.onResult(item, imageResult());
      }
    },
    async inspectDocx() {
      return { archive: {}, imageCount: 1, otherMediaCount: 0 };
    },
    async compressDocx(file, strength, options) {
      io.documents.push({ file, strength, options });
      return documentResult();
    },
    formatBytes: String,
    outputName,
    downloadBlob: (blob, name) => io.downloads.push({ blob, name }),
    async createZip(entries) {
      io.zipEntries = entries;
      return new Blob();
    },
  };
  replace(key, io);
  replace('document', { body: { dataset: {} } });
  replace('window', { addEventListener() {}, removeEventListener() {} });
  replace('requestAnimationFrame', (callback) => setTimeout(callback, 0));
  replace('cancelAnimationFrame', clearTimeout);
});
afterEach(async () => {
  for (const app of apps.splice(0)) app.unmount();
  await nextTick();
  for (const [name, descriptor] of originals) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else delete globalThis[name];
  }
  originals.clear();
});
after(() => hooks.deregister());

test('defaults preserve format and support older results without output metadata', async () => {
  const queue = mount('image');
  assert.equal(queue.outputPolicy.value, 'preserve');
  assert.equal(queue.enhanced.value, false);
  await queue.addFiles([image('misleading.jpeg'), image('photo.png', 'image/jpeg')]);
  await queue.start();
  assert.equal(io.batches[0].options.outputPolicy, 'preserve');
  for (const item of queue.items.value) {
    assert.equal(item.blob.type, item.mime);
    assert.equal(item.resultFormat, item.format);
    assert.equal(item.converted, false);
    assert.equal(item.usedOutputPolicy, 'preserve');
    queue.download(item);
  }
  assert.deepEqual(
    io.downloads.map((entry) => entry.name),
    ['misleading-picoli.png', 'photo-picoli.jpg'],
  );
});

test('selected conversion changes result MIME, preview and download names, never source metadata', async () => {
  const queue = mount('image');
  queue.outputPolicy.value = 'allow-jpeg';
  io.compressBatch = async (items, strength, options) => {
    for (const item of items)
      options.onResult(
        item,
        imageResult({ format: 'JPG', mime: 'image/jpeg', extension: 'jpg', converted: true }),
      );
  };
  await queue.addFiles([image('photo.png')]);
  const item = queue.items.value[0];
  const sourceUrl = item.sourceUrl;
  await queue.start();
  assert.equal(item.format, 'PNG');
  assert.equal(item.mime, 'image/png');
  assert.equal(item.extension, 'png');
  assert.equal(item.sourceUrl, sourceUrl);
  assert.equal(item.resultFormat, 'JPG');
  assert.equal(item.resultMime, 'image/jpeg');
  assert.equal(item.resultExtension, 'jpg');
  assert.equal(item.blob.type, 'image/jpeg');
  assert.equal((await (await fetch(item.resultUrl)).blob()).type, 'image/jpeg');
  assert.equal(item.converted, true);
  queue.download(item);
  await queue.downloadAll();
  assert.equal(io.downloads[0].name, 'photo-picoli.jpg');
  assert.equal(io.zipEntries[0].name, 'photo-picoli.jpg');
  assert.equal(io.zipEntries[0].blob, item.blob);
});

test('policy changes reprocess completed items alongside new files and clear stale output metadata', async () => {
  const queue = mount('image');
  await queue.addFiles([image()]);
  await queue.start();
  const item = queue.items.value[0];
  const oldUrl = item.resultUrl;
  queue.outputPolicy.value = 'allow-jpeg';
  await queue.addFiles([image('new.png')]);
  io.compressBatch = async (items, strength, options) => {
    assert.equal(items.length, 2);
    assert.equal(item.blob, undefined);
    assert.equal(item.resultFormat, undefined);
    assert.equal(item.converted, undefined);
    await assert.rejects(fetch(oldUrl));
    for (const value of items)
      options.onResult(value, imageResult({ format: 'PNG', converted: false }));
  };
  await queue.start();
  assert.equal(item.usedOutputPolicy, 'allow-jpeg');
  assert.equal(item.converted, false);
  assert.equal(item.resultExtension, 'png');
  assert.equal(item.blob.type, 'image/png');
});

test('a running image batch snapshots strength and policy; next run includes changed completed items', async () => {
  const queue = mount('image');
  await queue.addFiles([image()]);
  const started = deferred();
  const finish = deferred();
  io.compressBatch = async (items, strength, options) => {
    started.resolve();
    await finish.promise;
    assert.equal(strength, 50);
    assert.equal(options.outputPolicy, 'preserve');
    for (const item of items) options.onResult(item, imageResult());
  };
  const running = queue.start();
  await started.promise;
  assert.equal(queue.running.value, true);
  queue.strength.value = 75;
  queue.outputPolicy.value = 'allow-jpeg';
  finish.resolve();
  await running;
  assert.equal(queue.items.value[0].usedStrength, 50);
  assert.equal(queue.items.value[0].usedOutputPolicy, 'preserve');
  await queue.addFiles([image('later.png')]);
  io.compressBatch = async (items, strength, options) => {
    assert.equal(items.length, 2);
    assert.equal(strength, 75);
    assert.equal(options.outputPolicy, 'allow-jpeg');
    for (const item of items) options.onResult(item, imageResult());
  };
  await queue.start();
  assert.equal(queue.running.value, false);
});

test('Word enhanced defaults off, tracks actual conversions and reprocesses on opt-in', async () => {
  const queue = mount('word');
  await queue.addFiles([word('document.docx')]);
  await queue.start();
  assert.equal(io.documents[0].options.enhanced, false);
  assert.equal(queue.items.value[0].usedEnhanced, false);
  assert.equal(queue.items.value[0].stats.converted, 0);
  queue.enhanced.value = true;
  await queue.addFiles([word('new.docx')]);
  io.compressDocx = async (file, strength, options) => {
    io.documents.push({ file, strength, options });
    return documentResult(file.name === 'document.docx' ? 1 : 0);
  };
  await queue.start();
  assert.equal(io.documents.length, 3);
  assert.ok(io.documents.slice(1).every((call) => call.options.enhanced));
  assert.deepEqual(
    queue.items.value.map((item) => item.stats.converted),
    [1, 0],
  );
  assert.ok(queue.items.value.every((item) => item.usedEnhanced));
  queue.download(queue.items.value[0]);
  await queue.downloadAll();
  assert.equal(io.downloads[0].name, 'document-picoli.docx');
  assert.ok(io.zipEntries.every((entry) => entry.name.endsWith('.docx')));
});

test('all Word documents use the initial enhanced setting even when state changes mid-run', async () => {
  const queue = mount('word');
  queue.enhanced.value = true;
  await queue.addFiles([word('one.docx'), word('two.docx')]);
  let calls = 0;
  io.compressDocx = async (file, strength, options) => {
    calls++;
    assert.equal(options.enhanced, true);
    queue.enhanced.value = false;
    return documentResult();
  };
  await queue.start();
  assert.equal(calls, 2);
  assert.ok(queue.items.value.every((item) => item.usedEnhanced));
});

test('repeated ZIP failures issue distinct toasts even when the text is unchanged', async () => {
  const queue = mount('image');
  await queue.addFiles([image()]);
  await queue.start();
  io.createZip = async () => {
    throw new Error('ZIP 处理失败');
  };
  await queue.downloadAll();
  const first = queue.message.value;
  await queue.downloadAll();
  const second = queue.message.value;
  assert.equal(first.text, 'ZIP 处理失败');
  assert.equal(second.text, first.text);
  assert.notEqual(second.id, first.id);
  assert.equal(queue.packaging.value, false);
});

test('clear aborts a run and late converted results cannot repopulate the queue', async () => {
  const queue = mount('image');
  await queue.addFiles([image()]);
  let options;
  const finish = deferred();
  io.compressBatch = async (items, strength, value) => {
    options = value;
    await finish.promise;
    value.onResult(items[0], imageResult({ format: 'JPG', converted: true }));
  };
  const running = queue.start();
  queue.clear();
  assert.equal(options.signal.aborted, true);
  finish.resolve();
  await running;
  assert.deepEqual(queue.items.value, []);
  assert.equal(queue.running.value, false);
});
