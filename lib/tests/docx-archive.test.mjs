import test from 'node:test';
import assert from 'node:assert/strict';
import { Duplex } from 'node:stream';
import { createDeflateRaw, createInflateRaw, deflateRawSync } from 'node:zlib';
import { createZip, crc32 } from '../download.js';
import { MAX_INPUT_BYTES } from '../files.js';
import {
  openDocx, MAX_DOCX_ENTRIES, MAX_DOCX_DIRECTORY_BYTES,
  MAX_DOCX_IMAGE_BYTES,
} from '../docx-archive.js';

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const bytesOf = value => typeof value === 'string' ? encoder.encode(value) : value;
const dataView = bytes => new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
const required = ['[Content_Types].xml', '_rels/.rels', 'word/document.xml'].map(name => ({ name, data: '<unchanged />' }));
const imageName = 'word/media/照片.PNG';
const image = (data = 'original image bytes', extra = {}) => ({ name: imageName, data, ...extra });

function field(tag, contents) {
  const bytes = new Uint8Array(4 + contents.length);
  dataView(bytes).setUint16(0, tag, true);
  dataView(bytes).setUint16(2, contents.length, true);
  bytes.set(contents, 4);
  return bytes;
}

/** Independent classic ZIP fixture writer, including real raw deflate/descriptors. */
function zip(specs = [], { minimal = true, reverse = false, comment = '', name = 'sample.docx' } = {}) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const spec of [...(minimal ? required : []), ...specs]) {
    const data = bytesOf(spec.data ?? '');
    const nameBytes = encoder.encode(spec.name);
    const method = spec.method ?? 0;
    const payload = spec.compressed ?? (method === 8 ? deflateRawSync(data) : data);
    const flags = spec.flags ?? (0x800 | (spec.descriptor ? 8 : 0));
    const crc = spec.crc ?? crc32(data);
    const size = spec.size ?? data.length;
    const extra = spec.extra ?? new Uint8Array();
    const localExtra = spec.localExtra ?? extra;
    const entryComment = bytesOf(spec.comment ?? '');
    const local = new Uint8Array(30 + nameBytes.length + localExtra.length);
    const lv = dataView(local);
    lv.setUint32(0, 0x04034b50, true);
    lv.setUint16(4, 20, true);
    lv.setUint16(6, flags, true);
    lv.setUint16(8, method, true);
    lv.setUint16(10, 0x3456, true);
    lv.setUint16(12, 0x5678, true);
    if (!(flags & 8)) {
      lv.setUint32(14, crc, true);
      lv.setUint32(18, payload.length, true);
      lv.setUint32(22, size, true);
    }
    lv.setUint16(26, nameBytes.length, true);
    lv.setUint16(28, localExtra.length, true);
    local.set(nameBytes, 30);
    local.set(localExtra, 30 + nameBytes.length);
    const descriptor = new Uint8Array(spec.descriptor ? (spec.descriptor === 'unsigned' ? 12 : 16) : 0);
    if (descriptor.length) {
      const dv = dataView(descriptor);
      const start = descriptor.length === 16 ? 4 : 0;
      if (start) dv.setUint32(0, 0x08074b50, true);
      dv.setUint32(start, crc, true);
      dv.setUint32(start + 4, payload.length, true);
      dv.setUint32(start + 8, size, true);
    }
    const central = new Uint8Array(46 + nameBytes.length + extra.length + entryComment.length);
    const cv = dataView(central);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(4, 0x0314, true);
    cv.setUint16(6, 20, true);
    cv.setUint16(8, flags, true);
    cv.setUint16(10, method, true);
    cv.setUint16(12, 0x3456, true);
    cv.setUint16(14, 0x5678, true);
    cv.setUint32(16, crc, true);
    cv.setUint32(20, payload.length, true);
    cv.setUint32(24, size, true);
    cv.setUint16(28, nameBytes.length, true);
    cv.setUint16(30, extra.length, true);
    cv.setUint16(32, entryComment.length, true);
    cv.setUint16(36, 1, true);
    cv.setUint32(38, 0x81a40000, true);
    cv.setUint32(42, offset, true);
    central.set(nameBytes, 46);
    central.set(extra, 46 + nameBytes.length);
    central.set(entryComment, 46 + nameBytes.length + extra.length);
    locals.push(local, payload, descriptor);
    centrals.push(central);
    offset += local.length + payload.length + descriptor.length;
  }
  const archiveComment = bytesOf(comment);
  const end = new Uint8Array(22 + archiveComment.length);
  const ev = dataView(end);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(8, centrals.length, true);
  ev.setUint16(10, centrals.length, true);
  ev.setUint32(12, centrals.reduce((sum, central) => sum + central.length, 0), true);
  ev.setUint32(16, offset, true);
  ev.setUint16(20, archiveComment.length, true);
  end.set(archiveComment, 22);
  return new File([...locals, ...(reverse ? centrals.reverse() : centrals), end], name);
}

async function layout(file) {
  const bytes = new Uint8Array(await file.arrayBuffer());
  const v = dataView(bytes);
  let end = bytes.length - 22;
  while (end >= 0 && (v.getUint32(end, true) !== 0x06054b50 || end + 22 + v.getUint16(end + 20, true) !== bytes.length)) end--;
  assert.ok(end >= 0);
  const directoryOffset = v.getUint32(end + 16, true);
  let position = directoryOffset;
  const records = [];
  while (position < end) {
    assert.equal(v.getUint32(position, true), 0x02014b50);
    const nameLength = v.getUint16(position + 28, true);
    const centralLength = 46 + nameLength + v.getUint16(position + 30, true) + v.getUint16(position + 32, true);
    const offset = v.getUint32(position + 42, true);
    const headerLength = 30 + v.getUint16(offset + 26, true) + v.getUint16(offset + 28, true);
    records.push({
      name: decoder.decode(bytes.subarray(position + 46, position + 46 + nameLength)),
      position, offset, headerLength, payloadOffset: offset + headerLength,
      compressedSize: v.getUint32(position + 20, true), size: v.getUint32(position + 24, true),
      method: v.getUint16(position + 10, true), flags: v.getUint16(position + 8, true),
      central: bytes.slice(position, position + centralLength),
    });
    position += centralLength;
  }
  const sorted = [...records].sort((a, b) => a.offset - b.offset);
  for (const [index, record] of sorted.entries()) {
    record.end = sorted[index + 1]?.offset ?? directoryOffset;
    record.local = bytes.slice(record.offset, record.end);
  }
  return { bytes, v, end, directoryOffset, records, comment: bytes.slice(end + 22) };
}

async function mutate(file, change) {
  const parsed = await layout(file);
  change(parsed);
  return new File([parsed.bytes], file.name);
}

const entryNamed = (doc, name = imageName) => doc.entries.find(entry => entry.name === name);
const recordNamed = (parsed, name = imageName) => parsed.records.find(record => record.name === name);
const asFile = blob => new File([blob], 'output.docx');

// Exercise actual zlib streams through the browser pipeThrough interface even on
// Node releases whose native CompressionStream does not yet support deflate-raw.
function rawStreams(t) {
  t.mock.method(globalThis, 'DecompressionStream', function (format) {
    assert.equal(format, 'deflate-raw');
    return Duplex.toWeb(createInflateRaw());
  });
  t.mock.method(globalThis, 'CompressionStream', function (format) {
    assert.equal(format, 'deflate-raw');
    return Duplex.toWeb(createDeflateRaw());
  });
}

function storeOnly(t) {
  t.mock.method(globalThis, 'CompressionStream', function () { throw new TypeError('unsupported'); });
}

function withoutOffsets(central) {
  const copy = central.slice();
  copy.fill(0, 42, 46);
  return copy;
}

test('rename API rejects implicit-directory aliases and preserves legacy ZIP comment encoding', async t => {
  storeOnly(t);
  const name = 'word/media/photo.png';
  const file = zip([
    { name, data: 'original '.repeat(512), flags: 0, comment: new Uint8Array([0x82]) },
    { name: 'word/media/%70hoto.JPG/metadata.bin', data: 'keep' },
  ]);
  const archive = await openDocx(file); const entry = entryNamed(archive, name);
  const replacements = new Map([[entry, encoder.encode('jpeg')]]);
  await assert.rejects(archive.replace(replacements, { renames: new Map([[entry, 'word/media/photo.jpg']]) }), /冲突/);
  await assert.rejects(archive.replace(replacements, { renames: new Map([[entry, 'word/media/图片.jpg']]) }), /编码/);
  const result = await archive.replace(replacements, { renames: new Map([[entry, 'word/media/photo-picoli-1.jpg']]) });
  assert.ok(result.blob.size < file.size);
  const parsed = await layout(result.blob); const record = recordNamed(parsed, 'word/media/photo-picoli-1.jpg');
  assert.equal(record.flags & 0x800, 0);
  assert.equal(dataView(record.local).getUint16(6, true) & 0x800, 0);
  assert.equal(dataView(record.central).getUint16(32, true), 1);
  assert.equal(record.central.at(-1), 0x82);
  await openDocx(asFile(result.blob));
});

test('requires explicit DOCX extension and rejects invalid sizes before any read', async () => {
  for (const name of ['a.doc', 'a.docm', 'a.zip', 'docx', '']) {
    await assert.rejects(openDocx(zip([], { name })), /只支持.*docx/);
  }
  await assert.rejects(openDocx({ name: 'bad.docx', size: Number.MAX_SAFE_INTEGER + 1, slice() { assert.fail('must not read'); } }), /损坏/);
  await assert.rejects(openDocx(new File([], 'empty.docx')), /损坏|不完整/);
  const ole = new Uint8Array(512);
  ole.set([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
  await assert.rejects(openDocx(new File([ole], 'encrypted.docx')), /已加密|OLE/);
  assert.ok((await openDocx(zip([], { name: 'UPPER.DOCX' }))).entries.length);
});

test('opens createZip STORE packages, selects only direct media, and keeps opaque identities', async () => {
  const names = [imageName, 'word/media/photo.JpEg', 'word/media/a.jpg', 'word/media/sub/a.png', 'word/embeddings/a.png', 'a.png', 'word/media/a.gif', 'word/media/a.svg'];
  const file = new File([await createZip([...required, ...names.map(name => ({ name, data: 'encoded bytes' }))].map(({ name, data }) => ({ name, blob: new Blob([data]) })))], 'created.docx');
  const doc = await openDocx(file);
  assert.deepEqual(doc.media.map(entry => entry.name), names.slice(0, 3));
  assert.deepEqual(Object.keys(doc.media[0]).sort(), ['compressedSize', 'method', 'name', 'size']);
  assert.deepEqual(await doc.read(doc.media[0]), encoder.encode('encoded bytes'));
  assert.ok(Object.isFrozen(doc.entries) && Object.isFrozen(doc.media[0]));
  await assert.rejects(doc.read({ ...doc.media[0] }), /只能读取或替换/);
  await assert.rejects(doc.read(entryNamed(doc, 'word/document.xml')), /只能读取或替换/);
  await assert.rejects(doc.replace(new Map([[entryNamed(doc, 'word/media/a.gif'), encoder.encode('new')]])), /只能读取或替换/);
});

test('reads real raw deflate, UTF-8 names, signed and unsigned data descriptors', async t => {
  rawStreams(t);
  for (const descriptor of [false, true, 'unsigned']) {
    const data = encoder.encode('图像数据'.repeat(500));
    const doc = await openDocx(zip([image(data, { method: 8, descriptor })], { reverse: true }));
    assert.equal(doc.media[0].method, 8);
    assert.equal(doc.media[0].size, data.length);
    assert.ok(doc.media[0].compressedSize < data.length);
    assert.deepEqual(await doc.read(doc.media[0]), data);
  }
});

test('identical deflated bytes are a no-op even with descriptors and maximum archive comments', async t => {
  rawStreams(t);
  const data = encoder.encode('unchanged encoded bytes'.repeat(100));
  const file = zip([
    { name: 'word/media/', data: '', method: 8 },
    image(data, { method: 8, descriptor: 'unsigned' }),
  ], { comment: new Uint8Array(65535).fill(120), reverse: true });
  const doc = await openDocx(file);
  assert.equal(doc.media.length, 1);
  const result = await doc.replace(new Map([[doc.media[0], data]]));
  assert.equal(result.blob, file);
  assert.deepEqual(result.replacedNames, []);
});

test('minimal recognition is structural only, and never inflates or rewrites XML', async t => {
  storeOnly(t);
  t.mock.method(globalThis, 'DecompressionStream', function () { assert.fail('XML must not be inflated'); });
  const invalidXml = required.map(part => ({ ...part, method: 8, compressed: new Uint8Array([1, 2, 3]), size: 100 }));
  const file = zip([...invalidXml, image('x'.repeat(1000))], { minimal: false });
  const doc = await openDocx(file);
  const result = await doc.replace(new Map([[doc.media[0], encoder.encode('smaller')]]));
  assert.deepEqual(result.replacedNames, [imageName]);
  const before = await layout(file);
  const after = await layout(result.blob);
  for (const { name } of required) assert.deepEqual(recordNamed(after, name).local, recordNamed(before, name).local);
  for (const missing of required) {
    await assert.rejects(openDocx(zip(required.filter(part => part !== missing), { minimal: false })), /缺少必要/);
  }
});

test('rejects signature origins, signature directories, and macro parts without XML sniffing', async () => {
  for (const name of ['_xmlsignatures/origin.sigs', '_XMLSIGNATURES/', 'custom/origin.sigs', '%5Fxmlsignatures/origin.xml', 'word/vbaProject.bin', 'word/vbaData.xml']) {
    await assert.rejects(openDocx(zip([{ name, data: name.endsWith('/') ? '' : 'x' }])), /签名|包含宏/);
  }
});

test('rejects duplicate, ambiguous, traversal, absolute and backslash paths', async () => {
  for (const names of [
    ['word/media/a.png', 'word/media/a.png'],
    ['word/media/a.png', 'WORD/media/A.PNG'],
    ['word/media/a.png', 'word/media/a%2epng'],
    ['word', 'word/media/a.png'],
    ['word/media/a.png', 'word/media/a.png/'],
  ]) {
    await assert.rejects(openDocx(zip(names.map(name => ({ name, data: name.endsWith('/') ? '' : 'x' })))), /路径|损坏/);
  }
  for (const name of ['../a.png', 'word/../a.png', './word/a.png', '/word/a.png', 'word//a.png', 'word\\media\\a.png', 'C:/a.png', 'word/a\0.png', 'word/%2e%2e/a.png', 'word%5cmedia/a.png', '%2fword/a.png', 'word/a%00.png', 'word/bad%xy.png']) {
    await assert.rejects(openDocx(zip([{ name, data: 'x' }])), /损坏|不完整/);
  }
});

test('rejects malformed EOCD, multidisk, ZIP64 and directory bounds/count attacks', async () => {
  const base = zip([image()]);
  await assert.rejects(openDocx(new File([(await base.arrayBuffer()).slice(0, -1)], 'cut.docx')), /损坏|不完整/);
  await assert.rejects(openDocx(new File([base, 'trailing'], 'trailing.docx')), /损坏|不完整/);
  const cases = [
    [p => p.v.setUint16(p.end + 4, 1, true), /分卷/],
    [p => p.v.setUint16(p.end + 6, 1, true), /分卷/],
    [p => p.v.setUint16(p.end + 8, 1, true), /分卷/],
    [p => { p.v.setUint16(p.end + 8, 65535, true); p.v.setUint16(p.end + 10, 65535, true); }, /不支持/],
    [p => p.v.setUint32(p.end + 16, 0xffffffff, true), /不支持/],
    [p => p.v.setUint32(p.end + 12, 0xffffffff, true), /不支持/],
    [p => p.v.setUint32(p.end + 16, p.directoryOffset + 1, true), /损坏/],
    [p => p.v.setUint32(p.end + 12, 1, true), /损坏/],
    [p => p.v.setUint32(p.directoryOffset, 0, true), /损坏/],
    [p => p.v.setUint16(p.directoryOffset + 32, 65535, true), /损坏/],
  ];
  for (const [change, expected] of cases) await assert.rejects(openDocx(await mutate(base, change)), expected);
});

test('rejects encryption, unsupported flags/methods, legacy names and dangerous extras', async () => {
  const base = zip([image()]);
  for (const [delta, value, expected] of [[8, 0x801, /加密/], [8, 0x840, /加密/], [8, 0x2800, /加密/], [8, 0x810, /不支持/], [10, 99, /不支持/], [6, 45, /不支持/], [34, 1, /不支持/]]) {
    await assert.rejects(openDocx(await mutate(base, p => p.v.setUint16(recordNamed(p).position + delta, value, true))), expected);
  }
  await assert.rejects(openDocx(zip([image('x', { flags: 0 })])), /不支持/);
  for (const extra of [field(1, new Uint8Array()), field(0x17, new Uint8Array()), field(0x9901, new Uint8Array())]) {
    await assert.rejects(openDocx(zip([image('x', { extra })])), /不支持/);
    await assert.rejects(openDocx(zip([image('x', { localExtra: extra })])), /不支持/);
  }
  await assert.rejects(openDocx(zip([image('x', { extra: new Uint8Array([1, 2, 3]) })])), /损坏/);
  const alias = new Uint8Array(5 + encoder.encode('../evil.png').length);
  alias[0] = 1;
  dataView(alias).setUint32(1, crc32(encoder.encode(imageName)), true);
  alias.set(encoder.encode('../evil.png'), 5);
  await assert.rejects(openDocx(zip([image('x', { extra: field(0x7075, alias) })])), /损坏/);
});

test('validates matching local headers, nonoverlapping ranges, and exact descriptors', async () => {
  const base = zip([image('bytes', { descriptor: true })], { reverse: true });
  const cases = [
    p => p.v.setUint32(recordNamed(p).offset, 0, true),
    p => p.v.setUint16(recordNamed(p).offset + 6, 0x800, true),
    p => p.v.setUint16(recordNamed(p).offset + 8, 8, true),
    p => p.v.setUint16(recordNamed(p).offset + 26, 65535, true),
    p => { p.bytes[recordNamed(p).offset + 30] ^= 1; },
    p => p.v.setUint32(recordNamed(p).position + 20, 100000, true),
    p => p.v.setUint32(recordNamed(p).offset + 14, 123, true),
    p => p.v.setUint32(recordNamed(p).end - 4, 123, true),
    p => p.v.setUint32(recordNamed(p).end - 16, 0, true),
    p => p.v.setUint32(p.records[1].position + 42, p.records[0].offset, true),
    p => p.v.setUint32(recordNamed(p).position + 42, 1, true),
  ];
  for (const change of cases) await assert.rejects(openDocx(await mutate(base, change)), /损坏|不支持/);
  const stored = zip([image()]);
  await assert.rejects(openDocx(await mutate(stored, p => p.v.setUint32(recordNamed(p).offset + 14, 0, true))), /损坏/);
  await assert.rejects(openDocx(await mutate(stored, p => p.v.setUint32(recordNamed(p).position + 24, 1, true))), /损坏/);
});

test('bounds allocated directories and individual inflation without limiting the whole package', async t => {
  t.mock.method(globalThis, 'DecompressionStream', function () { assert.fail('limits must precede inflation'); });
  const base = zip([image()]);
  await assert.rejects(openDocx(await mutate(base, p => {
    p.v.setUint16(p.end + 8, MAX_DOCX_ENTRIES + 1, true);
    p.v.setUint16(p.end + 10, MAX_DOCX_ENTRIES + 1, true);
  })), /安全限制|不支持/);
  await assert.rejects(openDocx(await mutate(base, p => p.v.setUint32(p.end + 12, MAX_DOCX_DIRECTORY_BYTES + 1, true))), /安全限制/);
  const largeImage = await openDocx(zip([image('x', { method: 8, size: MAX_DOCX_IMAGE_BYTES + 1 })]));
  await assert.rejects(largeImage.read(largeImage.media[0]), /安全限制/);
  const largeParts = await openDocx(zip(Array.from({ length: 8 }, (_, index) => ({ name: `custom/${index}.bin`, data: 'x', method: 8, size: MAX_INPUT_BYTES }))));
  assert.equal(largeParts.entries.length, 11);
});

test('checks CRC on both stored and inflated reads, and detects truncated/short/overlong inflation', async t => {
  rawStreams(t);
  for (const method of [0, 8]) {
    const doc = await openDocx(zip([image('actual image bytes', { method, crc: 0 })]));
    await assert.rejects(doc.read(doc.media[0]), /CRC.*校验失败/);
  }
  const payload = encoder.encode('not a real image but real deflate'.repeat(400));
  for (const spec of [
    image(payload, { method: 8, size: payload.length + 1 }),
    image(payload, { method: 8, size: 4 }),
    image(payload, { method: 8, compressed: deflateRawSync(payload).subarray(0, -2) }),
  ]) {
    const doc = await openDocx(zip([spec]));
    await assert.rejects(doc.read(doc.media[0]), /解压|损坏|不完整/);
  }
});

test('empty, identical, and rejected replacements return original identity and no claimed changes', async t => {
  storeOnly(t);
  for (const descriptor of [false, true, 'unsigned']) {
    const file = zip([image('same image bytes', { descriptor })]);
    const doc = await openDocx(file);
    for (const requests of [new Map(), new Map([[doc.media[0], encoder.encode('same image bytes')]]), new Map([[doc.media[0], encoder.encode('much larger image bytes'.repeat(100))]])]) {
      const result = await doc.replace(requests);
      assert.equal(result.blob, file);
      assert.deepEqual(result.replacedNames, []);
      assert.deepEqual(new Uint8Array(await result.blob.arrayBuffer()), new Uint8Array(await file.arrayBuffer()));
    }
  }
});

test('raw-copy writer preserves untouched local records, central metadata, order and archive comments', async t => {
  storeOnly(t);
  const extra = field(0xcafe, new Uint8Array([8, 7, 6, 5]));
  const localExtra = field(0xbeef, new Uint8Array([4, 3, 2, 1]));
  const file = zip([
    { name: 'custom/data.bin', data: 'untouched binary'.repeat(30), method: 8, descriptor: 'unsigned', extra, comment: 'binary metadata' },
    { name: 'word/media/unsupported.gif', data: 'GIF payload'.repeat(30), method: 8, descriptor: true, localExtra },
    { name: 'word/embeddings/object.bin', data: new Uint8Array([0, 255, 9, 0]), extra },
    image('old pixels'.repeat(100), { method: 8, flags: 0x80e, descriptor: true, extra, localExtra, comment: '图片注释' }),
  ], { reverse: true, comment: new Uint8Array([0, 255, 80, 75, 3, 4, 10]) });
  const doc = await openDocx(file);
  const replacement = encoder.encode('new');
  const result = await doc.replace(new Map([[doc.media[0], replacement]]));
  assert.deepEqual(result.replacedNames, [imageName]);
  assert.ok(result.blob.size < file.size);
  assert.equal(result.blob.type, 'application/vnd.openxmlformats-officedocument.wordprocessingml.document');
  const before = await layout(file);
  const after = await layout(result.blob);
  assert.deepEqual(after.comment, before.comment);
  assert.deepEqual(after.records.map(record => record.name), before.records.map(record => record.name));
  for (const old of before.records.filter(record => record.name !== imageName)) {
    const current = recordNamed(after, old.name);
    assert.deepEqual(current.local, old.local, old.name);
    assert.deepEqual(withoutOffsets(current.central), withoutOffsets(old.central), old.name);
  }
  const old = recordNamed(before);
  const current = recordNamed(after);
  const expectedCentral = old.central.slice();
  const cv = dataView(expectedCentral);
  cv.setUint16(8, 0x800, true);
  cv.setUint16(10, 0, true);
  cv.setUint32(16, crc32(replacement), true);
  cv.setUint32(20, replacement.length, true);
  cv.setUint32(24, replacement.length, true);
  cv.setUint32(42, current.offset, true);
  assert.deepEqual(current.central, expectedCentral);
  const expectedHeader = old.local.slice(0, old.headerLength);
  const lv = dataView(expectedHeader);
  lv.setUint16(6, 0x800, true);
  lv.setUint16(8, 0, true);
  lv.setUint32(14, crc32(replacement), true);
  lv.setUint32(18, replacement.length, true);
  lv.setUint32(22, replacement.length, true);
  assert.deepEqual(current.local.slice(0, current.headerLength), expectedHeader);
  assert.deepEqual(current.local.slice(current.headerLength), replacement);
  const reopened = await openDocx(asFile(result.blob));
  assert.deepEqual(await reopened.read(reopened.media[0]), replacement);
});

test('reports only replacements that actually beat their compressed local-record sizes', async t => {
  storeOnly(t);
  const file = zip([
    image('large store image'.repeat(100)),
    { name: 'word/media/tiny.png', data: new Uint8Array(10000), method: 8 },
  ]);
  const doc = await openDocx(file);
  const result = await doc.replace(new Map([
    [entryNamed(doc), encoder.encode('small')],
    [entryNamed(doc, 'word/media/tiny.png'), new Uint8Array(500).fill(7)],
  ]));
  assert.deepEqual(result.replacedNames, [imageName]);
  assert.ok(result.blob.size < file.size);
  assert.deepEqual(recordNamed(await layout(result.blob), 'word/media/tiny.png').local, recordNamed(await layout(file), 'word/media/tiny.png').local);
  const onlyRejected = await doc.replace(new Map([[entryNamed(doc, 'word/media/tiny.png'), new Uint8Array(500).fill(7)]]));
  assert.equal(onlyRejected.blob, file);
  assert.deepEqual(onlyRejected.replacedNames, []);
});

test('uses raw deflate when worthwhile, falls back to STORE if compression expands', async t => {
  rawStreams(t);
  const file = zip([image(new Uint8Array(10000).fill(11))]);
  const doc = await openDocx(file);
  const replacement = new Uint8Array(5000).fill(22);
  const result = await doc.replace(new Map([[doc.media[0], replacement]]));
  const reopened = await openDocx(asFile(result.blob));
  assert.equal(reopened.media[0].method, 8);
  assert.deepEqual(await reopened.read(reopened.media[0]), replacement);
  assert.deepEqual(result.replacedNames, [imageName]);
  const small = await doc.replace(new Map([[doc.media[0], new Uint8Array([1, 2, 3])]]));
  const stored = await openDocx(asFile(small.blob));
  assert.equal(stored.media[0].method, 0);
  assert.deepEqual(await stored.read(stored.media[0]), new Uint8Array([1, 2, 3]));
});

test('validates replacement ownership and bytes without inspecting image formats', async t => {
  storeOnly(t);
  const doc = await openDocx(zip([image('x'.repeat(100))]));
  await assert.rejects(doc.replace([]), /Map/);
  await assert.rejects(doc.replace(new Map([[{ ...doc.media[0] }, new Uint8Array([1])]])), /只能读取或替换/);
  for (const value of [new Uint8Array(), 'bytes', new ArrayBuffer(4)]) {
    await assert.rejects(doc.replace(new Map([[doc.media[0], value]])), /非空的编码字节/);
  }
  // A cheap fake length avoids allocating a 64 MiB test payload.
  const oversized = new Uint8Array([1]);
  Object.defineProperty(oversized, 'length', { value: MAX_DOCX_IMAGE_BYTES + 1 });
  await assert.rejects(doc.replace(new Map([[doc.media[0], oversized]])), /安全限制/);
});

test('missing raw-decompression support gives a readable error but does not block opening', async t => {
  t.mock.method(globalThis, 'DecompressionStream', function () { throw new TypeError('unsupported'); });
  const doc = await openDocx(zip([image('deflated data', { method: 8 })]));
  await assert.rejects(doc.read(doc.media[0]), /浏览器不支持.*Deflate/);
});

test('bounds streaming output before retaining it and cancels/releases the reader on overflow', async t => {
  let cancelled = 0;
  const readable = new ReadableStream({
    pull(controller) { controller.enqueue(new Uint8Array(100)); },
    cancel() { cancelled++; },
  });
  t.mock.method(globalThis, 'DecompressionStream', function () { return { readable, writable: new WritableStream() }; });
  const doc = await openDocx(zip([image('four', { method: 8 })]));
  await assert.rejects(doc.read(doc.media[0]), /实际解压大小.*限制|声明大小/);
  assert.equal(cancelled, 1);
  assert.equal(readable.locked, false);
});

test('cancellation rejects open/read/replace, including no-op calls', async () => {
  const file = zip([image()]);
  const doc = await openDocx(file);
  const controller = new AbortController();
  controller.abort();
  const signal = controller.signal;
  await assert.rejects(openDocx(file, { signal }), { name: 'AbortError' });
  await assert.rejects(doc.read(doc.media[0], { signal }), { name: 'AbortError' });
  await assert.rejects(doc.replace(new Map(), { signal }), { name: 'AbortError' });
});

test('checks abort after asynchronous Blob reads during both opening and STORE reads', async () => {
  const file = zip([image()]);
  for (const phase of ['open', 'read']) {
    const controller = new AbortController();
    let abortReads = phase === 'open';
    const source = {
      name: file.name, size: file.size,
      slice(start, end) {
        const blob = file.slice(start, end);
        return {
          async arrayBuffer() {
            const buffer = await blob.arrayBuffer();
            if (abortReads) controller.abort();
            return buffer;
          },
        };
      },
    };
    if (phase === 'open') {
      await assert.rejects(openDocx(source, { signal: controller.signal }), { name: 'AbortError' });
    } else {
      const doc = await openDocx(source);
      abortReads = true;
      await assert.rejects(doc.read(doc.media[0], { signal: controller.signal }), { name: 'AbortError' });
    }
  }
});

test('cancels and releases a pending decompression/compression reader', async t => {
  for (const operation of ['read', 'replace']) {
    const controller = new AbortController();
    let cancelled = 0;
    let readable;
    const mock = t.mock.method(globalThis, operation === 'read' ? 'DecompressionStream' : 'CompressionStream', function () {
      readable = new ReadableStream({
        pull() { queueMicrotask(() => controller.abort()); },
        cancel() { cancelled++; },
      });
      return { readable, writable: new WritableStream() };
    });
    const doc = await openDocx(zip([image('old data'.repeat(100), { method: operation === 'read' ? 8 : 0 })]));
    const task = operation === 'read'
      ? doc.read(doc.media[0], { signal: controller.signal })
      : doc.replace(new Map([[doc.media[0], encoder.encode('new')]]), { signal: controller.signal });
    await assert.rejects(task, { name: 'AbortError' });
    assert.equal(cancelled, 1);
    assert.equal(readable.locked, false);
    mock.mock.restore();
  }
});

test('atomic renames rebuild ZIP names, strip stale Unicode-path extras and preserve unrelated metadata', async t => {
  storeOnly(t);
  const alias = new Uint8Array(5 + encoder.encode(imageName).length);
  alias[0] = 1;
  dataView(alias).setUint32(1, crc32(encoder.encode(imageName)), true);
  alias.set(encoder.encode(imageName), 5);
  const extra = new Uint8Array([...field(0x7075, alias), ...field(0xcafe, new Uint8Array([1, 2, 3]))]);
  const file = zip([image('old encoded pixels'.repeat(100), { extra, descriptor: true, comment: 'image comment' }), { name: 'custom/data.bin', data: 'untouched' }], { comment: 'archive comment', reverse: true });
  const doc = await openDocx(file);
  const type = entryNamed(doc, '[Content_Types].xml');
  const renamed = 'word/media/照片-picoli-1.jpg';
  const result = await doc.replace(new Map([[doc.media[0], encoder.encode('new encoded JPEG')]]), {
    renames: new Map([[doc.media[0], renamed]]),
    xmlReplacements: new Map([[type, encoder.encode('<new-types>metadata is allowed to grow</new-types>')]]),
  });
  assert.deepEqual(result.replacedNames, [imageName]);
  const before = await layout(file); const after = await layout(result.blob);
  const record = recordNamed(after, renamed);
  assert.ok(record); assert.equal(record.flags, 0x800);
  assert.equal(dataView(record.central).getUint16(30, true), 7);
  assert.equal(dataView(record.local).getUint16(28, true), 7);
  assert.ok(decoder.decode(record.central).endsWith('image comment'));
  assert.deepEqual(after.comment, before.comment);
  assert.deepEqual(recordNamed(after, 'custom/data.bin').local, recordNamed(before, 'custom/data.bin').local);
  const reopened = await openDocx(asFile(result.blob));
  assert.deepEqual(await reopened.read(reopened.media[0]), encoder.encode('new encoded JPEG'));
  assert.deepEqual(await reopened.readXml(entryNamed(reopened, '[Content_Types].xml')), encoder.encode('<new-types>metadata is allowed to grow</new-types>'));
});

test('atomic XML/name overhead rejects the entire group and validates collisions before any writes', async t => {
  storeOnly(t);
  const file = zip([image('x'.repeat(100)), { name: 'word/media/taken.jpg', data: 'keep' }]);
  const doc = await openDocx(file);
  const type = entryNamed(doc, '[Content_Types].xml');
  const replacements = new Map([[doc.media[0], encoder.encode('small')]]);
  await assert.rejects(doc.replace(replacements, { renames: new Map([[doc.media[0], 'word/media/TAKEN.jpg']]) }), /冲突/);
  await assert.rejects(doc.replace(replacements, { renames: new Map([[doc.media[0], '../outside.jpg']]) }), /重命名/);
  await assert.rejects(doc.replace(replacements, { xmlReplacements: new Map([[entryNamed(doc, 'word/document.xml'), encoder.encode('bad')]]) }), /OPC/);
  await assert.rejects(doc.readXml(doc.media[0]), /OPC/);
  const result = await doc.replace(replacements, {
    renames: new Map([[doc.media[0], 'word/media/new.jpg']]),
    xmlReplacements: new Map([[type, encoder.encode('XML growth'.repeat(100))]]),
  });
  assert.equal(result.blob, file); assert.deepEqual(result.replacedNames, []);
});

test('opening and raw-copy replacement use bounded slices, not whole input buffers', async t => {
  storeOnly(t);
  const file = zip([
    { name: 'custom/large.bin', data: new Uint8Array(2 * 1024 * 1024) },
    image(new Uint8Array(512 * 1024).fill(42)),
  ]);
  const reads = [];
  const slices = [];
  const source = {
    name: file.name, size: file.size,
    arrayBuffer() { assert.fail('must not buffer whole DOCX'); },
    slice(start, end) {
      slices.push([start, end]);
      const blob = file.slice(start, end);
      const original = blob.arrayBuffer.bind(blob);
      blob.arrayBuffer = () => { reads.push([start, end]); return original(); };
      return blob;
    },
  };
  const doc = await openDocx(source);
  const readCount = reads.length;
  assert.ok(reads.every(([start, end]) => end - start <= 65557));
  assert.ok(reads.reduce((sum, [start, end]) => sum + end - start, 0) < 70000);
  const result = await doc.replace(new Map([[doc.media[0], encoder.encode('new image')]]));
  assert.ok(result.blob.size < file.size);
  assert.equal(reads.length, readCount, 'untouched raw records are never materialized');
  assert.ok(slices.some(([start, end]) => end - start > 1024 * 1024), 'large entries are passed through as Blob slices');
});
