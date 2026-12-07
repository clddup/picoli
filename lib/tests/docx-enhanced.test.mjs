import test from 'node:test';
import assert from 'node:assert/strict';
import { compressDocx } from '../docx.js';
import { openDocx } from '../docx-archive.js';
import { zipParts, unzipParts } from './docx-fixtures.mjs';

const TYPES = 'http://schemas.openxmlformats.org/package/2006/content-types';
const RELS = 'http://schemas.openxmlformats.org/package/2006/relationships';
const imageName = 'word/media/photo.png';
function png(length = 4096) {
  const bytes = new Uint8Array(length);
  let state = 123;
  for (let i = 0; i < bytes.length; i++) { state = (Math.imul(state, 1664525) + 1013904223) >>> 0; bytes[i] = state >>> 24; }
  bytes.set([137, 80, 78, 71, 13, 10, 26, 10]);
  const v = new DataView(bytes.buffer); v.setUint32(8, 13); v.setUint32(12, 0x49484452); v.setUint32(16, 20); v.setUint32(20, 10);
  return bytes;
}
function jpg(length = 96) { const bytes = new Uint8Array(length).fill(7); bytes.set([255, 216, 255, 224]); return bytes; }
const relationship = (id, target, extra = '') => `<Relationship Id="${id}" Type="urn:image" Target="${target}"${extra}/>`;
const rels = rows => `<Relationships xmlns="${RELS}">${rows.join('')}</Relationships>`;
function fixture({ name = imageName, image = png(), types, relationships, extra = [] } = {}) {
  return new File([zipParts([
    { name: '[Content_Types].xml', data: types ?? `<Types xmlns="${TYPES}"><Default Extension="png" ContentType="image/png"/><Default Extension="jpg" ContentType="image/x-legacy"/><Override PartName="/word/document.xml" ContentType="application/xml"/></Types>` },
    { name: '_rels/.rels', data: rels([relationship('document', 'word/document.xml')]) },
    { name: 'word/document.xml', data: '<document>media/photo.png stays literal; drawing IDs stay unchanged</document>' },
    { name: 'word/_rels/document.xml.rels', data: relationships ?? rels([relationship('image1', 'media/photo.png')]) },
    { name, data: image },
    ...extra,
  ], { store: true })], 'enhanced.docx');
}
function storeOnly(t) { t.mock.method(globalThis, 'CompressionStream', function () { throw new TypeError('unsupported'); }); }
const text = (parts, name, encoding = 'utf-8') => new TextDecoder(encoding).decode(parts.get(name).data);
const output = async result => unzipParts(await result.blob.arrayBuffer());
const encode16 = (value, be = false) => {
  const bytes = Buffer.from('﻿' + value, 'utf16le');
  if (be) bytes.swap16();
  return bytes;
};
async function convert(file, extra = {}) {
  return compressDocx(file, 60, {
    enhanced: true,
    imageBatch: async (items, strength, options) => {
      assert.equal(strength, 60);
      for (const item of items) options.onResult(item, { buffer: options.outputPolicy === 'allow-jpeg' && item.format === 'PNG' ? jpg().buffer : await item.file.arrayBuffer(), format: 'PNG', mime: 'image/png', extension: 'png', converted: false });
    },
    ...extra,
  });
}

test('conversion reserves implicit directory paths and URI aliases before selecting a JPEG name', async t => {
  storeOnly(t);
  for (const directory of ['photo.jpg', '%70hoto.JPG']) {
    const file = fixture({ extra: [{ name: `word/media/${directory}/metadata.bin`, data: 'keep' }] });
    const result = await convert(file); const parts = await output(result);
    assert.equal(result.stats.converted, 1);
    assert.ok(parts.has('word/media/photo-picoli-1.jpg'));
    assert.ok(parts.has(`word/media/${directory}/metadata.bin`));
    assert.ok(!parts.has('word/media/photo.jpg'));
    assert.ok(text(parts, 'word/_rels/document.xml.rels').includes('media/photo-picoli-1.jpg'));
    await openDocx(new File([result.blob], 'output.docx'));
  }
});

test('preserve-format retry errors remain visible without counting a processed image twice', async t => {
  storeOnly(t);
  const file = fixture({ image: png(128) });
  const result = await convert(file, { imageBatch: async (items, strength, options) => {
    for (const item of items) {
      if (options.outputPolicy === 'allow-jpeg') options.onResult(item, { buffer: jpg(96).buffer });
      else options.onError(item, new Error('worker timeout'));
    }
  } });
  assert.equal(result.blob, file);
  assert.equal(result.stats.processed, 1); assert.equal(result.stats.skipped, 1);
  assert.equal(result.stats.unchanged, 0); assert.equal(result.stats.converted, 0);
  assert.equal(result.warnings.length, 1); assert.match(result.warnings[0], /worker timeout/);
});

test('enhanced mode uses actual bytes, renames once, rewrites every internal relationship and keeps all IDs', async t => {
  storeOnly(t);
  const file = fixture({
    relationships: rels([relationship('one', 'media/photo.png'), relationship('two', '/word/media/photo.png'), relationship('external', 'media/photo.png', ' TargetMode="External"')]),
    extra: [
      { name: 'word/_rels/header1.xml.rels', data: rels([relationship('header', 'media/./photo.png')]) },
      { name: 'word/_rels/footer1.xml.rels', data: rels([relationship('footer', '/word/media/photo.png')]) },
      { name: 'word/sub/_rels/notes.xml.rels', data: rels([relationship('nested', '../media/photo.png')]) },
      { name: 'custom/data.bin', data: new Uint8Array(200000) },
      { name: 'word/media/keep.png', data: png(80) },
    ],
  });
  const before = unzipParts(await file.arrayBuffer());
  const result = await convert(file, { imageBatch: async (items, strength, options) => {
    assert.equal(options.outputPolicy, 'allow-jpeg');
    for (const item of items) options.onResult(item, { buffer: item.entry.name === imageName ? jpg().buffer : await item.file.arrayBuffer(), format: 'PNG', mime: 'image/png', extension: 'png', converted: false });
  } });
  const after = await output(result);
  assert.equal(result.stats.converted, 1); assert.equal(result.stats.compressed, 1);
  assert.ok(!after.has(imageName)); assert.deepEqual(after.get('word/media/photo.jpg').data, Buffer.from(jpg()));
  const documentRels = text(after, 'word/_rels/document.xml.rels');
  assert.ok(documentRels.includes(relationship('one', 'media/photo.jpg')));
  assert.ok(documentRels.includes(relationship('two', '/word/media/photo.jpg')));
  assert.ok(documentRels.includes(relationship('external', 'media/photo.png', ' TargetMode="External"')));
  assert.ok(text(after, 'word/_rels/header1.xml.rels').includes('Id="header" Type="urn:image" Target="media/photo.jpg"'));
  assert.ok(text(after, 'word/_rels/footer1.xml.rels').includes('Target="/word/media/photo.jpg"'));
  assert.ok(text(after, 'word/sub/_rels/notes.xml.rels').includes('Target="../media/photo.jpg"'));
  const contentTypes = text(after, '[Content_Types].xml');
  assert.ok(contentTypes.includes('<Default Extension="png" ContentType="image/png"/>'));
  assert.ok(contentTypes.includes('<Default Extension="jpg" ContentType="image/x-legacy"/>'));
  assert.ok(contentTypes.includes('<Override PartName="/word/media/photo.jpg" ContentType="image/jpeg"/>'));
  for (const name of ['word/document.xml', 'custom/data.bin', '_rels/.rels', 'word/media/keep.png']) assert.deepEqual(after.get(name).local, before.get(name).local, name);
  assert.ok(result.blob.size < file.size);
  const reopened = await openDocx(new File([result.blob], 'out.docx'));
  assert.deepEqual(await reopened.read(reopened.media.find(entry => entry.name.endsWith('photo.jpg'))), jpg());
});

test('URI escapes, Unicode names, XML entities, namespace prefixes and alias collisions remain unambiguous', async t => {
  storeOnly(t);
  const name = 'word/media/图片 & a.png';
  const file = fixture({ name,
    types: `<t:Types xmlns:t="${TYPES}"><t:Default Extension="png" ContentType="image/png"/><t:Override PartName="/word/media/%E5%9B%BE%E7%89%87%20%26%20a.png" ContentType="image/png"/></t:Types>`,
    relationships: `<p:Relationships xmlns:p="${RELS}"><!-- media/photo.png is not a target --><p:Relationship Id='a' Type='urn:image' Target='media/%E5%9B%BE%E7%89%87%20%26%20a.png'/><p:Relationship Id="b" Type="urn:image" Target="/word/media/图片 &amp; a.png"/></p:Relationships>`,
    extra: [
      { name: 'word/media/图片%20%26%20a.jpg', data: jpg() },
      { name: 'word/media/图片 & a-picoli-1.JPG', data: jpg() },
    ],
  });
  const result = await convert(file); const after = await output(result);
  assert.equal(result.stats.converted, 1);
  assert.ok(after.has('word/media/图片 & a-picoli-2.jpg'));
  const metadata = text(after, '[Content_Types].xml');
  assert.ok(metadata.includes('<t:Override PartName="/word/media/%E5%9B%BE%E7%89%87%20%26%20a-picoli-2.jpg" ContentType="image/jpeg"/>'));
  assert.ok(!metadata.includes('ContentType="image/png"/></t:Types>'));
  const relations = text(after, 'word/_rels/document.xml.rels');
  assert.ok(relations.includes("Id='a' Type='urn:image' Target='media/%E5%9B%BE%E7%89%87%20%26%20a-picoli-2.jpg'"));
  assert.ok(relations.includes('Target="/word/media/%E5%9B%BE%E7%89%87%20%26%20a-picoli-2.jpg"'));
  assert.ok(relations.includes('<!-- media/photo.png is not a target -->'));
});

test('multiple converted images keep independent content-type overrides and shared refs', async t => {
  storeOnly(t);
  const file = fixture({
    types: `<Types xmlns="${TYPES}"><Default Extension="png" ContentType="image/png"/><Override PartName="/word/media/photo.png" ContentType="image/png"/><Override PartName="/word/media/keep.png" ContentType="image/png"/></Types>`,
    extra: [{ name: 'word/media/second.png', data: png() }, { name: 'word/media/keep.png', data: png(80) }],
    relationships: rels([relationship('one', 'media/photo.png'), relationship('two', 'media/second.png'), relationship('three', 'media/keep.png')]),
  });
  const result = await convert(file); const after = await output(result);
  assert.equal(result.stats.converted, 2); assert.equal(result.stats.compressed, 2);
  const types = text(after, '[Content_Types].xml');
  assert.ok(types.includes('PartName="/word/media/photo.jpg" ContentType="image/jpeg"'));
  assert.ok(types.includes('PartName="/word/media/second.jpg" ContentType="image/jpeg"'));
  assert.ok(types.includes('PartName="/word/media/keep.png" ContentType="image/png"'));
  assert.ok(after.has('word/media/keep.png'));
});

test('JPEG result metadata cannot rename actual PNG bytes or authorize JPEG-to-PNG masquerading', async t => {
  storeOnly(t);
  const file = fixture({ extra: [{ name: 'word/media/original.jpg', data: jpg(4096) }] });
  const before = unzipParts(await file.arrayBuffer());
  const result = await convert(file, { imageBatch: async (items, strength, o) => {
    for (const item of items) o.onResult(item, { buffer: png(80).buffer, format: 'JPG', mime: 'image/jpeg', extension: 'jpg', converted: true });
  } });
  const after = await output(result);
  assert.equal(result.stats.converted, 0); assert.equal(result.stats.compressed, 1);
  assert.ok(after.has(imageName)); assert.deepEqual(after.get(imageName).data, Buffer.from(png(80)));
  assert.deepEqual(after.get('word/media/original.jpg').local, before.get('word/media/original.jpg').local);
  assert.deepEqual(after.get('[Content_Types].xml').local, before.get('[Content_Types].xml').local);
});

test('UTF-8 BOM, UTF-16LE and UTF-16BE metadata preserve encoding and BOM', async t => {
  storeOnly(t);
  for (const encoding of ['utf-8', 'utf-16le', 'utf-16be']) {
    const encode = value => encoding === 'utf-8' ? Buffer.from('﻿' + value) : encode16(value, encoding === 'utf-16be');
    const file = fixture({
      types: encode(`<?xml version="1.0" encoding="${encoding === 'utf-8' ? 'UTF-8' : 'UTF-16'}"?><Types xmlns="${TYPES}"><Default Extension="png" ContentType="image/png"/></Types>`),
      relationships: encode(`<?xml version="1.0" encoding="${encoding}"?>` + rels([relationship('image', 'media/photo.png')])),
    });
    const result = await convert(file); const after = await output(result);
    assert.equal(result.stats.converted, 1, encoding);
    for (const name of ['[Content_Types].xml', 'word/_rels/document.xml.rels']) {
      assert.ok(text(after, name, encoding).includes('photo.jpg'));
      const expected = encoding === 'utf-8' ? [239, 187, 191] : encoding === 'utf-16le' ? [255, 254] : [254, 255];
      assert.deepEqual([...after.get(name).data.subarray(0, expected.length)], expected);
    }
  }
});

test('unsupported/malformed relationship XML preflights to preserve without losing safe PNG savings', async t => {
  storeOnly(t);
  const badXml = [
    '<Relationships>',
    `<Relationships xmlns="${RELS}"><Relationship Id="a" Type="urn:image" Target="media/photo.png"></Relationships>`,
    `<!DOCTYPE Relationships [<!ENTITY x SYSTEM "file:///private/data">]><Relationships xmlns="${RELS}"/>`,
    `<Relationships xmlns="${RELS}"><Relationship Id="a" Type="urn:image" Target="media/&unknown;.png"/></Relationships>`,
    `<Relationships xmlns="urn:unsupported"><Relationship Id="a" Type="urn:image" Target="media/photo.png"/></Relationships>`,
    `<?xml version="1.0" encoding="ISO-8859-1"?>` + rels([relationship('a', 'media/photo.png')]),
    rels([relationship('a', 'media/photo.png'), relationship('a', 'media/photo.png')]),
    rels([relationship('a', 'http://example.invalid/photo.png')]),
    rels([relationship('a', 'media%2fphoto.png')]),
    rels([relationship('a', 'media/photo.png', ' TargetMode="Unknown"')]),
    `<Relationships xmlns="${RELS}"><Relationship Id="a" Type="urn:image" Target="media/\r\nphoto.png"/></Relationships>`,
  ];
  for (const relationships of badXml) {
    const file = fixture({ relationships }); let calls = 0;
    const result = await convert(file, { imageBatch: async (items, strength, options) => {
      calls++; assert.equal(options.outputPolicy, 'preserve');
      for (const item of items) options.onResult(item, { buffer: png(80).buffer, format: 'JPG', converted: true });
    } });
    assert.equal(calls, 1); assert.equal(result.stats.converted, 0); assert.equal(result.stats.compressed, 1);
    const after = await output(result);
    assert.ok(after.has(imageName)); assert.equal(text(after, 'word/_rels/document.xml.rels'), relationships);
    assert.equal(after.get(imageName).data.length, 80);
  }
});

test('unsupported content types fall back, and per-image type/own-relationship exclusions retry preserve', async t => {
  storeOnly(t);
  for (const options of [
    { types: `<Types xmlns="urn:unknown"/>` },
    { types: `<Types xmlns="${TYPES}"><Default Extension="png" ContentType="image/png"/><Default Extension="PNG" ContentType="image/png"/></Types>` },
    { types: `<Types xmlns="${TYPES}"><Default Extension="png" ContentType="image/unknown"/></Types>` },
    { extra: [{ name: 'word/media/_rels/photo.png.rels', data: rels([]) }] },
  ]) {
    const file = fixture(options); const policies = [];
    const result = await convert(file, { imageBatch: async (items, strength, o) => {
      policies.push(o.outputPolicy);
      for (const item of items) o.onResult(item, { buffer: o.outputPolicy === 'allow-jpeg' ? jpg().buffer : png(80).buffer });
    } });
    assert.equal(policies.at(-1), 'preserve'); assert.equal(result.stats.converted, 0); assert.equal(result.stats.compressed, 1);
    assert.ok((await output(result)).has(imageName));
  }
});

test('bounded metadata admission falls back without inflating excessive relationship parts', async t => {
  storeOnly(t);
  const file = fixture({ extra: [{ name: 'custom/_rels/large.xml.rels', data: 'x'.repeat(1024 * 1024 + 1) }] });
  const archive = await openDocx(file); let reads = 0;
  const bounded = { ...archive, readXml() { reads++; assert.fail('metadata limits must be checked before reads'); } };
  const result = await convert(file, { archive: bounded, imageBatch: async (items, strength, o) => {
    assert.equal(o.outputPolicy, 'preserve'); for (const item of items) o.onResult(item, { buffer: png(80).buffer });
  } });
  assert.equal(reads, 0); assert.equal(result.stats.converted, 0); assert.equal(result.stats.compressed, 1);
});

test('ZIP-level conversion savings include both filenames and XML growth; rejected group retries PNG only', async t => {
  storeOnly(t);
  const file = fixture({ image: png(128) }); const policies = [];
  const before = unzipParts(await file.arrayBuffer());
  const result = await convert(file, { imageBatch: async (items, strength, o) => {
    policies.push(o.outputPolicy);
    for (const item of items) o.onResult(item, { buffer: o.outputPolicy === 'allow-jpeg' ? jpg(96).buffer : png(80).buffer });
  } });
  assert.deepEqual(policies, ['allow-jpeg', 'preserve']);
  assert.equal(result.stats.converted, 0); assert.equal(result.stats.compressed, 1); assert.equal(result.stats.processed, 1);
  const after = await output(result);
  assert.ok(after.has(imageName)); assert.ok(!after.has('word/media/photo.jpg'));
  for (const name of ['[Content_Types].xml', 'word/_rels/document.xml.rels']) assert.deepEqual(after.get(name).local, before.get(name).local);
  assert.ok(result.blob.size < file.size);
});

test('conversion cannot be subsidized into a larger ZIP or misreported as retained', async t => {
  storeOnly(t);
  const file = fixture({ image: png(128) }); let calls = 0;
  const result = await convert(file, { imageBatch: async (items, strength, o) => {
    calls++; for (const item of items) o.onResult(item, { buffer: o.outputPolicy === 'allow-jpeg' ? jpg(96).buffer : await item.file.arrayBuffer() });
  } });
  assert.equal(calls, 2); assert.equal(result.blob, file); assert.equal(result.stats.converted, 0); assert.equal(result.stats.compressed, 0);
});

test('actual deflated ZIP representation, not inflated media lengths, decides whether conversion survives', async () => {
  const parts = [
    { name: '[Content_Types].xml', data: `<Types xmlns="${TYPES}"><Default Extension="png" ContentType="image/png"/></Types>` },
    { name: '_rels/.rels', data: rels([]) },
    { name: 'word/document.xml', data: '<document/>' },
    { name: 'word/_rels/document.xml.rels', data: rels([relationship('a', 'media/photo.png')]) },
    { name: imageName, data: (() => { const b = new Uint8Array(10000); b.set(png(24)); return b; })() },
  ];
  const file = new File([zipParts(parts)], 'deflated.docx');
  const result = await convert(file, { imageBatch: async (items, strength, o) => {
    const noisyJpeg = png(1000); noisyJpeg.set([255, 216, 255, 224]);
    for (const item of items) o.onResult(item, { buffer: o.outputPolicy === 'allow-jpeg' ? noisyJpeg.buffer : await item.file.arrayBuffer() });
  } });
  assert.equal(result.blob, file); assert.equal(result.stats.converted, 0);
});

test('metadata CRC errors and abort during preflight/fallback reject rather than return partial documents', async t => {
  storeOnly(t);
  const original = fixture(); const buffer = Buffer.from(await original.arrayBuffer());
  const marker = Buffer.from('Id="image1"'); const at = buffer.indexOf(marker); assert.ok(at > 0); buffer[at + 4] ^= 1;
  await assert.rejects(convert(new File([buffer], 'corrupt.docx')), /CRC/);
  for (const phase of ['preflight', 'retry']) {
    const file = fixture({ image: png(128) }); const archive = await openDocx(file); const controller = new AbortController();
    let calls = 0;
    const wrapped = { ...archive, async readXml(entry, options) {
      const bytes = await archive.readXml(entry, options);
      if (phase === 'preflight') controller.abort();
      return bytes;
    } };
    await assert.rejects(convert(file, { archive: wrapped, signal: controller.signal, imageBatch: async (items, strength, o) => {
      calls++;
      if (phase === 'retry' && calls === 2) controller.abort();
      for (const item of items) o.onResult(item, { buffer: jpg().buffer });
    } }), { name: 'AbortError' });
  }
});

test('default and enhanced:false preserve legacy bytes, never request JPEG, and do not rewrite metadata', async t => {
  storeOnly(t);
  const file = fixture(); const before = unzipParts(await file.arrayBuffer());
  const run = options => compressDocx(file, 60, { ...options, imageBatch: async (items, strength, o) => {
    assert.equal(o.outputPolicy, undefined);
    for (const item of items) o.onResult(item, { buffer: png(80).buffer });
  } });
  const implicit = await run({}); const explicit = await run({ enhanced: false });
  assert.deepEqual(Buffer.from(await implicit.blob.arrayBuffer()), Buffer.from(await explicit.blob.arrayBuffer()));
  assert.equal(explicit.stats.converted, 0);
  const after = await output(explicit);
  for (const name of ['[Content_Types].xml', 'word/_rels/document.xml.rels', 'word/document.xml']) assert.deepEqual(after.get(name).local, before.get(name).local);
  for (const bytes of [jpg(), new Uint8Array([1, 2, 3])]) {
    const rejected = await compressDocx(file, 60, { imageBatch: async (items, strength, o) => {
      for (const item of items) o.onResult(item, { buffer: bytes.buffer, format: 'PNG' });
    } });
    assert.equal(rejected.blob, file); assert.equal(rejected.stats.converted, 0);
  }
});
