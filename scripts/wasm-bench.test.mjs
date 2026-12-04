import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { crc32, deflateSync } from 'node:zlib';
import { checkSizeBaseline, compareReports, parseArgs, quality, summarize } from './wasm-bench.mjs';
import { syntheticPngs, decodeLosslessPng } from './wasm-bench-fixtures.mjs';
import { licenseFiles, recipeFiles, verifyPackage, wasmOptFlags } from './package-wasm.mjs';

const hash = (bytes) => createHash('sha256').update(bytes).digest('hex');

test('fixed synthetic corpus has stable bytes, dimensions and transparent hidden RGB', () => {
  const fixtures = syntheticPngs();
  assert.deepEqual(fixtures.map((f) => hash(f.input)), [
    '546b257647e4275bee8cc8c2779a5707713cf0f92f3bf3387bd15f3467112ebe',
    '71b7157a75fe6238859104b31c3547823cb2bd57f087f41282752899d532b79a',
    '99d1c72279a9e9e12b0d5bd5645ea2cccc9eb348fc543ab2035d4dcb2569df1c',
    '4131f0ae7cb02d143b750a5efe0529bacb6fbeb69d32c340abdc70fdc84bcde7',
  ]);
  for (const { input } of fixtures) {
    const decoded = decodeLosslessPng(input);
    assert.equal(decoded.width, 96); assert.equal(decoded.height, 64);
    assert.equal(decoded.pixels.length, 96 * 64 * 4);
  }
  assert.deepEqual([...decodeLosslessPng(fixtures[3].input).pixels.subarray(0, 4)], [45, 80, 120, 0]);
  assert.equal(hash(readFileSync(new URL('./fixtures/photo-noise.jpg', import.meta.url))), 'cc3b8cd809b960c41aa803f83c849ec7ef830223d8e9586aad0e72320ee5473d');
});

function png(width, height, depth, color, rows, extra = []) {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), Buffer.from(data)]);
    const size = Buffer.alloc(4); size.writeUInt32BE(data.length);
    const checksum = Buffer.alloc(4); checksum.writeUInt32BE(crc32(body));
    return Buffer.concat([size, body, checksum]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width); header.writeUInt32BE(height, 4); header[8] = depth; header[9] = color;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', header), ...extra.map(([type, data]) => chunk(type, data)), chunk('IDAT', deflateSync(Buffer.from(rows))), chunk('IEND', Buffer.alloc(0))]);
}

test('decoded checks handle PNG filters 0..4 with RGB neighbors', () => {
  const first = [10, 20, 30, 40, 50, 60];
  const second = [20, 35, 50, 80, 100, 120];
  const filtered = [second, [20, 35, 50, 60, 65, 70], [10, 15, 20, 40, 50, 60], [15, 25, 35, 50, 58, 65], [10, 15, 20, 40, 50, 60]];
  for (let filter = 0; filter <= 4; filter++) {
    const decoded = decodeLosslessPng(png(2, 2, 8, 2, [0, ...first, filter, ...filtered[filter]]));
    assert.deepEqual([...decoded.pixels], [10, 20, 30, 255, 40, 50, 60, 255, 20, 35, 50, 255, 80, 100, 120, 255], `filter ${filter}`);
  }
});

test('decoded checks handle packed palette, grayscale and transparency', () => {
  const indexed = decodeLosslessPng(png(2, 1, 1, 3, [0, 0b01000000], [['PLTE', [10, 20, 30, 40, 50, 60]], ['tRNS', [0, 128]]]));
  assert.deepEqual([...indexed.pixels], [10, 20, 30, 0, 40, 50, 60, 128]);
  const gray = decodeLosslessPng(png(2, 1, 2, 0, [0, 0b01110000], [['tRNS', [0, 1]]]));
  assert.deepEqual([...gray.pixels], [85, 85, 85, 0, 255, 255, 255, 255]);
  const grayAlpha = decodeLosslessPng(png(1, 1, 8, 4, [0, 42, 64]));
  assert.deepEqual([...grayAlpha.pixels], [42, 42, 42, 64]);
  const rgb = decodeLosslessPng(png(1, 1, 8, 2, [0, 10, 20, 30], [['tRNS', [0, 10, 0, 20, 0, 30]]]));
  assert.deepEqual([...rgb.pixels], [10, 20, 30, 0]);
});

test('decoded checks reject corruption', () => {
  const bytes = Buffer.from(syntheticPngs()[0].input);
  bytes[50] ^= 1;
  assert.throws(() => decodeLosslessPng(bytes), /CRC/);
});

test('quality guard checks alpha, hidden RGB and gross corruption', () => {
  const image = (pixels) => ({ width: 1, height: 1, pixels: Buffer.from(pixels) });
  const opaque = image([10, 20, 30, 255]);
  assert.equal(quality(opaque, opaque).rgb_rmse, 0);
  assert.equal(quality(opaque, image([11, 21, 31, 255])).rgb_rmse, 1);
  assert.throws(() => quality(opaque, image([10, 20, 30, 254])), /alpha/);
  assert.throws(() => quality(image([10, 20, 30, 0]), image([11, 20, 30, 0])), /hidden RGB/);
  assert.throws(() => quality(opaque, image([255, 255, 255, 255])), /gross decoded/);
});

test('CLI requires explicit baselines and validates numeric options', () => {
  assert.equal(parseArgs(['smoke']).runs, 2);
  assert.equal(parseArgs(['record', '--baseline', '/tmp/new.json']).runs, 5);
  assert.equal(parseArgs(['smoke', '--wasm-package-dir', 'target/custom-pkg']).wasmPackageDir, resolve('target/custom-pkg'));
  assert.throws(() => parseArgs(['smoke', '--wasm-package-dir', 'a', '--wasm-package-dir', 'b']), /repeated/);
  for (const args of [[], ['record'], ['compare'], ['smoke', '--baseline', 'x'], ['smoke', '--runs', '0'], ['smoke', '--warmups', '0'], ['smoke', '--runs', '1.5'], ['smoke', '--runs', 'NaN'], ['smoke', '--runs', '2', '--runs', '3'], ['record', '--baseline', 'x', '--output', 'y'], ['compare', '--baseline', 'x', '--output', 'x'], ['smoke', '--max-time-percent', '10'], ['compare', '--baseline', 'x', '--max-size-percent', '-1']]) {
    assert.throws(() => parseArgs(args), `must reject ${args.join(' ')}`);
  }
});

test('record refuses to overwrite an existing baseline before loading WASM', () => {
  const directory = mkdtempSync(join(tmpdir(), 'picoli-bench-test-'));
  try {
    const path = join(directory, 'baseline.json');
    writeFileSync(path, 'keep this baseline');
    const result = spawnSync(process.execPath, [fileURLToPath(new URL('./wasm-bench.mjs', import.meta.url)), 'record', '--baseline', path], { encoding: 'utf8' });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Refusing to overwrite/);
    assert.equal(readFileSync(path, 'utf8'), 'keep this baseline');
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

function packageFixture(directory) {
  const files = [...licenseFiles, 'picoli_wasm.js', 'picoli_wasm_bg.wasm', 'picoli_wasm.d.ts', 'picoli_wasm_bg.wasm.d.ts', 'third-party-licenses.txt', 'package.json'];
  for (const file of files) {
    mkdirSync(dirname(join(directory, file)), { recursive: true });
    writeFileSync(join(directory, file), file === 'package.json' ? JSON.stringify({ type: 'module', types: './picoli_wasm.d.ts' }) : `Test fixture for ${file}\n`);
  }
  const manifest = {
    schemaVersion: 1, coreSha: 'a'.repeat(40), dirty: false,
    toolchain: { channel: '1.94.1', rustc: 'rustc 1.94.1 (fixture)', wasmBindgen: 'wasm-bindgen 0.2.117', wasmOpt: 'wasm-opt version 116', cCompiler: 'clang version 18.0.0', archiver: 'LLVM version 18.0.0' },
    buildFlags: { target: 'wasm32-unknown-unknown', profile: 'wasm-release', wasmBindgenTarget: 'web', wasmOpt: wasmOptFlags, RUSTFLAGS: '-C target-feature=+simd128', CFLAGS_wasm32_unknown_unknown: '-O3 -msimd128', CC_wasm32_unknown_unknown: 'clang', AR_wasm32_unknown_unknown: 'llvm-ar' },
    build: { recipe: 'v1', recipeSha: 'b'.repeat(40), recipeDirty: false, sourceRepository: process.env.GITHUB_REPOSITORY || 'test/picoli',
      recipeFilesSha256: Object.fromEntries(recipeFiles.map((file) => [file, hash(readFileSync(new URL(`../${file}`, import.meta.url)))])) },
    files: Object.fromEntries(files.map((file) => [file, hash(readFileSync(join(directory, file)))])),
  };
  manifest.wasmSha256 = manifest.files['picoli_wasm_bg.wasm'];
  manifest.build.cargoLockSha256 = manifest.files['Cargo.lock'];
  manifest.build.bindingsSha256 = manifest.files['picoli_wasm.js'];
  writeFileSync(join(directory, 'core-version.json'), JSON.stringify(manifest));
  return manifest;
}

test('package verification checks SHA, clean provenance, compiler pins, recipe and inventory', async () => {
  const directory = mkdtempSync(join(tmpdir(), 'picoli-package-test-'));
  try {
    const original = packageFixture(directory);
    assert.equal((await verifyPackage(directory, original.coreSha, { requireClean: true })).dirty, false);
    await assert.rejects(verifyPackage(directory, 'c'.repeat(40)), /SHA mismatch/);
    await assert.rejects(verifyPackage(directory, 'main'), /full core commit SHA/);
    for (const mutate of [
      (m) => { m.dirty = true; },
      (m) => { delete m.dirty; },
      (m) => { m.build.recipe = 'v2'; },
      (m) => { delete m.build.recipeSha; },
      (m) => { m.build.recipeDirty = true; },
      (m) => { m.build.recipeFilesSha256['scripts/build-wasm-package.sh'] = '0'.repeat(64); },
      (m) => { m.toolchain.rustc = 'rustc 1.93.0 (wrong)'; },
      (m) => { m.toolchain.cCompiler = 'gcc 14'; },
      (m) => { m.buildFlags.RUSTFLAGS = '-C target-feature=-simd128'; },
      (m) => { m.buildFlags.CFLAGS_wasm32_unknown_unknown = '-O2 -msimd128'; },
      (m) => { m.buildFlags.wasmOpt = '-Oz'; },
      (m) => { delete m.files['vendor/jpeg-encoder/LICENSE-IJG']; },
      (m) => { m.wasmSha256 = '0'.repeat(64); },
      (m) => { m.build.cargoLockSha256 = '0'.repeat(64); },
    ]) {
      const manifest = structuredClone(original); mutate(manifest);
      writeFileSync(join(directory, 'core-version.json'), JSON.stringify(manifest));
      await assert.rejects(verifyPackage(directory, original.coreSha, { requireClean: true }));
    }
    writeFileSync(join(directory, 'core-version.json'), JSON.stringify({ ...original, dirty: true }));
    assert.equal((await verifyPackage(directory, original.coreSha)).dirty, true, 'local dirty packages are explicit, not presented as clean');
  } finally { rmSync(directory, { recursive: true, force: true }); }
});

test('package verification rejects tampering, missing notices, extra files and symlinks', async () => {
  const directory = mkdtempSync(join(tmpdir(), 'picoli-package-test-'));
  try {
    for (const mutate of [
      () => writeFileSync(join(directory, 'picoli_wasm_bg.wasm'), 'tampered'),
      () => rmSync(join(directory, 'third-party-licenses.txt')),
      () => writeFileSync(join(directory, 'unexpected.js'), 'unexpected'),
      () => { rmSync(join(directory, 'LICENSE')); symlinkSync(join(directory, 'Cargo.lock'), join(directory, 'LICENSE')); },
    ]) {
      rmSync(directory, { recursive: true, force: true });
      mkdirSync(directory);
      const manifest = packageFixture(directory);
      mutate();
      await assert.rejects(verifyPackage(directory, manifest.coreSha));
    }
  } finally { rmSync(directory, { recursive: true, force: true }); }
});

test('warm-run summaries use all samples and the ordinary median', () => {
  assert.deepEqual(summarize([4, 1, 2]), { samples_ms: [4, 1, 2], min_ms: 1, median_ms: 2, max_ms: 4 });
  assert.equal(summarize([4, 1, 2, 3]).median_ms, 2.5);
});

const sizeFixture = JSON.parse(readFileSync(new URL('./fixtures/wasm-size-baseline.json', import.meta.url), 'utf8'));

test('committed 15-case size fixture matches the fixed corpus without timing data', () => {
  assert.equal(sizeFixture.cases.length, 15);
  assert.match(sizeFixture.wasm_sha256, /^[a-f0-9]{64}$/);
  assert.match(sizeFixture.provenance, /unverified/);
  const inputs = new Map(syntheticPngs().map((f) => [f.id, f.input]));
  inputs.set('photo-noise.jpg', readFileSync(new URL('./fixtures/photo-noise.jpg', import.meta.url)));
  for (const item of sizeFixture.cases) {
    assert.equal(item.input_sha256, hash(inputs.get(item.id)));
    assert.equal(item.input_bytes, inputs.get(item.id).length);
    assert.equal(item.width, 96); assert.equal(item.height, 64);
    assert.equal('timing' in item, false);
  }
  assert.equal(checkSizeBaseline(sizeFixture, sizeFixture.cases).passed, true);
});

test('smoke size check uses max(2%, 64 B) per case and keeps input size a hard limit', () => {
  for (const [index, allowed] of [[1, 127], [7, 64]]) {
    const cases = structuredClone(sizeFixture.cases);
    cases[index].output_bytes += allowed;
    assert.equal(checkSizeBaseline(sizeFixture, cases).passed, true);
    cases[index].output_bytes++;
    const result = checkSizeBaseline(sizeFixture, cases);
    assert.equal(result.passed, false);
    assert.equal(result.deltas.filter((d) => d.size_regression).length, 1);
  }
  const tooLarge = structuredClone(sizeFixture.cases);
  tooLarge[0].output_bytes++;
  assert.throws(() => checkSizeBaseline(sizeFixture, tooLarge), /output larger than input/);
});

test('smoke size check rejects missing cases and mismatched corpus metadata', () => {
  for (const mutate of [
    (cases) => { cases.pop(); },
    ...['id', 'strength', 'input_sha256', 'input_bytes', 'format', 'width', 'height'].map((key) => (cases) => { cases[0][key] = 'different'; }),
    (cases) => { cases[0].output_bytes = NaN; },
  ]) {
    const cases = structuredClone(sizeFixture.cases); mutate(cases);
    assert.throws(() => checkSizeBaseline(sizeFixture, cases));
  }
  assert.throws(() => checkSizeBaseline({ ...sizeFixture, schema_version: 99 }, sizeFixture.cases), /schema/);
});

function report(bytes, ms = 10) {
  return { schema_version: 1, harness_sha256: 'same', strengths: [50], build: { git_revision: 'current', wasm_sha256: 'actual' }, cases: [{ id: 'fixture', strength: 50, format: 'png', width: 96, height: 64, input_bytes: 20000, input_sha256: 'source', decoded_input_sha256: 'decoded', output_bytes: bytes, timing: { median_ms: ms }, quality: { rgb_rmse: 2 } }] };
}
const thresholds = { sizePercent: 2, sizeBytes: 64 };

test('size guards require exceeding BOTH percentage and absolute allowances', () => {
  assert.equal(compareReports(report(1000), report(1064), thresholds).passed, true);
  assert.equal(compareReports(report(1000), report(1065), thresholds).passed, false);
  assert.equal(compareReports(report(10000), report(10200), thresholds).passed, true);
  assert.equal(compareReports(report(10000), report(10201), thresholds).passed, false);
});

test('timing changes are advisory unless explicitly gated', () => {
  const advisory = compareReports(report(1000), report(1000, 1000), thresholds);
  assert.equal(advisory.passed, true); assert.equal(advisory.timings_advisory, true);
  assert.equal(compareReports(report(1000), report(1000, 13), { ...thresholds, timePercent: 20 }).passed, false);
});

test('comparisons refuse changed fixtures, harnesses, strengths and invalid metrics', () => {
  for (const mutate of [
    (r) => { r.schema_version = 99; },
    (r) => { r.harness_sha256 = 'different'; },
    (r) => { r.strengths = [100]; },
    (r) => { r.cases = []; },
    (r) => { r.cases[0].input_sha256 = 'other'; },
    (r) => { r.cases[0].decoded_input_sha256 = 'other'; },
    (r) => { r.cases[0].output_bytes = 0; },
    (r) => { r.cases[0].timing.median_ms = null; },
    (r) => { r.cases[0].quality.rgb_rmse = null; },
  ]) {
    const baseline = report(1000); mutate(baseline);
    assert.throws(() => compareReports(baseline, report(1000), thresholds));
  }
});
